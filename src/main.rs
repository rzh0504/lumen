mod app;
mod associations;
mod single_instance;

use std::path::PathBuf;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};

fn main() {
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

    let initial = paths.into_iter().next();
    gpui_platform::application().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-o", app::OpenFile, None),
            KeyBinding::new("ctrl-shift-o", app::OpenFolder, None),
            KeyBinding::new("escape", app::CloseMenu, None),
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
        ]);
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Lumen".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| app::LumenApp::new(initial.clone(), server, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
