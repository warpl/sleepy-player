//! One-shot HTTP listener on `127.0.0.1` that receives Google's redirect.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::AuthError;

const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// A connection that sends nothing must not stall the sign-in.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

const PAGE_OK: &str = "<!doctype html><meta charset=utf-8><title>Signed in</title>\
<body style=\"font-family:sans-serif;text-align:center;margin-top:20vh\">\
<h2>Signed in</h2><p>You can close this tab and return to the app.</p></body>";
const PAGE_DENIED: &str = "<!doctype html><meta charset=utf-8><title>Sign-in failed</title>\
<body style=\"font-family:sans-serif;text-align:center;margin-top:20vh\">\
<h2>Sign-in was not completed</h2><p>Return to the app and try again.</p></body>";

pub(crate) struct LoopbackServer {
    listener: TcpListener,
    port: u16,
}

#[derive(Debug, PartialEq, Eq)]
enum Callback {
    Code(String),
    Denied(String),
    /// Not our callback (favicon, wrong state, probes): keep waiting.
    Ignore,
}

impl LoopbackServer {
    /// Binds an ephemeral port on the loopback interface only.
    #[cfg(test)]
    pub async fn bind() -> std::io::Result<Self> {
        Self::bind_port(0).await
    }

    /// Binds `port` (0 for any free one) on the loopback interface only.
    pub async fn bind_port(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    /// Waits for the redirect carrying `expected_state` and returns its code.
    pub async fn wait_for_code(
        self,
        expected_state: &str,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<String, AuthError> {
        let wait = async {
            loop {
                let (mut stream, _) = self.listener.accept().await?;
                let Some(head) = read_head(&mut stream).await else {
                    continue;
                };
                let host_ok = header_value(&head, "host").is_some_and(|h| h == format!("127.0.0.1:{}", self.port));
                let callback = if host_ok { classify(&head, expected_state) } else { Callback::Ignore };

                match callback {
                    Callback::Code(code) => {
                        respond(&mut stream, 200, PAGE_OK).await;
                        return Ok(code);
                    }
                    Callback::Denied(reason) => {
                        respond(&mut stream, 200, PAGE_DENIED).await;
                        return Err(AuthError::Denied(reason));
                    }
                    Callback::Ignore => respond(&mut stream, 404, "not found").await,
                }
            }
        };

        tokio::select! {
            _ = cancel.cancelled() => Err(AuthError::Cancelled),
            _ = tokio::time::sleep(timeout) => Err(AuthError::Timeout),
            result = wait => result,
        }
    }
}

/// Reads up to the end of the request headers.
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let read = async {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 || buf.len() + n > MAX_REQUEST_BYTES {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Some(String::from_utf8_lossy(&buf).into_owned())
    };
    tokio::time::timeout(READ_TIMEOUT, read).await.ok().flatten()
}

async fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn classify(head: &str, expected_state: &str) -> Callback {
    let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::Ignore;
    };
    let Ok(url) = Url::parse(&format!("http://127.0.0.1{target}")) else {
        return Callback::Ignore;
    };
    if url.path() != "/callback" {
        return Callback::Ignore;
    }

    let mut code = None;
    let mut error = None;
    let mut state = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            _ => {}
        }
    }

    // Anything without our state is not a response to our request.
    if state.as_deref() != Some(expected_state) {
        return Callback::Ignore;
    }
    match (code, error) {
        (_, Some(error)) => Callback::Denied(error),
        (Some(code), None) => Callback::Code(code),
        (None, None) => Callback::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(target: &str) -> String {
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n")
    }

    #[test]
    fn accepts_code_with_matching_state() {
        assert_eq!(classify(&get("/callback?code=abc%2F1&state=xyz"), "xyz"), Callback::Code("abc/1".into()));
    }

    #[test]
    fn reports_denial() {
        assert_eq!(
            classify(&get("/callback?error=access_denied&state=xyz"), "xyz"),
            Callback::Denied("access_denied".into())
        );
    }

    #[test]
    fn ignores_wrong_state_missing_state_and_other_paths() {
        assert_eq!(classify(&get("/callback?code=abc&state=evil"), "xyz"), Callback::Ignore);
        assert_eq!(classify(&get("/callback?code=abc"), "xyz"), Callback::Ignore);
        assert_eq!(classify(&get("/favicon.ico"), "xyz"), Callback::Ignore);
        assert_eq!(classify("POST /callback?code=a&state=xyz HTTP/1.1\r\n\r\n", "xyz"), Callback::Ignore);
    }

    #[test]
    fn header_lookup_is_case_insensitive() {
        let head = "GET / HTTP/1.1\r\nHOST: 127.0.0.1:7\r\n\r\n";
        assert_eq!(header_value(head, "host"), Some("127.0.0.1:7"));
    }

    async fn request(port: u16, host: &str, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream
            .write_all(format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn server_ignores_strays_then_returns_the_real_code() {
        let server = LoopbackServer::bind().await.unwrap();
        let port = server.port;
        let cancel = CancellationToken::new();
        let wait = tokio::spawn(async move { server.wait_for_code("good", &cancel, Duration::from_secs(5)).await });

        let host = format!("127.0.0.1:{port}");
        assert!(request(port, &host, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(request(port, &host, "/callback?code=x&state=bad").await.starts_with("HTTP/1.1 404"));
        // A rebinding-style request with a foreign Host header is refused too.
        assert!(request(port, "evil.example", "/callback?code=x&state=good").await.starts_with("HTTP/1.1 404"));
        assert!(request(port, &host, "/callback?code=real&state=good").await.starts_with("HTTP/1.1 200"));

        assert_eq!(wait.await.unwrap().unwrap(), "real");
    }

    #[tokio::test]
    async fn times_out_and_can_be_cancelled() {
        let server = LoopbackServer::bind().await.unwrap();
        let err = server.wait_for_code("s", &CancellationToken::new(), Duration::from_millis(50)).await.unwrap_err();
        assert!(matches!(err, AuthError::Timeout));

        let server = LoopbackServer::bind().await.unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = server.wait_for_code("s", &cancel, Duration::from_secs(5)).await.unwrap_err();
        assert!(matches!(err, AuthError::Cancelled));
    }
}
