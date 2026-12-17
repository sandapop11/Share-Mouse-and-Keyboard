// ShareMouse: share one mouse and keyboard between up to four computers.
// Behaviour follows the rule sheet in MECHANICS.md (rebuilt from the original's code).

// GUI app in every build, debug included: no console window on launch.
#![windows_subsystem = "windows"]

mod app;
mod crypto;
#[cfg(any(not(windows), test))]
mod download;
mod input;
#[cfg(any(target_os = "macos", test))]
mod keys;
mod net;
mod protocol;
mod settings;
mod switching;
mod transfer;
#[cfg(windows)]
mod virtual_files;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let mut screenshot: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--screenshot" {
            screenshot = args.next().map(PathBuf::from);
        }
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ShareMouse")
        .with_inner_size([app::WINDOW_W, app::WINDOW_H])
        .with_min_inner_size([620.0, 460.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        run_and_return: true,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_activate_ignoring_other_apps(false);
        }));
    }

    let shot = screenshot.clone();
    eframe::run_native(
        "ShareMouse",
        options,
        Box::new(move |cc| Ok(Box::new(app::ShareMouse::new(cc, shot)))),
    )
}
