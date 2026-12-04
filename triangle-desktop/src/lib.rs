pub mod app;
pub mod config;
pub mod duration;
pub mod library;
pub mod log_buffer;
pub mod mpv_ffi;
pub mod theme;
pub mod thumbnail;
pub mod video_player;

use std::sync::Arc;

use eframe::egui;

pub const APP_ICON_PNG: &[u8] = include_bytes!("../../Assets/Triangle-icon.png");

fn load_window_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

pub fn run() -> eframe::Result<()> {
    let log_buffer = log_buffer::LogBuffer::new();
    log_buffer::init_tracing(log_buffer.clone());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Triangle")
        .with_inner_size([1180.0, 740.0])
        .with_min_inner_size([840.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Triangle",
        native_options,
        Box::new(move |cc| Ok(Box::new(app::TriangleApp::new(cc, log_buffer)))),
    )
}
