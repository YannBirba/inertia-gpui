//! GPUI integration tests, with GPUI's own test harness and a scripted
//! transport.

#![cfg(feature = "gpui")]

mod support;

use gpui::{Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window, div};
use inertia_gpui::forms::Form;
use inertia_gpui::gpui::{
    InertiaApp, InertiaEvent, InertiaPage, Navigator, PageRegistry, Poll, Status,
};
use inertia_gpui::transport::{HttpResponse, Method};
use inertia_gpui::{Client, ClientConfig, Page, VisitOptions};
use serde_json::{Value, json};
use support::*;

struct Users {
    users: Vec<Value>,
    stats: Option<Value>,
    updates: usize,
    inertia: Navigator,
    form: Form,
}

impl InertiaPage for Users {
    fn new(page: &Page, inertia: Navigator, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            users: page.prop("users").and_then(Result::ok).unwrap_or_default(),
            stats: page.get("stats").cloned(),
            updates: 0,
            inertia,
            form: Form::new(json!({ "name": "" })),
        }
    }

    fn page_updated(&mut self, page: &Page, _window: &mut Window, cx: &mut Context<Self>) {
        self.users = page.prop("users").and_then(Result::ok).unwrap_or_default();
        self.stats = page.get("stats").cloned();
        self.updates += 1;
        cx.notify();
    }
}

impl Render for Users {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct Show;

impl InertiaPage for Show {
    fn new(_: &Page, _: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Show
    }
}

impl Render for Show {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A page that starts polling while it's being mounted.
struct Polled {
    _poll: gpui::Task<()>,
}

impl InertiaPage for Polled {
    fn new(_: &Page, inertia: Navigator, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let poll = Poll::every(std::time::Duration::from_secs(5))
            .only(["stats"])
            .keep_alive()
            .start(&inertia, window, cx);
        Self { _poll: poll }
    }
}

impl Render for Polled {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn users_page(users: Value) -> Value {
    json!({ "component": "Users/Index", "props": { "errors": {}, "users": users }, "url": "/users", "version": "1" })
}

fn setup<'a>(
    cx: &'a mut TestAppContext,
    mock: &Mock,
) -> (Entity<InertiaApp>, &'a mut VisualTestContext) {
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());
    let client = Client::new(config, mock.clone());
    let registry = PageRegistry::new()
        .register::<Users>("Users/Index")
        .register::<Show>("Users/Show")
        .register::<Polled>("Polled");

    cx.add_window_view(|_, _| {
        InertiaApp::new(client, registry).with_title(|page| Some(page.component.clone()))
    })
}

fn visit(app: &Entity<InertiaApp>, cx: &mut VisualTestContext, url: &str, options: VisitOptions) {
    app.update_in(cx, |app, window, cx| app.visit(url, options, window, cx));
    cx.run_until_parked();
}

fn users_view(app: &Entity<InertiaApp>, cx: &mut VisualTestContext) -> Entity<Users> {
    app.read_with(cx, |app, _| {
        app.mounted()
            .unwrap()
            .view
            .clone()
            .downcast::<Users>()
            .unwrap()
    })
}

#[gpui::test]
fn mounts_the_first_page(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(users_page(json!([{ "id": 1 }]))));
    let (app, cx) = setup(cx, &mock);

    visit(&app, cx, "/users", VisitOptions::get());

    app.read_with(cx, |app, _| {
        assert_eq!(app.component(), Some("Users/Index"));
        assert_eq!(app.status(), &Status::Idle);
    });
    let view = users_view(&app, cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.users, vec![json!({ "id": 1 })])
    });
    assert_eq!(cx.window_title().as_deref(), Some("Users/Index"));
}

#[gpui::test]
fn partial_reloads_update_the_same_view_and_navigation_replaces_it(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(users_page(json!([{ "id": 1 }]))));
    mock.reply(page(json!({ "component": "Users/Index", "props": { "users": [{ "id": 1 }, { "id": 2 }] }, "url": "/users", "version": "1" })));
    mock.reply(page(json!({ "component": "Users/Show", "props": { "user": { "id": 2 } }, "url": "/users/2", "version": "1" })));
    let (app, cx) = setup(cx, &mock);

    visit(&app, cx, "/users", VisitOptions::get());
    let first = users_view(&app, cx);

    app.update_in(cx, |app, window, cx| {
        app.reload(VisitOptions::get().only(["users"]), window, cx)
            .detach()
    });
    cx.run_until_parked();

    let same = users_view(&app, cx);
    assert_eq!(
        first.entity_id(),
        same.entity_id(),
        "a partial reload keeps the view"
    );
    same.read_with(cx, |view, _| {
        assert_eq!(view.updates, 1);
        assert_eq!(view.users.len(), 2);
    });

    visit(&app, cx, "/users/2", VisitOptions::get());
    app.read_with(cx, |app, _| assert_eq!(app.component(), Some("Users/Show")));
}

#[gpui::test]
fn deferred_props_load_after_the_first_render(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(json!({
        "component": "Users/Index", "props": { "users": [] }, "url": "/users", "version": "1",
        "deferredProps": { "default": ["stats"] },
    })));
    mock.reply(page(json!({ "component": "Users/Index", "props": { "stats": { "count": 3 } }, "url": "/users", "version": "1" })));
    let (app, cx) = setup(cx, &mock);

    visit(&app, cx, "/users", VisitOptions::get());

    assert_eq!(
        mock.request(1).header("x-inertia-partial-data"),
        Some("stats")
    );
    users_view(&app, cx).read_with(cx, |view, _| {
        assert_eq!(view.stats, Some(json!({ "count": 3 })))
    });
}

#[gpui::test]
fn unknown_components_fail_explicitly(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "../../etc/passwd", "props": {}, "url": "/x", "version": "1" }),
    ));
    let (app, cx) = setup(cx, &mock);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&app, move |_, event: &InertiaEvent, _| {
            sink.borrow_mut().push(format!("{event:?}"))
        })
        .detach()
    });

    visit(&app, cx, "/x", VisitOptions::get());

    app.read_with(cx, |app, _| {
        assert!(app.mounted().is_none());
        assert!(
            matches!(app.status(), Status::Failed(message) if message.contains("../../etc/passwd"))
        );
    });
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| event.contains("UnknownComponent"))
    );
}

#[gpui::test]
fn form_submissions_report_validation_errors_to_the_page(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(users_page(json!([]))));
    mock.reply(redirect(302, "/users"));
    mock.reply(page(json!({
        "component": "Users/Index", "props": { "errors": { "name": "The name field is required." }, "users": [] },
        "url": "/users", "version": "1",
    })));
    let (app, cx) = setup(cx, &mock);
    visit(&app, cx, "/users", VisitOptions::get());
    let view = users_view(&app, cx);

    view.update_in(cx, |view, window, cx| {
        let options = view.form.start(Method::Post);
        let submit = view.inertia.submit("/users", options, window, cx);
        cx.spawn(async move |this, cx| {
            let result = submit.await;
            this.update(cx, |this, cx| {
                this.form.finish(&result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    });
    view.read_with(cx, |view, _| assert!(view.form.processing()));
    cx.run_until_parked();

    view.read_with(cx, |view, _| {
        assert!(!view.form.processing());
        assert_eq!(view.form.error("name"), Some("The name field is required."));
    });
    assert_eq!(mock.request(1).method, Method::Post);
}

#[gpui::test]
fn back_restores_the_previous_view_without_a_request(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(users_page(json!([]))));
    mock.reply(page(
        json!({ "component": "Users/Show", "props": {}, "url": "/users/1", "version": "1" }),
    ));
    let (app, cx) = setup(cx, &mock);
    visit(&app, cx, "/users", VisitOptions::get());
    let navigator = users_view(&app, cx).read_with(cx, |view, _| view.inertia.clone());
    visit(&app, cx, "/users/1", VisitOptions::get());

    cx.update(|window, cx| navigator.back(window, cx));
    cx.run_until_parked();

    app.read_with(cx, |app, _| {
        assert_eq!(app.component(), Some("Users/Index"))
    });
    assert_eq!(mock.request_count(), 2);
}

#[gpui::test]
fn responses_arriving_after_the_app_is_released_are_ignored(cx: &mut TestAppContext) {
    let mock = Mock::new();
    let slow = mock.reply_later();
    let (app, cx) = setup(cx, &mock);

    app.update_in(cx, |app, window, cx| {
        app.visit_with_result("/users", VisitOptions::get(), window, cx)
            .detach()
    });
    cx.run_until_parked();
    let weak = app.downgrade();
    cx.update(|window, _| window.remove_window());
    drop(app);
    cx.run_until_parked();

    let _ = slow.send(page(users_page(json!([]))));
    cx.run_until_parked();

    assert!(weak.upgrade().is_none());
}

#[gpui::test]
fn external_locations_are_published_not_opened(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(conflict(
        "x-inertia-location",
        "https://pay.example.test/checkout",
    ));
    let (app, cx) = setup(cx, &mock);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(None));
    let sink = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(&app, move |_, event: &InertiaEvent, _| {
            if let InertiaEvent::External(url) = event {
                *sink.borrow_mut() = Some(url.to_string());
            }
        })
        .detach()
    });

    visit(&app, cx, "/checkout", VisitOptions::post(json!({})));

    assert_eq!(
        opened.borrow().as_deref(),
        Some("https://pay.example.test/checkout")
    );
    app.read_with(cx, |app, _| assert_eq!(app.status(), &Status::Idle));
}

#[gpui::test]
fn polling_reloads_until_the_page_changes(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "Polled", "props": { "stats": 1 }, "url": "/polled", "version": "1" }),
    ));
    mock.reply(page(
        json!({ "component": "Polled", "props": { "stats": 2 }, "url": "/polled", "version": "1" }),
    ));
    mock.reply(page(
        json!({ "component": "Users/Show", "props": {}, "url": "/users/1", "version": "1" }),
    ));
    let (app, cx) = setup(cx, &mock);

    visit(&app, cx, "/polled", VisitOptions::get());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    cx.run_until_parked();

    assert_eq!(mock.request_count(), 2);
    assert_eq!(
        mock.request(1).header("x-inertia-partial-data"),
        Some("stats")
    );

    visit(&app, cx, "/users/1", VisitOptions::get());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(mock.request_count(), 3, "polling stops with the page");
}

fn live_users_page(users: Value) -> Value {
    json!({
        "component": "Users/Index", "props": { "errors": {}, "users": users }, "url": "/users", "version": "1",
        "liveProps": { "users": {
            "listeners": [{ "channel": { "name": "users", "type": "public" }, "events": ["UserCreated"] }],
        }},
    })
}

#[gpui::test]
fn live_props_reload_on_broadcast_events(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mock = Mock::new();
    mock.reply(page(live_users_page(json!([{ "id": 1 }]))));
    let (app, cx) = setup(cx, &mock);
    visit(&app, cx, "/users", VisitOptions::get());

    let realtime_events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = realtime_events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&app, move |_, event: &InertiaEvent, _| {
            if let InertiaEvent::Realtime(event) = event {
                seen.borrow_mut().push(event.clone());
            }
        })
        .detach()
    });

    let (connector, mut connections) = Scripted::new();
    app.update_in(cx, |app, window, cx| {
        app.connect_realtime(
            inertia_gpui::realtime::RealtimeConfig::reverb("ws://ws.test", "key").unwrap(),
            connector,
            window,
            cx,
        )
    });
    cx.run_until_parked();

    let mut server = connections.try_recv().expect("a connection");
    server.send(
        json!({ "event": "pusher:connection_established", "data": "{\"socket_id\":\"1.1\"}" }),
    );
    cx.run_until_parked();
    assert_eq!(
        server.try_receive(),
        Some(json!({ "event": "pusher:subscribe", "data": { "channel": "users" } }))
    );

    // An event reloads the live prop in the background.
    mock.reply(page(live_users_page(json!([{ "id": 1 }, { "id": 2 }]))));
    server.send(json!({ "event": "UserCreated", "channel": "users", "data": "{\"id\":2}" }));
    cx.run_until_parked();

    let reload = mock.request(1);
    assert_eq!(reload.header("x-inertia-partial-data"), Some("users"));
    assert_eq!(
        reload.header("x-inertia-partial-component"),
        Some("Users/Index")
    );
    let view = users_view(&app, cx);
    view.read_with(cx, |view, _| assert_eq!(view.users.len(), 2));
    assert!(matches!(
        realtime_events.borrow().last(),
        Some(inertia_gpui::realtime::RealtimeEvent::Broadcast(event)) if event.event == "UserCreated"
    ));

    // A page without live props leaves the channel.
    mock.reply(page(
        json!({ "component": "Users/Show", "props": {}, "url": "/users/1", "version": "1" }),
    ));
    visit(&app, cx, "/users/1", VisitOptions::get());
    assert_eq!(
        server.try_receive(),
        Some(json!({ "event": "pusher:unsubscribe", "data": { "channel": "users" } }))
    );
}

fn feed_page(page: u64, next: Option<u64>) -> Value {
    json!({
        "component": "Users/Index", "url": "/users", "version": "1",
        "props": { "errors": {}, "users": [], "posts": { "data": [{ "id": page }] } },
        "mergeProps": ["posts.data"],
        "scrollProps": { "posts": { "pageName": "page", "currentPage": page, "nextPage": next, "previousPage": null } },
    })
}

#[gpui::test]
fn infinite_scroll_merges_pages_into_the_same_view(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(feed_page(1, Some(2))));
    let (app, cx) = setup(cx, &mock);
    visit(&app, cx, "/users", VisitOptions::get());
    let view = users_view(&app, cx);

    mock.reply(page(feed_page(2, None)));
    let loaded = view.update_in(cx, |view, window, cx| {
        view.inertia.load_scroll_page(
            "posts",
            inertia_gpui::navigation::ScrollMergeIntent::Append,
            window,
            cx,
        )
    });
    assert!(loaded);
    cx.run_until_parked();

    assert!(mock.request(1).url.as_str().ends_with("/users?page=2"));
    let posts = app.read_with(cx, |app, _| {
        app.client().page().unwrap().props["posts"]["data"].clone()
    });
    assert_eq!(posts, json!([{ "id": 1 }, { "id": 2 }]));
    view.read_with(cx, |view, _| {
        assert_eq!(view.updates, 1, "same view, updated")
    });

    let more = view.update_in(cx, |view, window, cx| {
        view.inertia.load_scroll_page(
            "posts",
            inertia_gpui::navigation::ScrollMergeIntent::Append,
            window,
            cx,
        )
    });
    assert!(!more, "no page after the last one");
}

#[gpui::test]
fn optimistic_updates_reach_the_view_at_once_and_roll_back_on_failure(cx: &mut TestAppContext) {
    let mock = Mock::new();
    mock.reply(page(users_page(json!([{ "name": "Ada" }]))));
    let failure = mock.reply_later();
    let (app, cx) = setup(cx, &mock);
    visit(&app, cx, "/users", VisitOptions::get());
    let view = users_view(&app, cx);

    // Submitted from the view itself, while it's being updated.
    view.update_in(cx, |view, window, cx| {
        let options = view.form.start(Method::Post).optimistic(|props| {
            let mut users = props["users"].as_array().cloned().unwrap_or_default();
            users.push(json!({ "name": "Grace" }));
            json!({ "users": users })
        });
        view.inertia.submit("/users", options, window, cx).detach();
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.users,
            vec![json!({ "name": "Ada" }), json!({ "name": "Grace" })]
        );
    });

    let _ = failure.send(HttpResponse {
        status: 500,
        body: b"Server Error".to_vec(),
        ..HttpResponse::default()
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.users, vec![json!({ "name": "Ada" })]);
    });
    app.read_with(cx, |app, _| {
        assert!(matches!(app.status(), Status::Failed(_)));
    });
}

#[gpui::test]
fn a_restored_history_shows_at_once_then_reloads(cx: &mut TestAppContext) {
    use inertia_gpui::transport::EncryptedFile;

    let directory =
        std::env::temp_dir().join(format!("inertia-gpui-gpui-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let path = directory.join("history.bin");
    let key = EncryptedFile::generate_key();
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());

    // The previous launch.
    let mock = Mock::new();
    mock.reply(page(users_page(json!([{ "name": "Ada" }]))));
    let previous = Client::new(config.clone(), mock.clone());
    previous
        .persist_history(EncryptedFile::new(&path, key))
        .unwrap();
    futures::executor::block_on(previous.visit("/users", VisitOptions::get())).unwrap();

    // This one: the saved page is shown, then fresh props arrive.
    let mock = Mock::new();
    mock.reply(page(users_page(
        json!([{ "name": "Ada" }, { "name": "Grace" }]),
    )));
    let client = Client::new(config, mock.clone());
    let restored = client
        .persist_history(EncryptedFile::new(&path, key))
        .unwrap()
        .unwrap();
    let registry = PageRegistry::new().register::<Users>("Users/Index");
    let (app, cx) = cx.add_window_view(|_, _| InertiaApp::new(client, registry));

    app.update_in(cx, |app, window, cx| {
        app.restore(restored, window, cx).detach();
        assert_eq!(app.component(), Some("Users/Index"));
    });
    assert_eq!(
        users_view(&app, cx).read_with(cx, |view, _| view.users.len()),
        1
    );

    cx.run_until_parked();
    assert_eq!(mock.request_count(), 1);
    assert_eq!(
        users_view(&app, cx).read_with(cx, |view, _| view.users.len()),
        2
    );
    let _ = std::fs::remove_dir_all(&directory);
}
