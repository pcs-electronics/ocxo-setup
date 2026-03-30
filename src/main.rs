mod app;
mod serial;

use app::TokioEguiApp;
use eframe::egui;

fn main() -> eframe::Result {
    let window_title = format!("PCS Electronics OCXO - {}", env!("BUILD_VERSION"));
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([640.0, 760.0]),
        #[cfg(target_os = "windows")]
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    eframe::run_native(
        &window_title,
        native_options,
        Box::new(|cc| {
            let app = TokioEguiApp::new(cc)?;
            Ok(Box::new(app))
        }),
    )
}
