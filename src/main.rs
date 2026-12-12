use std::sync::Arc;

use scrivano::audio_devices::AppSettings;
use scrivano::coordinator::Command;
use scrivano::recording_control::{ControlHub, Origin};
use scrivano::single_instance::{self, Role};
use scrivano::transcription::init_whisper;
use scrivano::ui::{App, LOGO_PNG};

fn main() -> eframe::Result<()> {
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // A second launch brings the running window to the front and exits. Problems with
    // the lock or the socket never prevent opening Scrivano.
    let instance = match single_instance::acquire(&single_instance::default_dir()) {
        Ok(Role::Primary(primary)) => Some(primary),
        Ok(Role::Delivered) => {
            eprintln!("[main] Scrivano ya está abierto: se muestra su ventana.");
            return Ok(());
        }
        Ok(Role::Unreachable(e)) => {
            eprintln!("[main] Scrivano ya está abierto pero no responde ({e}).");
            return Ok(());
        }
        Err(e) => {
            eprintln!("[main] Sin control de instancia única: {e}");
            None
        }
    };

    let settings = AppSettings::load();
    let model_path = settings.whisper_model.clone();
    let hub = Arc::new(ControlHub::new(settings.tray_icon_mode));
    if let Some(primary) = instance {
        let hub = hub.clone();
        if let Err(e) = primary.serve(move |_show| {
            hub.dispatch(Command::Show, Origin::Instance);
        }) {
            eprintln!("[main] Sin control de instancia única: {e}");
        }
    }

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

    // The tray runs on its own thread and only talks to the hub; without it, recording
    // works the same (the window minimizes instead of hiding).
    #[cfg(all(target_os = "linux", feature = "tray-icon"))]
    let tray = scrivano::tray::spawn(hub.clone());
    #[cfg(not(all(target_os = "linux", feature = "tray-icon")))]
    eprintln!("[main] Bandeja del sistema deshabilitada (compila con la feature 'tray-icon')");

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

    let result = eframe::run_native(
        "Scrivano",
        options,
        Box::new(move |cc| Box::new(App::new(cc, ctx, settings, hub))),
    );
    #[cfg(all(target_os = "linux", feature = "tray-icon"))]
    drop(tray);
    result
}
