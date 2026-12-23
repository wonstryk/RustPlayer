#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Rust Player: a lightweight music and video player with YouTube downloads.

mod app;
mod audio;
mod downloader;
mod export;
mod history;
mod library;
mod theme;
mod tools;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Player")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([860.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Player",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
