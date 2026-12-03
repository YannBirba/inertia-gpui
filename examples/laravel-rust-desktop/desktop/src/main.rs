//! The inertia-gpui kitchen sink: a native desktop client for the demo
//! Inertia backend.
//!
//! `cargo run -p inertia-gpui-demo-desktop --ignore-rust-version` starts the
//! demo backend inside the app, so it runs on its own. Set
//! `INERTIA_BACKEND_URL` to use a backend running elsewhere instead (for
//! instance `cargo run -p inertia-gpui-demo-backend --ignore-rust-version`,
//! on `http://127.0.0.1:8000`).

use gpui::{App, AppContext, Application, Bounds, WindowBounds, WindowOptions, px, size};
use inertia_gpui::Client;
use inertia_gpui_demo_desktop::Shell;

fn main() {
    let backend = std::env::var("INERTIA_BACKEND_URL")
        .unwrap_or_else(|_| inertia_gpui_demo_desktop::start_embedded_backend());
    let client = Client::connect(&backend).expect("a valid backend URL");

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Shell::new(client, window, cx)),
        )
        .expect("a window");
        cx.activate(true);
    });
}
