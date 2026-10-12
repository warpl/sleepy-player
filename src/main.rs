//! A small, fast YouTube music player for the desktop.
//!
//! Search and audio downloads are delegated to `yt-dlp`; playback is local
//! via rodio, so nothing runs in a browser engine.

// Release builds on Windows are GUI programs, so double-clicking the .exe does
// not open a terminal. Debug builds keep the console for log output.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod anim;
mod app;
mod audio;
mod fx;
mod layout;
mod library_ui;
mod local_likes;
mod media_keys;
mod settings;
mod theme;
mod theme_ui;
mod thumbs;
mod toast;
mod video;
mod widgets;
mod ytdlp;

use eframe::egui;

/// The window icon. 128 px, not 256: X11 drops larger icons silently. The Windows
/// executable's own icon (`assets/icon.ico`, up to 256 px) is embedded by `build.rs`.
/// The logo, also drawn in the top bar.
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icon-128.png");

fn app_icon() -> Option<egui::IconData> {
    let image = image::load_from_memory(ICON_PNG).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData { rgba: image.into_raw(), width, height })
}

/// With no console, a panic would vanish silently. Append it to a log file
/// (`<cache dir>/ytmusic/crash.log`) and still run the default hook.
fn install_crash_log() {
    let path = dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("ytmusic").join("crash.log");
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let when = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(file, "[unix time {when}] {info}");
        }
        default_hook(info);
    }));
}

fn main() -> eframe::Result {
    install_crash_log();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Sleepy Player")
        .with_app_id("sleepy-player")
        .with_inner_size([1240.0, 780.0])
        .with_min_inner_size([1000.0, 600.0]);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };

    eframe::run_native(
        "Sleepy Player",
        options,
        Box::new(|cc| {
            Ok(Box::new(app::App::new(cc.egui_ctx.clone())))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_icon_decodes_to_a_square_image() {
        let icon = app_icon().expect("icon-128.png is a valid PNG");
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        // X11 silently drops icons whose property exceeds ~256 KB.
        assert!(icon.rgba.len() < 200_000);
        // Rounded corners are transparent; the middle is opaque.
        assert_eq!(icon.rgba[3], 0);
        let middle = (64 * 128 + 64) * 4;
        assert_eq!(icon.rgba[middle + 3], 255);
    }
}
