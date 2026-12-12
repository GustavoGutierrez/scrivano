use scrivano::audio_devices::AppSettings;
use scrivano::transcription::init_whisper;
use scrivano::ui::{App, LOGO_PNG};

#[cfg(feature = "tray-icon")]
use tray_icon::{Icon, TrayIconBuilder};

#[cfg(feature = "tray-icon")]
fn create_tray_icon() -> tray_icon::TrayIcon {
    use image::{ImageBuffer, Rgba};
    let mut img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(16, 16);
    for pixel in img.pixels_mut() {
        pixel.0 = [30, 180, 60, 255];
    }
    let icon = Icon::from_rgba(img.into_raw(), 16, 16).expect("Failed to create tray icon");

    TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip("Scrivano")
        .build()
        .expect("Failed to build tray icon")
}

fn main() -> eframe::Result<()> {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let settings = AppSettings::load();
    let model_path = settings.whisper_model.clone();

    eprintln!("[main] Cargando modelo: {}", model_path);
    // Without a model the app still opens: it can record, and "Estado y ayuda" explains
    // how to add one (closing silently would leave the user with no clue).
    let ctx = match init_whisper(&model_path, settings.whisper_use_gpu) {
        Ok((ctx, _backend)) => Some(ctx),
        Err(e) => {
            eprintln!("[main] No se pudo cargar el modelo Whisper: {:#}", e);
            None
        }
    };

    #[cfg(feature = "tray-icon")]
    let _tray = create_tray_icon();

    #[cfg(not(feature = "tray-icon"))]
    eprintln!("[main] Tray icon deshabilitado (compila sin feature 'tray-icon')");

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Scrivano")
        .with_app_id("scrivano")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([640.0, 480.0]);
    match eframe::icon_data::from_png_bytes(LOGO_PNG) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => eprintln!("[main] No se pudo cargar el icono de la ventana: {}", e),
    }
    let options = eframe::NativeOptions {
        viewport,
        // Let eframe report the OS theme where winit knows it; the app also asks the
        // desktop (gsettings) and applies its own palette (see ui::shell::sync_theme).
        follow_system_theme: true,
        default_theme: eframe::Theme::Dark,
        ..Default::default()
    };

    eframe::run_native(
        "Scrivano",
        options,
        Box::new(move |cc| Box::new(App::new(cc, ctx, settings))),
    )
}
