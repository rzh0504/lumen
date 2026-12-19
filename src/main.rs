mod app;

use std::path::PathBuf;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};

fn main() {
    let initial = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application().run(move |cx: &mut App| {
        cx.bind_keys([KeyBinding::new("ctrl-o", app::OpenFile, None)]);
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
            {
                let initial = initial.clone();
                move |window, cx| cx.new(|cx| app::LumenApp::new(initial.clone(), window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
