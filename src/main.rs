#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use tfmm::{ui, worker};

fn main() -> eframe::Result {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Team Fortress Media Manager")
            .with_inner_size([540.0, 720.0])
            .with_min_inner_size([470.0, 560.0])
            .with_icon(icon)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Team Fortress Media Manager",
        options,
        Box::new(|cc| {
            ui::set_style(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let (tx, state) = worker::start(move || ctx.request_repaint());
            Ok(Box::new(ui::App::new(tx, state)))
        }),
    )
}
