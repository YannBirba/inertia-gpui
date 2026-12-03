//! The demo desktop application: pages, widgets and the window shell.

pub mod pages;
pub mod ui;

/// Start the demo backend in this process, on a free local port, and
/// return its URL. It runs on its own Tokio runtime until the process ends.
pub fn start_embedded_backend() -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("demo-backend".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("a Tokio runtime for the demo backend");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("a free local port");
                let _ = sender.send(listener.local_addr().expect("a local address"));
                if let Err(error) = inertia_gpui_demo_backend::serve(listener).await {
                    eprintln!("the demo backend stopped: {error}");
                }
            });
        })
        .expect("a thread for the demo backend");
    format!(
        "http://{}",
        receiver.recv().expect("the demo backend's address")
    )
}

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::FluentBuilder, rgb,
};
use inertia_gpui::gpui::{InertiaApp, InertiaEvent, PageRegistry, Status};
use inertia_gpui::realtime::RealtimeEvent;
use inertia_gpui::{Client, VisitOptions};

use crate::ui::{DANGER, button};

/// The window: a navigation bar, flash messages and the current page.
pub struct Shell {
    pub app: Entity<InertiaApp>,
    pub notice: Option<(SharedString, bool)>,
    /// The state of the realtime connection, for the navigation bar.
    pub live: SharedString,
}

/// The realtime server of a backend: the demo serves the Pusher protocol
/// on its own port (`INERTIA_REVERB_URL` and `INERTIA_REVERB_KEY` point
/// elsewhere, for a real Reverb).
fn reverb(client: &Client) -> (String, String) {
    let server = std::env::var("INERTIA_REVERB_URL").unwrap_or_else(|_| {
        let mut url = client.config().base_url.clone();
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        let _ = url.set_scheme(scheme);
        url.set_path("");
        url.to_string()
    });
    let key = std::env::var("INERTIA_REVERB_KEY").unwrap_or_else(|_| "demo-key".into());
    (server, key)
}

impl Shell {
    /// Build the window content and start the first visit.
    pub fn new(client: Client, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let registry = PageRegistry::new()
            .register::<pages::Home>("Home")
            .register::<pages::UsersIndex>("Users/Index")
            .register::<pages::UsersCreate>("Users/Create")
            .register::<pages::UsersShow>("Users/Show")
            .register::<pages::Dashboard>("Dashboard")
            .register::<pages::Profile>("Profile")
            .register::<pages::Login>("Auth/Login")
            .register::<pages::Live>("Live")
            .register::<pages::Feed>("Feed")
            .register::<pages::Documents>("Documents")
            .register::<pages::NotFound>("Errors/NotFound");

        let app = cx.new(|_| {
            InertiaApp::new(client, registry)
                .with_title(|page| Some(format!("Inertia GPUI — {}", page.component)))
        });

        cx.subscribe(&app, |this, _, event: &InertiaEvent, cx| {
            this.notice = match event {
                InertiaEvent::Flash(flash) => flash
                    .get("message")
                    .and_then(|message| message.as_str())
                    .map(|message| (message.to_owned().into(), false)),
                InertiaEvent::Failed(error) => Some((error.to_string().into(), true)),
                InertiaEvent::External(url) => {
                    cx.open_url(url.as_str());
                    None
                }
                InertiaEvent::Navigated { .. } => return,
                InertiaEvent::Realtime(event) => {
                    this.live = match event {
                        RealtimeEvent::Connected { .. } => "live: connected".into(),
                        RealtimeEvent::Subscribed { channel } => format!("live: {channel}").into(),
                        RealtimeEvent::Disconnected { .. } => "live: reconnecting…".into(),
                        RealtimeEvent::Closed { .. } => "live: off".into(),
                        RealtimeEvent::SubscriptionFailed { channel, error } => {
                            format!("live: {channel} refused ({error})").into()
                        }
                        RealtimeEvent::Broadcast(_) | RealtimeEvent::Presence { .. } => return,
                    };
                    cx.notify();
                    return;
                }
                _ => None,
            };
            cx.notify();
        })
        .detach();

        let (server, key) = reverb(&client_of(&app, cx));
        app.update(cx, |app, cx| {
            if let Err(error) = app.connect_reverb(&server, &key, window, cx) {
                tracing_warn(&error.to_string());
            }
            app.visit("/", VisitOptions::get(), window, cx)
        });

        Self {
            app,
            notice: None,
            live: "live: connecting…".into(),
        }
    }
}

fn client_of(app: &Entity<InertiaApp>, cx: &Context<Shell>) -> Client {
    app.read(cx).client().clone()
}

fn tracing_warn(message: &str) {
    eprintln!("realtime disabled: {message}");
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link =
            |id: &'static str, label: &'static str, url: &'static str, app: Entity<InertiaApp>| {
                button(id, label, move |_, window, cx| {
                    app.update(cx, |app, cx| {
                        app.visit(url, VisitOptions::get(), window, cx)
                    })
                })
            };
        let app = self.app.clone();
        let loading = matches!(self.app.read(cx).status(), Status::Loading);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x111827))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .p_3()
                    .border_b_1()
                    .border_color(rgb(ui::BORDER))
                    .child(button("back", "←", {
                        let app = app.clone();
                        move |_, window, cx| app.update(cx, |app, cx| app.back(window, cx))
                    }))
                    .child(link("nav-home", "Home", "/", app.clone()))
                    .child(link("nav-users", "Users", "/users", app.clone()))
                    .child(link(
                        "nav-dashboard",
                        "Dashboard",
                        "/dashboard",
                        app.clone(),
                    ))
                    .child(link("nav-profile", "Profile", "/profile", app.clone()))
                    .child(link("nav-login", "Log in", "/login", app.clone()))
                    .child(link("nav-feed", "Feed", "/feed", app.clone()))
                    .child(link("nav-live", "Live", "/live", app.clone()))
                    .child(link(
                        "nav-documents",
                        "Documents",
                        "/documents",
                        app.clone(),
                    ))
                    .child(
                        div()
                            .ml_auto()
                            .text_color(rgb(ui::MUTED))
                            .child(self.live.clone()),
                    )
                    .when(loading, |el| {
                        el.child(div().text_color(rgb(ui::MUTED)).child("Loading…"))
                    }),
            )
            .when_some(self.notice.clone(), |el, (message, is_error)| {
                el.child(
                    div()
                        .px_6()
                        .py_2()
                        .bg(rgb(if is_error { 0xfee2e2 } else { 0xdcfce7 }))
                        .text_color(rgb(if is_error { DANGER } else { 0x166534 }))
                        .child(message),
                )
            })
            .child(div().flex_1().child(self.app.clone()))
    }
}
