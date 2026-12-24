//! Native desktop entrypoint for RPG (Rust PDF Glyph).
#![cfg_attr(windows, windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod app;
mod canvas;
mod chrome;
mod commands;
mod i18n;
mod prefs;
mod tab;
mod tab_nav;
mod theme;

#[cfg(test)]
mod tests;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let initial_files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let viewport = egui::ViewportBuilder::default()
        .with_title("RPG — Rust PDF Glyph")
        .with_inner_size([1320.0, 860.0])
        .with_min_inner_size([720.0, 480.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    let ctx = egui::Context::default();
    eframe::run_native_ext(
        "RPG — Rust PDF Glyph",
        options,
        Some(ctx),
        Box::new(move |cc| Ok(Box::new(app::RpgApp::new(cc, initial_files)))),
    )
}
