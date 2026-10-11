//! A small, fast YouTube music player for the desktop.
//!
//! Search and audio downloads are delegated to `yt-dlp`; playback is local
//! via rodio, so nothing runs in a browser engine.

mod app;
mod audio;
mod library_ui;
mod theme;
mod thumbs;
mod widgets;
mod ytdlp;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("YT Music")
            .with_inner_size([1240.0, 780.0])
            .with_min_inner_size([1000.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "YT Music",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::App::new(cc.egui_ctx.clone())))
        }),
    )
}
