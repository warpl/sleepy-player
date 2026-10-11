//! Album art: downloads YouTube thumbnails in the background, center-crops
//! them to squares and caches them as GPU textures.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

const DEFAULT_BASE: &str = "https://i.ytimg.com/vi";
/// Stored size; rows draw it at 32-64 px, so this stays sharp on HiDPI.
const SIZE: u32 = 128;
const MAX_CACHED: usize = 500;
const MAX_PARALLEL: usize = 6;

enum Slot {
    Loading,
    Ready(TextureHandle),
    Failed,
}

#[derive(Clone)]
pub struct Thumbnails {
    inner: Arc<Inner>,
}

struct Inner {
    rt: Handle,
    ctx: egui::Context,
    http: reqwest::Client,
    base: String,
    slots: Mutex<HashMap<String, Slot>>,
    permits: Semaphore,
}

impl Thumbnails {
    /// `YTMUSIC_THUMBNAIL_BASE` overrides the image host (for proxies and tests).
    pub fn new(rt: Handle, ctx: egui::Context) -> Self {
        let base = std::env::var("YTMUSIC_THUMBNAIL_BASE").unwrap_or_else(|_| DEFAULT_BASE.to_owned());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("static client configuration is valid");
        Self {
            inner: Arc::new(Inner {
                rt,
                ctx,
                http,
                base: base.trim_end_matches('/').to_owned(),
                slots: Mutex::new(HashMap::new()),
                permits: Semaphore::new(MAX_PARALLEL),
            }),
        }
    }

    /// The art for `video_id` if it has loaded. The first call starts the
    /// download; the UI is repainted when it finishes.
    pub fn get(&self, video_id: &str) -> Option<TextureHandle> {
        let mut slots = self.inner.slots.lock().unwrap_or_else(|p| p.into_inner());
        match slots.get(video_id) {
            Some(Slot::Ready(texture)) => return Some(texture.clone()),
            Some(Slot::Loading | Slot::Failed) => return None,
            None => {}
        }

        if slots.len() >= MAX_CACHED {
            // Drop everything loaded; visible rows simply reload.
            slots.retain(|_, slot| matches!(slot, Slot::Loading));
        }
        slots.insert(video_id.to_owned(), Slot::Loading);
        drop(slots);

        let inner = Arc::clone(&self.inner);
        let id = video_id.to_owned();
        self.inner.rt.spawn(async move {
            let slot = match inner.fetch(&id).await {
                Some(texture) => Slot::Ready(texture),
                None => Slot::Failed,
            };
            inner.slots.lock().unwrap_or_else(|p| p.into_inner()).insert(id, slot);
            inner.ctx.request_repaint();
        });
        None
    }
}

impl Inner {
    async fn fetch(&self, video_id: &str) -> Option<TextureHandle> {
        let _permit = self.permits.acquire().await.ok()?;
        let url = format!("{}/{video_id}/mqdefault.jpg", self.base);
        let response = self.http.get(url).send().await.ok()?.error_for_status().ok()?;
        let bytes = response.bytes().await.ok()?;

        let image = tokio::task::spawn_blocking(move || decode_square(&bytes)).await.ok()??;
        Some(self.ctx.load_texture(format!("thumb-{video_id}"), image, TextureOptions::LINEAR))
    }
}

/// Decodes an image, crops the centered square (YouTube art is 16:9 with the
/// square cover in the middle) and scales it to [`SIZE`].
fn decode_square(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let side = img.width().min(img.height());
    if side == 0 {
        return None;
    }
    let square = image::imageops::crop_imm(&img, (img.width() - side) / 2, (img.height() - side) / 2, side, side)
        .to_image();
    let scaled = image::imageops::resize(&square, SIZE, SIZE, image::imageops::FilterType::Triangle);
    Some(ColorImage::from_rgba_unmultiplied([SIZE as usize, SIZE as usize], scaled.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    #[test]
    fn wide_images_become_centered_squares() {
        let image = decode_square(&jpeg(320, 180)).unwrap();
        assert_eq!(image.size, [SIZE as usize, SIZE as usize]);
    }

    #[test]
    fn tall_images_become_squares_too() {
        let image = decode_square(&jpeg(90, 200)).unwrap();
        assert_eq!(image.size, [SIZE as usize, SIZE as usize]);
    }

    #[test]
    fn garbage_is_rejected_without_panicking() {
        assert!(decode_square(b"not an image").is_none());
        assert!(decode_square(&[]).is_none());
    }
}
