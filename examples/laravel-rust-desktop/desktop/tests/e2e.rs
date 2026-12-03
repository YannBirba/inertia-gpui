//! End to end: the demo pages, under GPUI's test harness, talking over
//! real HTTP to the real demo backend.
//!
//! Run with `cargo test -p inertia-gpui-demo-desktop --ignore-rust-version`.

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use inertia_gpui::Client;
use inertia_gpui::VisitOptions;
use inertia_gpui::gpui::{InertiaApp, Status};
use inertia_gpui_demo_desktop::Shell;
use inertia_gpui_demo_desktop::pages::{Dashboard, Live, UsersCreate, UsersShow};

fn backend() -> String {
    inertia_gpui_demo_desktop::start_embedded_backend()
}

/// Let GPUI run until `done`, giving the network time to answer.
fn wait_until(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out");
}

fn component(app: &Entity<InertiaApp>, cx: &mut VisualTestContext) -> Option<String> {
    app.read_with(cx, |app, _| app.component().map(str::to_owned))
}

fn is(app: &Entity<InertiaApp>, name: &'static str) -> impl FnMut(&mut VisualTestContext) -> bool {
    let app = app.clone();
    move |cx| {
        app.read_with(cx, |app, _| {
            app.status() == &Status::Idle && app.component() == Some(name)
        })
    }
}

#[gpui::test]
fn the_demo_app_runs_against_the_real_backend(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let client = Client::connect(&backend()).unwrap();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(client, window, cx));
    let app = shell.read_with(cx, |shell, _| shell.app.clone());

    // The first page.
    wait_until(cx, is(&app, "Home"));
    assert_eq!(cx.window_title().as_deref(), Some("Inertia GPUI — Home"));

    // Deferred props arrive after the first render.
    app.update_in(cx, |app, window, cx| {
        app.visit("/dashboard", VisitOptions::get(), window, cx)
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let app = app.read(cx);
            app.component() == Some("Dashboard")
                && app
                    .mounted()
                    .unwrap()
                    .view
                    .clone()
                    .downcast::<Dashboard>()
                    .unwrap()
                    .read(cx)
                    .page
                    .get("stats")
                    .is_some()
        })
    });

    // A form with validation errors, then a valid submission.
    app.update_in(cx, |app, window, cx| {
        app.visit("/users/create", VisitOptions::get(), window, cx)
    });
    wait_until(cx, is(&app, "Users/Create"));
    let form = app.read_with(cx, |app, _| {
        app.mounted()
            .unwrap()
            .view
            .clone()
            .downcast::<UsersCreate>()
            .unwrap()
    });

    form.update_in(cx, |page, window, cx| page.save(window, cx));
    wait_until(cx, |cx| {
        form.read_with(cx, |page, _| !page.form.processing())
    });
    form.read_with(cx, |page, _| {
        assert_eq!(page.form.error("name"), Some("The name field is required."));
        assert!(page.form.error("email").is_some());
    });
    assert_eq!(
        component(&app, cx).as_deref(),
        Some("Users/Create"),
        "the form view is kept on errors"
    );

    form.update_in(cx, |page, window, cx| {
        page.name
            .update(cx, |field, cx| field.set_value("Grace Hopper", cx));
        page.email
            .update(cx, |field, cx| field.set_value("grace@example.test", cx));
        page.save(window, cx);
    });
    wait_until(cx, is(&app, "Users/Show"));
    let show = app.read_with(cx, |app, _| {
        app.mounted()
            .unwrap()
            .view
            .clone()
            .downcast::<UsersShow>()
            .unwrap()
    });
    show.read_with(cx, |page, _| {
        assert_eq!(page.user.as_ref().unwrap().name, "Grace Hopper")
    });
    shell.read_with(cx, |shell, _| {
        assert_eq!(
            shell
                .notice
                .as_ref()
                .map(|(message, _)| message.to_string())
                .as_deref(),
            Some("User created.")
        )
    });

    // Back restores the form page from the history.
    app.update_in(cx, |app, window, cx| app.back(window, cx));
    wait_until(cx, is(&app, "Users/Create"));
}

#[gpui::test]
fn live_props_update_the_open_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let base = backend();
    let client = Client::connect(&base).unwrap();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(client, window, cx));
    let app = shell.read_with(cx, |shell, _| shell.app.clone());
    wait_until(cx, is(&app, "Home"));

    // Private channel: sign in first.
    app.update_in(cx, |app, window, cx| {
        app.visit(
            "/login",
            VisitOptions::post(serde_json::json!({ "email": "ada@example.test" })),
            window,
            cx,
        )
    });
    wait_until(cx, is(&app, "Dashboard"));
    app.update_in(cx, |app, window, cx| {
        app.visit("/live", VisitOptions::get(), window, cx)
    });
    wait_until(cx, is(&app, "Live"));
    wait_until(cx, |cx| {
        shell.read_with(cx, |shell, _| shell.live == "live: private-orders.1")
    });

    // Another user ships the order, over plain HTTP.
    let other = Client::connect(&base).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        other.visit("/login", VisitOptions::get()).await.unwrap();
        other
            .visit(
                "/login",
                VisitOptions::post(serde_json::json!({ "email": "alan@example.test" })),
            )
            .await
            .unwrap();
        other
            .visit("/orders/1/ship", VisitOptions::post(serde_json::json!({})))
            .await
            .unwrap();
    });

    // The open window updates by itself.
    let live = app.read_with(cx, |app, _| {
        app.mounted()
            .unwrap()
            .view
            .clone()
            .downcast::<Live>()
            .unwrap()
    });
    wait_until(cx, |cx| {
        live.read_with(cx, |page, _| page.status() == Some("shipped"))
    });

    // Shipping from the window shows the new status at once (optimistically),
    // then the server confirms it through the redirect and the broadcast.
    live.update_in(cx, |page, window, cx| page.ship(window, cx));
    live.read_with(cx, |page, _| assert_eq!(page.status(), Some("delivered")));
    wait_until(cx, |cx| {
        app.read_with(cx, |app, _| {
            let confirmed = app.client().confirmed_page().unwrap();
            confirmed.get("order.status") == Some(&serde_json::json!("delivered"))
                && !app.client().has_optimistic_updates()
        })
    });
    live.read_with(cx, |page, _| assert_eq!(page.status(), Some("delivered")));
}

#[gpui::test]
fn the_feed_loads_more_posts_into_the_same_view(cx: &mut TestAppContext) {
    use inertia_gpui_demo_desktop::pages::Feed;

    cx.executor().allow_parking();
    let client = Client::connect(&backend()).unwrap();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(client, window, cx));
    let app = shell.read_with(cx, |shell, _| shell.app.clone());
    wait_until(cx, is(&app, "Home"));

    app.update_in(cx, |app, window, cx| {
        app.visit("/feed", VisitOptions::get(), window, cx)
    });
    wait_until(cx, is(&app, "Feed"));
    let feed = app.read_with(cx, |app, _| {
        app.mounted()
            .unwrap()
            .view
            .clone()
            .downcast::<Feed>()
            .unwrap()
    });
    feed.read_with(cx, |feed, _| {
        assert_eq!(feed.posts.len(), 10);
        assert!(feed.has_more);
    });

    while feed.read_with(cx, |feed, _| feed.has_more) {
        let before = feed.read_with(cx, |feed, _| feed.posts.len());
        feed.update_in(cx, |feed, window, cx| feed.load_more(window, cx));
        wait_until(cx, |cx| {
            feed.read_with(cx, |feed, _| feed.posts.len() > before)
        });
    }
    feed.read_with(cx, |feed, _| {
        assert_eq!(feed.posts.len(), 50);
        assert_eq!(feed.posts.last().unwrap().title, "Post #50");
    });
}
