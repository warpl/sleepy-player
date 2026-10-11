//! Embeds the app icon in the Windows executable so Explorer, the taskbar and
//! shortcuts show it. Skipped on other platforms.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    embed_icon();
}

#[cfg(windows)]
fn embed_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icon.ico");
    resource.set("ProductName", "Sleepy Player");
    resource.set("FileDescription", "Sleepy Player");
    // The icon is cosmetic: a missing resource compiler must not break the build.
    if let Err(error) = resource.compile() {
        println!("cargo:warning=could not embed the app icon in the .exe: {error}");
    }
}
