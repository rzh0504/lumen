#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod associations;
mod platform;
mod single_instance;
mod theme;

use std::path::PathBuf;

use gpui::{
    App, Bounds, KeyBinding, NoAction, TitlebarOptions, WindowBounds, WindowOptions, point,
    prelude::*, px, size,
};
use lumen::core::settings::Settings;

fn main() {
    install_panic_log();
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    if single_instance::forward(&paths).is_ok() {
        return;
    }
    let server = match single_instance::listen() {
        Ok(server) => Some(server),
        Err(_) => {
            if single_instance::forward(&paths).is_ok() {
                return;
            }
            None
        }
    };

    let settings = Settings::load();
    let stored_bounds = settings.window_bounds.filter(|_| settings.remember_window);
    let initial = paths.into_iter().next();

    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            cx.bind_keys([
                KeyBinding::new("ctrl-o", app::OpenFile, None),
                KeyBinding::new("ctrl-shift-o", app::OpenFolder, None),
                KeyBinding::new("ctrl-,", app::OpenSettings, None),
                KeyBinding::new("f11", app::ToggleFullscreen, None),
                KeyBinding::new("f10", app::ToggleBorderless, None),
                KeyBinding::new("escape", app::Escape, None),
                KeyBinding::new("left", app::PrevImage, None),
                KeyBinding::new("up", app::PrevImage, None),
                KeyBinding::new("pageup", app::PrevImage, None),
                KeyBinding::new("shift-space", app::PrevImage, None),
                KeyBinding::new("right", app::NextImage, None),
                KeyBinding::new("down", app::NextImage, None),
                KeyBinding::new("pagedown", app::NextImage, None),
                KeyBinding::new("space", app::NextImage, None),
                KeyBinding::new("home", app::FirstImage, None),
                KeyBinding::new("end", app::LastImage, None),
                KeyBinding::new("0", app::ZoomFit, None),
                KeyBinding::new("1", app::ZoomActual, None),
                KeyBinding::new("=", app::ZoomIn, None),
                KeyBinding::new("-", app::ZoomOut, None),
                KeyBinding::new("ctrl-c", app::CopyImage, None),
                KeyBinding::new("ctrl-shift-s", app::SaveImageAs, None),
                KeyBinding::new("delete", app::DeleteImage, None),
                KeyBinding::new("f2", app::RenameImage, None),
                KeyBinding::new("enter", app::ConfirmRename, None),
                KeyBinding::new("ctrl-e", app::EditImage, None),
                KeyBinding::new("0", NoAction {}, Some("TextInput")),
                KeyBinding::new("1", NoAction {}, Some("TextInput")),
                KeyBinding::new("=", NoAction {}, Some("TextInput")),
                KeyBinding::new("-", NoAction {}, Some("TextInput")),
                KeyBinding::new("space", NoAction {}, Some("TextInput")),
                KeyBinding::new("shift-space", NoAction {}, Some("TextInput")),
                KeyBinding::new("up", NoAction {}, Some("TextInput")),
                KeyBinding::new("down", NoAction {}, Some("TextInput")),
                KeyBinding::new("pageup", NoAction {}, Some("TextInput")),
                KeyBinding::new("pagedown", NoAction {}, Some("TextInput")),
                KeyBinding::new("f2", NoAction {}, Some("TextInput")),
                KeyBinding::new("f10", NoAction {}, Some("TextInput")),
                KeyBinding::new("f11", NoAction {}, Some("TextInput")),
                KeyBinding::new("ctrl-o", NoAction {}, Some("TextInput")),
                KeyBinding::new("ctrl-shift-o", NoAction {}, Some("TextInput")),
                KeyBinding::new("ctrl-,", NoAction {}, Some("TextInput")),
                KeyBinding::new("ctrl-shift-s", NoAction {}, Some("TextInput")),
                KeyBinding::new("ctrl-e", NoAction {}, Some("TextInput")),
                KeyBinding::new("backspace", app::InputBackspace, Some("TextInput")),
                KeyBinding::new("delete", app::InputDelete, Some("TextInput")),
                KeyBinding::new("left", app::InputLeft, Some("TextInput")),
                KeyBinding::new("right", app::InputRight, Some("TextInput")),
                KeyBinding::new("shift-left", app::InputSelectLeft, Some("TextInput")),
                KeyBinding::new("shift-right", app::InputSelectRight, Some("TextInput")),
                KeyBinding::new("ctrl-a", app::InputSelectAll, Some("TextInput")),
                KeyBinding::new("ctrl-v", app::InputPaste, Some("TextInput")),
                KeyBinding::new("ctrl-c", app::InputCopy, Some("TextInput")),
                KeyBinding::new("ctrl-x", app::InputCut, Some("TextInput")),
                KeyBinding::new("home", app::InputHome, Some("TextInput")),
                KeyBinding::new("end", app::InputEnd, Some("TextInput")),
            ]);
            let bounds = match stored_bounds {
                Some(bounds) => Bounds {
                    origin: point(px(bounds.x), px(bounds.y)),
                    size: size(px(bounds.width), px(bounds.height)),
                },
                None => Bounds::centered(None, size(px(1120.), px(740.)), cx),
            };
            let settings_for_app = settings.clone();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Lumen".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        app::LumenApp::new(initial.clone(), server, settings_for_app, window, cx)
                    })
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

fn install_panic_log() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("lumen");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("crash.log");
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let location = info
            .location()
            .map(|location| {
                format!(
                    "{}:{}:{}",
                    location.file(),
                    location.line(),
                    location.column()
                )
            })
            .unwrap_or_else(|| "unknown".into());
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".into());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            use std::io::Write as _;
            let _ = writeln!(file, "[{timestamp}] panic at {location}: {payload}");
        }
        default_hook(info);
    }));
}
