//! The demo desktop application: pages, widgets and the window shell.

pub mod pages;
pub mod ui;

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, prelude::FluentBuilder, rgb,
};
use inertia_gpui::gpui::{InertiaApp, InertiaEvent, PageRegistry, Status};
use inertia_gpui::{Client, VisitOptions};

use crate::ui::{DANGER, button};

/// The window: a navigation bar, flash messages and the current page.
pub struct Shell {
    pub app: Entity<InertiaApp>,
    pub notice: Option<(SharedString, bool)>,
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
                _ => None,
            };
            cx.notify();
        })
        .detach();

        app.update(cx, |app, cx| {
            app.visit("/", VisitOptions::get(), window, cx)
        });

        Self { app, notice: None }
    }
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
                    .child(link("nav-live", "Live", "/live", app.clone()))
                    .child(link(
                        "nav-documents",
                        "Documents",
                        "/documents",
                        app.clone(),
                    ))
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
