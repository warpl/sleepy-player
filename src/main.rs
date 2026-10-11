//! A small, fast YouTube music player for the desktop.
//!
//! Search and audio downloads are delegated to `yt-dlp`; playback is local
//! via rodio, so nothing runs in a browser engine.

mod app;
mod audio;
mod library_ui;
mod ytdlp;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("YT Music")
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([560.0, 400.0]),
        ..Default::default()
    };

    eframe::run_native(
        "YT Music",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc.egui_ctx.clone())))),
    )
}
