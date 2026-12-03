//! The pages: one GPUI view per Inertia component the backend renders.

use std::time::Duration;

use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, PathPromptOptions,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder, px, rgb,
};
use inertia_gpui::forms::Form;
use inertia_gpui::gpui::{InertiaPage, Navigator, Poll};
use inertia_gpui::navigation::ScrollMergeIntent;
use inertia_gpui::props::{PropState, prop_state};
use inertia_gpui::realtime::LiveSubscriptions;
use inertia_gpui::transport::Method;
use inertia_gpui::{FilePart, Page, VisitOptions};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ui::{MUTED, TextField, button, error_text, title};

/// Start a form submission and record its outcome on the page when it ends.
fn submit<P: 'static>(
    inertia: &Navigator,
    form: &mut Form,
    url: &str,
    method: Method,
    pick: fn(&mut P) -> &mut Form,
    window: &mut Window,
    cx: &mut Context<P>,
) {
    let options = form.start(method);
    let task = inertia.submit(url, options, window, cx);
    cx.spawn(async move |this, cx| {
        let result = task.await;
        this.update(cx, |page, cx| {
            pick(page).finish(&result);
            cx.notify();
        })
        .ok();
    })
    .detach();
    cx.notify();
}

fn page_shell() -> gpui::Div {
    div().flex().flex_col().gap_3().p_6()
}

// ---------------------------------------------------------------- Home (the tour)

/// What each page of the kitchen sink shows.
pub const TOUR: &[(&str, &str, &str)] = &[
    (
        "/users",
        "Users",
        "CRUD without a REST API: validation errors, flash messages, redirects, prefetching",
    ),
    (
        "/dashboard",
        "Dashboard",
        "Deferred props loaded after the page, polling, a once prop",
    ),
    (
        "/feed",
        "Feed",
        "Infinite scroll: pages merged into the same view, URL kept",
    ),
    (
        "/live",
        "Live",
        "Live props over WebSockets (Reverb protocol): updates pushed by the server",
    ),
    (
        "/documents",
        "Documents",
        "Multipart uploads with the native file dialog",
    ),
    ("/profile", "Profile", "Shared props and the session"),
    (
        "/login",
        "Log in",
        "Sessions, CSRF, logout clearing the history",
    ),
    (
        "/away",
        "Away",
        "An external redirect, opened in your browser",
    ),
];

pub struct Home {
    greeting: String,
    inertia: Navigator,
}

impl InertiaPage for Home {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, cx: &mut Context<Self>) -> Self {
        // The users list is the likely next step: fetch it now, so opening it is instant.
        inertia.prefetch("/users", cx);
        Self {
            greeting: page
                .prop("greeting")
                .and_then(Result::ok)
                .unwrap_or_default(),
            inertia,
        }
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        page_shell()
            .child(title(self.greeting.clone()))
            .child(div().text_color(rgb(MUTED)).child(
                "This window is native GPUI. Every page comes from an Inertia backend: no browser, no HTML, no JavaScript.",
            ))
            .children(TOUR.iter().map(|(url, name, what)| {
                let nav = self.inertia.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button(
                        SharedString::from(format!("tour-{name}")),
                        *name,
                        move |_, window, cx| nav.visit(url, VisitOptions::get(), window, cx),
                    ))
                    .child(div().text_color(rgb(MUTED)).child(*what))
            }))
    }
}

// ---------------------------------------------------------------- Feed (infinite scroll)

#[derive(Debug, Clone, Deserialize)]
pub struct Post {
    pub id: u64,
    pub title: String,
}

pub struct Feed {
    pub posts: Vec<Post>,
    pub has_more: bool,
    inertia: Navigator,
}

impl Feed {
    fn read(&mut self, page: &Page) {
        self.posts = page
            .prop("posts.data")
            .and_then(Result::ok)
            .unwrap_or_default();
        self.has_more = page
            .metadata
            .scroll_props
            .get("posts")
            .is_some_and(|scroll| {
                scroll
                    .next_page
                    .as_ref()
                    .is_some_and(|next| !next.is_null())
            });
    }

    /// Load the next page; it's appended to the list.
    pub fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inertia
            .load_scroll_page("posts", ScrollMergeIntent::Append, window, cx);
    }
}

impl InertiaPage for Feed {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        let mut feed = Self {
            posts: Vec::new(),
            has_more: false,
            inertia,
        };
        feed.read(page);
        feed
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.read(page);
        cx.notify();
    }
}

impl Render for Feed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        page_shell()
            .child(title("Feed"))
            .child(div().text_color(rgb(MUTED)).child(format!(
                "{} posts loaded. Each page is merged into this view; the URL stays /feed.",
                self.posts.len()
            )))
            .child(
                div()
                    .id("posts")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(
                        self.posts
                            .iter()
                            .map(|post| div().child(post.title.clone())),
                    ),
            )
            .when(self.has_more, |el| {
                el.child(button("more", "Load more", move |_, window, cx| {
                    let _ = this.update(cx, |feed, cx| feed.load_more(window, cx));
                }))
            })
            .when(!self.has_more, |el| {
                el.child(div().text_color(rgb(MUTED)).child("That's everything."))
            })
    }
}

// ---------------------------------------------------------------- Users

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
}

pub struct UsersIndex {
    pub users: Vec<User>,
    inertia: Navigator,
}

impl InertiaPage for UsersIndex {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            users: page.prop("users").and_then(Result::ok).unwrap_or_default(),
            inertia,
        }
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.users = page.prop("users").and_then(Result::ok).unwrap_or_default();
        cx.notify();
    }
}

impl Render for UsersIndex {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let nav = self.inertia.clone();
        page_shell()
            .child(title("Users"))
            .child(button("new-user", "New user", move |_, window, cx| {
                nav.visit("/users/create", VisitOptions::get(), window, cx)
            }))
            .children(self.users.iter().map(|user| {
                let nav = self.inertia.clone();
                let url = format!("/users/{}", user.id);
                div()
                    .id(("user", user.id as usize))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0xf3f4f6)))
                    .p_2()
                    .rounded_md()
                    .child(format!("{} — {}", user.name, user.email))
                    .on_click(move |_, window, cx| nav.visit(&url, VisitOptions::get(), window, cx))
            }))
    }
}

pub struct UsersCreate {
    pub name: Entity<TextField>,
    pub email: Entity<TextField>,
    pub form: Form,
    inertia: Navigator,
}

impl UsersCreate {
    /// Submit the form (the "Save" button).
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_owned();
        let email = self.email.read(cx).value().to_owned();
        self.form.set("name", name);
        self.form.set("email", email);
        submit(
            &self.inertia,
            &mut self.form,
            "/users",
            Method::Post,
            |p: &mut Self| &mut p.form,
            window,
            cx,
        );
    }
}

impl InertiaPage for UsersCreate {
    fn new(_: &Page, inertia: Navigator, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            name: cx.new(|cx| TextField::new("Name", "", cx)),
            email: cx.new(|cx| TextField::new("Email", "", cx)),
            form: Form::new(json!({ "name": "", "email": "" })),
            inertia,
        }
    }
}

impl Render for UsersCreate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page_shell()
            .child(title("New user"))
            .child(self.name.clone())
            .child(error_text(self.form.error("name")))
            .child(self.email.clone())
            .child(error_text(self.form.error("email")))
            .child(button(
                "save",
                if self.form.processing() {
                    "Saving…"
                } else {
                    "Save"
                },
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ))
    }
}

pub struct UsersShow {
    pub user: Option<User>,
    name: Entity<TextField>,
    form: Form,
    inertia: Navigator,
}

impl InertiaPage for UsersShow {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let user: Option<User> = page.prop("user").and_then(Result::ok);
        let name = user
            .as_ref()
            .map(|user| user.name.clone())
            .unwrap_or_default();
        Self {
            name: cx.new(|cx| TextField::new("Name", name, cx)),
            user,
            form: Form::new(json!({ "name": "", "email": "" })),
            inertia,
        }
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.user = page.prop("user").and_then(Result::ok);
        cx.notify();
    }
}

impl Render for UsersShow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(user) = self.user.clone() else {
            return page_shell().child(title("Unknown user"));
        };
        let url = format!("/users/{}", user.id);
        let delete_url = url.clone();
        let nav = self.inertia.clone();

        page_shell()
            .child(title(user.name.clone()))
            .child(div().text_color(rgb(MUTED)).child(user.email.clone()))
            .child(self.name.clone())
            .child(error_text(self.form.error("name")))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button(
                        "rename",
                        "Rename",
                        cx.listener(move |this, _, window, cx| {
                            let name = this.name.read(cx).value().to_owned();
                            this.form.set("name", name);
                            this.form.set("email", user.email.clone());
                            submit(
                                &this.inertia,
                                &mut this.form,
                                &url,
                                Method::Patch,
                                |p: &mut Self| &mut p.form,
                                window,
                                cx,
                            );
                        }),
                    ))
                    .child(button("delete", "Delete", move |_, window, cx| {
                        nav.visit(&delete_url, VisitOptions::delete(), window, cx)
                    })),
            )
    }
}

// ---------------------------------------------------------------- Dashboard (deferred props + polling)

pub struct Dashboard {
    pub page: Page,
    _poll: Option<Task<()>>,
}

impl InertiaPage for Dashboard {
    fn new(page: &Page, inertia: Navigator, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Refresh the stats every 10 seconds while the window is active.
        let poll = Poll::every(Duration::from_secs(10))
            .only(["stats"])
            .start(&inertia, window, cx);
        Self {
            page: page.clone(),
            _poll: Some(poll),
        }
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.page = page.clone();
        cx.notify();
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let stats = match prop_state(&self.page, "stats") {
            PropState::Loaded => format!(
                "{} users",
                self.page.get("stats.users").cloned().unwrap_or(Value::Null)
            ),
            PropState::Pending => "Loading statistics…".into(),
            PropState::Rescued => "Statistics are unavailable.".into(),
            PropState::Missing => "-".into(),
        };
        let plans: Vec<String> = self
            .page
            .prop("plans")
            .and_then(Result::ok)
            .unwrap_or_default();
        page_shell()
            .child(title("Dashboard"))
            .child(div().child(stats))
            .child(div().child(format!("Plans: {}", plans.join(", "))))
            .child(div().text_sm().text_color(rgb(MUTED)).child(
                "`plans` is a once prop: sent on the first visit, then remembered by the client.",
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("`stats` is a deferred prop, polled every 10 s."),
            )
    }
}

// ---------------------------------------------------------------- Profile (shared props)

pub struct Profile {
    user: Option<String>,
    inertia: Navigator,
}

impl InertiaPage for Profile {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            user: page.prop("auth.user").and_then(Result::ok).flatten(),
            inertia,
        }
    }
}

impl Render for Profile {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let nav = self.inertia.clone();
        page_shell()
            .child(title("Profile"))
            .child(match &self.user {
                Some(user) => format!("Signed in as {user} (from the shared `auth` prop)."),
                None => "You're a guest.".to_owned(),
            })
            .when(self.user.is_some(), |el| {
                el.child(button("logout", "Log out", move |_, window, cx| {
                    nav.visit("/logout", VisitOptions::post(json!({})), window, cx)
                }))
            })
    }
}

// ---------------------------------------------------------------- Login

pub struct Login {
    email: Entity<TextField>,
    form: Form,
    inertia: Navigator,
}

impl InertiaPage for Login {
    fn new(_: &Page, inertia: Navigator, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            email: cx.new(|cx| TextField::new("Email", "", cx)),
            form: Form::new(json!({ "email": "" })),
            inertia,
        }
    }
}

impl Render for Login {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page_shell()
            .child(title("Log in"))
            .child(self.email.clone())
            .child(error_text(self.form.error("email")))
            .child(button(
                "login",
                "Log in",
                cx.listener(|this, _, window, cx| {
                    let email = this.email.read(cx).value().to_owned();
                    this.form.set("email", email);
                    submit(
                        &this.inertia,
                        &mut this.form,
                        "/login",
                        Method::Post,
                        |p: &mut Self| &mut p.form,
                        window,
                        cx,
                    );
                }),
            ))
    }
}

// ---------------------------------------------------------------- Live props

/// The order is a live prop: when anyone ships it, the backend broadcasts
/// `OrderUpdated` on `private-orders.1` and `InertiaApp` reloads `order`.
pub struct Live {
    pub page: Page,
    inertia: Navigator,
}

impl Live {
    /// The order's status.
    pub fn status(&self) -> Option<&str> {
        self.page.get("order.status").and_then(Value::as_str)
    }

    /// Move the order to its next status (it broadcasts to every listener,
    /// this window included). The new status shows at once, optimistically;
    /// a failure puts the old one back.
    pub fn ship(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = VisitOptions::post(json!({}))
            .preserve_state()
            .optimistic(|props| {
                let mut order = props.get("order").cloned().unwrap_or_else(|| json!({}));
                let next = match order["status"].as_str() {
                    Some("pending") => "shipped",
                    _ => "delivered",
                };
                order["status"] = json!(next);
                json!({ "order": order })
            });
        self.inertia
            .submit("/orders/1/ship", options, window, cx)
            .detach();
    }
}

impl InertiaPage for Live {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            page: page.clone(),
            inertia,
        }
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.page = page.clone();
        cx.notify();
    }
}

impl Render for Live {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let plan = LiveSubscriptions::for_page(&self.page);
        let signed_in = self
            .page
            .get("auth.user")
            .is_some_and(|user| !user.is_null());
        let this = cx.entity().downgrade();
        page_shell()
            .child(title("Live props"))
            .child(format!("Order #1: {}", self.status().unwrap_or("unknown")))
            .children(plan.subscriptions().map(|sub| {
                div().text_color(rgb(MUTED)).child(format!(
                    "Listening to {} for {}",
                    sub.channel,
                    sub.events.join(", ")
                ))
            }))
            .when(!signed_in, |el| {
                el.child(error_text(Some(
                    "Log in to receive live updates: the channel is private.",
                )))
            })
            .child(button("ship", "Ship the order", move |_, window, cx| {
                let _ = this.update(cx, |page, cx| page.ship(window, cx));
            }))
            .child(div().text_color(rgb(MUTED)).child(
                "Run a second copy of the app and ship from there: this window updates by itself.",
            ))
    }
}

// ---------------------------------------------------------------- Documents (uploads + native dialog)

pub struct Documents {
    uploaded: Option<Value>,
    inertia: Navigator,
}

impl InertiaPage for Documents {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            uploaded: page.flash.get("uploaded").cloned(),
            inertia,
        }
    }

    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.uploaded = page.flash.get("uploaded").cloned();
        cx.notify();
    }
}

impl Render for Documents {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page_shell()
            .child(title("Documents"))
            .child(button(
                "upload",
                "Choose a file…",
                cx.listener(|this, _, window, cx| {
                    // The native file dialog is plain GPUI; Inertia only sends the bytes.
                    let paths = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: None,
                    });
                    let nav = this.inertia.clone();
                    let window_handle = window.window_handle();
                    cx.spawn(async move |_, cx| {
                        let Ok(Ok(Some(paths))) = paths.await else {
                            return;
                        };
                        let Some(file) = paths.first().and_then(|path| FilePart::read(path).ok())
                        else {
                            return;
                        };
                        let options =
                            VisitOptions::post(json!({ "title": file.file_name.clone() }))
                                .file("document", file);
                        let _ = window_handle.update(cx, |_, window, cx| {
                            nav.submit("/documents", options, window, cx).detach()
                        });
                    })
                    .detach();
                }),
            ))
            .when_some(self.uploaded.clone(), |el, uploaded| {
                el.child(format!("Server received: {uploaded}"))
            })
    }
}

// ---------------------------------------------------------------- Errors

pub struct NotFound;

impl InertiaPage for NotFound {
    fn new(_: &Page, _: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        NotFound
    }
}

impl Render for NotFound {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        page_shell().child(title("404 — Not found"))
    }
}
