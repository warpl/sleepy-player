//! Album art: downloads YouTube thumbnails in the background, center-crops
//! them to squares and caches them as GPU textures.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

const DEFAULT_BASE: &str = "https://i.ytimg.com/vi";
/// Stored size; rows draw it at 32-64 px, so this stays sharp on HiDPI.
const SIZE: u32 = 128;
const MAX_CACHED: usize = 500;
const MAX_PARALLEL: usize = 6;

enum Slot {
    Loading,
    /// The art and the color it is dominated by.
    Ready(TextureHandle, Color32),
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

    /// The dominant color of the art for `video_id`, if it has loaded.
    pub fn color(&self, video_id: &str) -> Option<Color32> {
        match self.inner.slots.lock().unwrap_or_else(|p| p.into_inner()).get(video_id) {
            Some(Slot::Ready(_, color)) => Some(*color),
            _ => None,
        }
    }

    /// The art for `key` if it has loaded; the first call starts the download
    /// and the UI is repainted when it finishes. The art is the YouTube
    /// thumbnail for a video id, or lives at `url` as SoundCloud and Spotify
    /// covers do.
    pub fn get_for(&self, key: &str, url: Option<&str>) -> Option<TextureHandle> {
        let video_id = key;
        let mut slots = self.inner.slots.lock().unwrap_or_else(|p| p.into_inner());
        match slots.get(video_id) {
            Some(Slot::Ready(texture, _)) => return Some(texture.clone()),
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
        let url = url.map(str::to_owned);
        self.inner.rt.spawn(async move {
            let slot = match inner.fetch(&id, url).await {
                Some((texture, color)) => Slot::Ready(texture, color),
                None => Slot::Failed,
            };
            inner.slots.lock().unwrap_or_else(|p| p.into_inner()).insert(id, slot);
            inner.ctx.request_repaint();
        });
        None
    }
}

impl Inner {
    async fn fetch(&self, video_id: &str, url: Option<String>) -> Option<(TextureHandle, Color32)> {
        let _permit = self.permits.acquire().await.ok()?;
        let url = url.unwrap_or_else(|| format!("{}/{video_id}/mqdefault.jpg", self.base));
        let response = self.http.get(url).send().await.ok()?.error_for_status().ok()?;
        let bytes = response.bytes().await.ok()?;

        let (image, color) = tokio::task::spawn_blocking(move || decode_square(&bytes)).await.ok()??;
        Some((self.ctx.load_texture(format!("thumb-{video_id}"), image, TextureOptions::LINEAR), color))
    }
}

/// Decodes an image, crops the centered square (YouTube art is 16:9 with the
/// square cover in the middle) and scales it to [`SIZE`].
fn decode_square(bytes: &[u8]) -> Option<(ColorImage, Color32)> {
    let img = image::load_from_memory(bytes).ok()?;
    let side = img.width().min(img.height());
    if side == 0 {
        return None;
    }
    let square = image::imageops::crop_imm(&img, (img.width() - side) / 2, (img.height() - side) / 2, side, side)
        .to_image();
    let scaled = image::imageops::resize(&square, SIZE, SIZE, image::imageops::FilterType::Triangle);
    let color = dominant_color(scaled.as_raw());
    Some((ColorImage::from_rgba_unmultiplied([SIZE as usize, SIZE as usize], scaled.as_raw()), color))
}

/// The color that best represents the art: vivid, bright pixels count most, so
/// a mostly-white cover with a red heart reads as red. Gray art falls back to
/// its plain average. The result is lifted to a minimum brightness so it can
/// tint dark backgrounds visibly.
pub fn dominant_color(rgba: &[u8]) -> Color32 {
    let (mut weighted, mut weight_sum) = ([0.0_f64; 3], 0.0_f64);
    let (mut plain, mut count) = ([0.0_f64; 3], 0.0_f64);
    for px in rgba.chunks_exact(4) {
        if px[3] < 128 {
            continue;
        }
        let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let saturation = if max > 0.0 { (max - min) / max } else { 0.0 };
        let weight = saturation * saturation * (max / 255.0);
        for (i, c) in [r, g, b].into_iter().enumerate() {
            weighted[i] += c * weight;
            plain[i] += c;
        }
        weight_sum += weight;
        count += 1.0;
    }
    if count == 0.0 {
        return Color32::from_gray(0x60);
    }
    let channels = if weight_sum > count * 0.02 {
        [weighted[0] / weight_sum, weighted[1] / weight_sum, weighted[2] / weight_sum]
    } else {
        [plain[0] / count, plain[1] / count, plain[2] / count]
    };
    // Lift dark colors so the glow shows against a dark background.
    let peak = channels[0].max(channels[1]).max(channels[2]).max(1.0);
    let lift = (150.0 / peak).max(1.0);
    let out = |c: f64| (c * lift).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(out(channels[0]), out(channels[1]), out(channels[2]))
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

    fn solid(r: u8, g: u8, b: u8) -> Vec<u8> {
        std::iter::repeat_n([r, g, b, 255], 64).flatten().collect()
    }

    #[test]
    fn a_vivid_cover_reads_as_its_color() {
        let c = dominant_color(&solid(220, 30, 40));
        assert!(c.r() > 200 && c.g() < 80 && c.b() < 80, "{c:?}");
    }

    #[test]
    fn a_white_cover_with_a_small_red_mark_reads_as_red() {
        let mut pixels = solid(250, 250, 250);
        for px in pixels.chunks_exact_mut(4).take(12) {
            px.copy_from_slice(&[200, 20, 30, 255]);
        }
        let c = dominant_color(&pixels);
        assert!(c.r() > c.g() + 80, "{c:?}");
    }

    #[test]
    fn gray_art_stays_gray_and_black_is_lifted() {
        let gray = dominant_color(&solid(120, 120, 120));
        assert!(gray.r().abs_diff(gray.b()) < 3, "{gray:?}");
        let black = dominant_color(&solid(0, 0, 0));
        assert!(black.r() < 5, "pure black has nothing to lift: {black:?}");
        let dark = dominant_color(&solid(30, 10, 10));
        assert!(dark.r() >= 140, "dark colors are lifted: {dark:?}");
    }

    #[test]
    fn empty_and_transparent_art_do_not_panic() {
        assert_eq!(dominant_color(&[]), Color32::from_gray(0x60));
        assert_eq!(dominant_color(&[10, 20, 30, 0]), Color32::from_gray(0x60));
    }

    #[test]
    fn wide_images_become_centered_squares() {
        let (image, _) = decode_square(&jpeg(320, 180)).unwrap();
        assert_eq!(image.size, [SIZE as usize, SIZE as usize]);
    }

    #[test]
    fn tall_images_become_squares_too() {
        let (image, _) = decode_square(&jpeg(90, 200)).unwrap();
        assert_eq!(image.size, [SIZE as usize, SIZE as usize]);
    }

    #[test]
    fn garbage_is_rejected_without_panicking() {
        assert!(decode_square(b"not an image").is_none());
        assert!(decode_square(&[]).is_none());
    }
}
