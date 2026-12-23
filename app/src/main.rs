#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod editor_app;
mod i18n;
mod keyboard_lang;
mod keymap;
mod manager;
#[cfg(test)]
mod rdptest;
mod session;
mod session_app;
mod single_instance;
mod store;
mod tabs_app;
mod theme;
#[cfg(test)]
mod uitest;
mod window;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result {
    init_tracing();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let store_path = arg_value(&args, "--store")
        .map(PathBuf::from)
        .unwrap_or_else(store::default_store_path);
    let data_dir = store_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(store::default_data_dir);

    if args.iter().any(|arg| arg == "--edit-new") {
        return editor_app::run(store_path, data_dir, None);
    }
    if let Some(connection_id) = arg_value(&args, "--edit") {
        return editor_app::run(store_path, data_dir, Some(connection_id));
    }
    if let Some(connection_id) = arg_value(&args, "--session") {
        let control_path = arg_value(&args, "--control").map(PathBuf::from);
        return session_app::run(store_path, data_dir, &connection_id, control_path);
    }
    if let Some(connection_id) = arg_value(&args, "--tabs") {
        let control_path = arg_value(&args, "--control").map(PathBuf::from);
        let request_dir = arg_value(&args, "--control-dir").map(PathBuf::from);
        return tabs_app::run(
            store_path,
            data_dir,
            &connection_id,
            control_path,
            request_dir,
        );
    }

    if let Some(dir) = arg_value(&args, "--import") {
        match store::Store::load_or_default(store_path, data_dir) {
            Ok(mut store) => match store.import_rdp_dir(Path::new(&dir)) {
                Ok(report) => {
                    if let Err(error) = store.save() {
                        eprintln!("Could not save: {error:#}");
                        return Ok(());
                    }
                    println!(
                        "Imported: {}, skipped: {}, files: {}",
                        report.imported, report.skipped, report.files
                    );
                }
                Err(error) => eprintln!("Import failed: {error:#}"),
            },
            Err(error) => eprintln!("Load failed: {error:#}"),
        }
        return Ok(());
    }

    let _manager_instance = match single_instance::acquire(&data_dir) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => {
            single_instance::reveal_running_manager();
            return Ok(());
        }
        Err(error) => {
            tracing::warn!(%error, "Could not create the manager instance lock");
            None
        }
    };
    manager::run(store_path, data_dir)
}

/// The window every window of the application starts from: with its title, and with the
/// application's own icon. The window frame puts its icon on a running application that is
/// not handed one, and the Dock then shows that icon instead of the bundle's.
pub fn viewport(title: impl Into<String>) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        // Matches the installed .desktop file on Linux (Wayland uses it to find the icon)
        // and groups every Ferrite window under one application on Windows.
        .with_app_id("io.ferrite.FerriteRDP")
        .with_icon(app_icon())
}

/// The application's icon, the picture the bundle is installed with.
fn app_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/AppIcon.png"))
        .expect("the application icon is a valid image")
        .to_rgba8();
    egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto_sans".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSans-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "noto_arabic".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSansArabic-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "noto_sc".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/NotoSansCJKsc-Regular.otf"
        ))),
    );
    let proportional = fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    proportional.insert(0, "noto_sans".to_owned());
    proportional.push("noto_arabic".to_owned());
    proportional.push("noto_sc".to_owned());
    let monospace = fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default();
    monospace.push("noto_sans".to_owned());
    monospace.push("noto_arabic".to_owned());
    monospace.push("noto_sc".to_owned());
    ctx.set_fonts(fonts);
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if let Some(value) = arg.strip_prefix(&format!("{name}=")) {
            return Some(value.to_owned());
        }
        if arg == name {
            return args.get(index + 1).cloned();
        }
        index += 1;
    }
    None
}

fn init_tracing() {
    let filter = std::env::var("FERRITE_RDP_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .unwrap_or_else(|_| "warn,ferrite_rdp=info".to_owned());
    let filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_icon_handed_to_the_windows_is_the_applications_own() {
        // Without an icon the window frame falls back to its own logo.
        let icon = crate::viewport("Test")
            .icon
            .expect("the windows get an icon");
        assert_ne!(*icon, egui::IconData::default());
        assert_eq!((icon.width, icon.height), (1024, 1024));
        assert_eq!(icon.rgba.len(), 1024 * 1024 * 4);
    }
}
