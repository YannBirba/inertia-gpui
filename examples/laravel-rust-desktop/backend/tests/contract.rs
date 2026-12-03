//! Backend contract tests (RFC-001 §14.2): the real `inertia-gpui` client,
//! over real HTTP, against a real `inertia-laravel-rust` server.

use std::net::SocketAddr;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::executor::block_on;
use inertia_gpui::navigation::VersionPolicy;
use inertia_gpui::realtime::{LiveSubscriptions, PresenceChange};
use inertia_gpui::realtime::{Realtime, RealtimeConfig, RealtimeEvent, TungsteniteConnector};
use inertia_gpui::transport::{EncryptedFile, ReqwestTransport};
use inertia_gpui::{
    Client, ClientConfig, FilePart, PageUpdate, VisitError, VisitOptions, VisitOutcome,
};
use inertia_gpui_demo_backend::{APP_KEY, Broadcaster};
use serde_json::json;

/// Start the demo backend on a free port, in its own runtime.
fn server() -> SocketAddr {
    server_with(Broadcaster::default())
}

fn server_with(broadcaster: Broadcaster) -> SocketAddr {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            sender.send(listener.local_addr().unwrap()).unwrap();
            inertia_gpui_demo_backend::serve_with(listener, broadcaster)
                .await
                .unwrap();
        });
    });
    receiver.recv().unwrap()
}

fn client() -> Client {
    let addr = server();
    Client::connect(&format!("http://{addr}")).unwrap()
}

fn page(outcome: Result<VisitOutcome, VisitError>) -> PageUpdate {
    match outcome {
        Ok(VisitOutcome::Page(update)) => *update,
        other => panic!("expected a page, got {other:?}"),
    }
}

fn visit(client: &Client, url: &str, options: VisitOptions) -> PageUpdate {
    page(block_on(client.visit(url, options)))
}

#[test]
fn the_first_page_is_json_with_shared_props_and_the_server_version() {
    let client = client();

    let home = visit(&client, "/", VisitOptions::get());

    assert_eq!(home.page.component, "Home");
    assert_eq!(home.page.props["greeting"], "Hello from Rust");
    assert_eq!(home.page.props["app"]["name"], "Inertia GPUI demo");
    assert_eq!(home.page.props["auth"]["user"], json!(null));
    assert_eq!(
        client.version().as_deref(),
        Some(inertia_gpui_demo_backend::VERSION)
    );
}

#[test]
fn a_full_crud_works_without_a_rest_api() {
    let client = client();

    let index = visit(&client, "/users", VisitOptions::get());
    assert_eq!(index.page.props["users"].as_array().unwrap().len(), 2);

    // Create: invalid, then valid.
    visit(&client, "/users/create", VisitOptions::get());
    let invalid = visit(
        &client,
        "/users",
        VisitOptions::post(json!({ "name": "", "email": "nope" })),
    );
    assert_eq!(
        invalid.page.component, "Users/Create",
        "back to the form, through the Referer"
    );
    assert_eq!(
        invalid.errors.first("name"),
        Some("The name field is required.")
    );
    assert_eq!(
        invalid.errors.first("email"),
        Some("The email field must be a valid email address.")
    );

    let created = visit(
        &client,
        "/users",
        VisitOptions::post(json!({ "name": "Grace Hopper", "email": "grace@example.test" })),
    );
    assert_eq!(created.page.component, "Users/Show");
    assert_eq!(created.page.props["user"]["name"], "Grace Hopper");
    assert_eq!(created.flash["message"], "User created.");
    assert!(!created.has_errors());
    let id = created.page.props["user"]["id"].as_u64().unwrap();

    // Update: invalid, then valid.
    let invalid = visit(
        &client,
        &format!("/users/{id}"),
        VisitOptions::patch(json!({ "name": "", "email": "grace@example.test" })),
    );
    assert_eq!(invalid.page.component, "Users/Show");
    assert!(invalid.errors.has("name"));

    let updated = visit(
        &client,
        &format!("/users/{id}"),
        VisitOptions::patch(
            json!({ "name": "Rear Admiral Hopper", "email": "grace@example.test" }),
        ),
    );
    assert_eq!(updated.page.props["user"]["name"], "Rear Admiral Hopper");
    assert_eq!(updated.flash["message"], "User updated.");
    assert!(
        updated.errors.is_empty(),
        "errors don't outlive the next page"
    );

    // Delete.
    let deleted = visit(&client, &format!("/users/{id}"), VisitOptions::delete());
    assert_eq!(deleted.page.component, "Users/Index");
    assert_eq!(deleted.flash["message"], "User deleted.");
    assert!(
        deleted.page.props["users"]
            .as_array()
            .unwrap()
            .iter()
            .all(|user| user["id"] != id)
    );

    // Missing records render the server's error page.
    let missing = visit(&client, &format!("/users/{id}"), VisitOptions::get());
    assert_eq!(missing.status, 404);
    assert_eq!(missing.page.component, "Errors/NotFound");
}

#[test]
fn mutations_need_the_csrf_token_from_the_cookie() {
    let addr = server();
    let client = Client::connect(&format!("http://{addr}")).unwrap();

    // No page visited yet: no session, no token.
    let refused = block_on(client.visit(
        "/users",
        VisitOptions::post(json!({ "name": "X", "email": "x@y" })),
    ));
    assert!(
        matches!(refused, Err(VisitError::Http { status: 419, .. })),
        "{refused:?}"
    );

    visit(&client, "/users/create", VisitOptions::get());
    let created = visit(
        &client,
        "/users",
        VisitOptions::post(json!({ "name": "X", "email": "x@y" })),
    );
    assert_eq!(created.page.component, "Users/Show");
}

#[test]
fn partial_reloads_only_fetch_what_they_ask_for() {
    let client = client();
    visit(&client, "/dashboard", VisitOptions::get());

    let reloaded = page(block_on(client.reload(VisitOptions::get().only(["title"]))));

    assert_eq!(reloaded.page.props["title"], "Dashboard");
    assert_eq!(
        reloaded.page.props["app"]["name"], "Inertia GPUI demo",
        "unrequested props are kept"
    );
}

#[test]
fn deferred_props_load_after_the_page() {
    let client = client();

    let dashboard = visit(&client, "/dashboard", VisitOptions::get());
    assert!(dashboard.page.get("stats").is_none());
    assert_eq!(
        dashboard.deferred,
        [("default".to_owned(), vec!["stats".to_owned()])]
    );

    let (_, props) = dashboard.deferred[0].clone();
    let loaded = page(block_on(client.load_deferred(props)));

    assert_eq!(loaded.page.props["stats"], json!({ "users": 2 }));
    assert_eq!(loaded.page.props["title"], "Dashboard");
}

#[test]
fn sessions_survive_between_requests_and_logout_clears_the_history() {
    let client = client();
    visit(&client, "/login", VisitOptions::get());

    let refused = visit(
        &client,
        "/login",
        VisitOptions::post(json!({ "email": "nobody" })),
    );
    assert_eq!(refused.page.component, "Auth/Login");
    assert!(refused.errors.has("email"));

    let dashboard = visit(
        &client,
        "/login",
        VisitOptions::post(json!({ "email": "ada@example.test" })),
    );
    assert_eq!(dashboard.page.component, "Dashboard");
    assert_eq!(dashboard.page.props["auth"]["user"], "ada@example.test");

    let profile = visit(&client, "/profile", VisitOptions::get());
    assert_eq!(
        profile.page.props["auth"]["user"], "ada@example.test",
        "the session cookie is kept"
    );
    assert!(client.history().len() >= 3);

    let login = visit(&client, "/logout", VisitOptions::post(json!({})));
    assert_eq!(login.page.component, "Auth/Login");
    assert!(login.cleared_history);
    assert_eq!(client.history().len(), 1);
    assert_eq!(login.page.props["auth"]["user"], json!(null));
}

#[test]
fn a_persisted_session_survives_a_restart() {
    let addr = server();
    let directory =
        std::env::temp_dir().join(format!("inertia-gpui-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let path = directory.join("cookies.bin");
    let key = EncryptedFile::generate_key();
    let launch = || {
        let client = Client::connect(&format!("http://{addr}")).unwrap();
        client
            .cookies()
            .persist_to(EncryptedFile::new(&path, key))
            .unwrap();
        client
    };

    let first = launch();
    visit(&first, "/login", VisitOptions::get());
    visit(
        &first,
        "/login",
        VisitOptions::post(json!({ "email": "ada@example.test" })),
    );
    drop(first);

    // The app is restarted: the session comes back from the encrypted file.
    let second = launch();
    let profile = visit(&second, "/profile", VisitOptions::get());
    assert_eq!(profile.page.props["auth"]["user"], "ada@example.test");

    // Forgetting the session wipes the file's cookies too.
    second.clear_session();
    let third = launch();
    let profile = visit(&third, "/profile", VisitOptions::get());
    assert_ne!(profile.page.props["auth"]["user"], "ada@example.test");
}

#[test]
fn uploads_are_sent_as_multipart() {
    let client = client();
    visit(&client, "/documents", VisitOptions::get());

    let options = VisitOptions::post(json!({ "title": "Report" }))
        .file(
            "document",
            FilePart::new("report.txt", "text/plain", vec![b'x'; 100_000]),
        )
        .on_progress(|_| {});
    let back = visit(&client, "/documents", options);

    assert_eq!(back.page.component, "Documents");
    assert_eq!(
        back.flash["uploaded"],
        json!([
            { "field": "title", "file": null, "size": 6 },
            { "field": "document", "file": "report.txt", "size": 100_000 },
        ])
    );
}

#[test]
fn external_locations_are_reported() {
    let client = client();

    let outcome = block_on(client.visit("/away", VisitOptions::get())).unwrap();

    assert!(
        matches!(outcome, VisitOutcome::External(url) if url.as_str() == "https://inertiajs.com/")
    );
}

#[test]
fn live_props_metadata_is_understood() {
    let client = client();

    let live = visit(&client, "/live", VisitOptions::get());
    let plan = LiveSubscriptions::for_page(&live.page);
    let subscriptions: Vec<_> = plan.subscriptions().collect();

    assert_eq!(live.page.props["order"]["status"], "pending");
    assert_eq!(subscriptions[0].channel, "private-orders.1");
    assert_eq!(subscriptions[0].events, ["OrderUpdated"]);
}

#[test]
fn big_integers_are_read_exactly() {
    let client = client();

    let live = visit(&client, "/live", VisitOptions::get());

    // Sent as a `$bigint` marker, read back as the exact number.
    assert!(live.page.preserve_big_integers);
    assert_eq!(
        live.page.prop::<u64>("order.tracking").unwrap().unwrap(),
        inertia_gpui_demo_backend::TRACKING_NUMBER
    );
}

#[test]
fn a_strict_client_refuses_another_server_version() {
    let addr = server();
    let mut config = ClientConfig::parse(&format!("http://{addr}")).unwrap();
    config.version = Some("old-build".into());
    config.version_policy = VersionPolicy::Strict;
    let client = Client::new(config, ReqwestTransport::new().unwrap());

    let error = block_on(client.visit("/", VisitOptions::get())).unwrap_err();

    assert!(
        matches!(error, VisitError::VersionMismatch { ref server, .. } if server == inertia_gpui_demo_backend::VERSION)
    );
}

fn next_event(events: &mut UnboundedReceiver<RealtimeEvent>) -> RealtimeEvent {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), events.next()).await
        })
        .expect("timed out waiting for a realtime event")
        .expect("the realtime driver stopped")
}

fn sign_in(client: &Client) {
    visit(client, "/login", VisitOptions::get());
    visit(
        client,
        "/login",
        VisitOptions::post(json!({ "email": "ada@example.test" })),
    );
}

fn listen(addr: SocketAddr, client: &Client) -> (Realtime, UnboundedReceiver<RealtimeEvent>) {
    let config = RealtimeConfig::reverb(&format!("ws://{addr}"), APP_KEY).unwrap();
    let (realtime, events, driver) =
        Realtime::new(config, client.clone(), TungsteniteConnector::new().unwrap());
    std::thread::spawn(move || block_on(driver));
    (realtime, events)
}

#[test]
fn live_props_are_pushed_over_a_real_websocket() {
    let addr = server_with(Broadcaster::default());
    let base = format!("http://{addr}");
    let client = Client::connect(&base).unwrap();
    sign_in(&client);

    let live = visit(&client, "/live", VisitOptions::get());
    assert_eq!(live.page.props["order"]["status"], "pending");
    let mut plan = LiveSubscriptions::for_page(&live.page);

    let (realtime, mut events) = listen(addr, &client);
    realtime.follow_plan(&plan);
    assert!(matches!(
        next_event(&mut events),
        RealtimeEvent::Connected { .. }
    ));
    assert_eq!(
        next_event(&mut events),
        RealtimeEvent::Subscribed {
            channel: "private-orders.1".into()
        },
        "authorized by /broadcasting/auth with the session"
    );

    // Someone else ships the order.
    let other = Client::connect(&base).unwrap();
    sign_in(&other);
    visit(&other, "/live", VisitOptions::get());
    visit(&other, "/orders/1/ship", VisitOptions::post(json!({})));

    let RealtimeEvent::Broadcast(event) = next_event(&mut events) else {
        panic!("expected a broadcast");
    };
    assert_eq!(event.event, "App\\Events\\OrderUpdated");
    assert_eq!(event.data["status"], "shipped");

    let options = plan
        .on_event(&event.channel, &event.event, std::time::Instant::now())
        .expect("the live prop listens for it");
    let reloaded = page(block_on(client.reload(options)));
    assert_eq!(reloaded.page.component, "Live");
    assert_eq!(reloaded.page.props["order"]["status"], "shipped");
}

fn sign_in_as(client: &Client, email: &str) {
    visit(client, "/login", VisitOptions::get());
    visit(
        client,
        "/login",
        VisitOptions::post(json!({ "email": email })),
    );
}

/// The next event that isn't a connection or subscription notice.
fn next_change(events: &mut UnboundedReceiver<RealtimeEvent>) -> RealtimeEvent {
    loop {
        match next_event(events) {
            RealtimeEvent::Connected { .. } | RealtimeEvent::Subscribed { .. } => continue,
            other => return other,
        }
    }
}

#[test]
fn presence_channels_list_who_joins_and_leaves() {
    let addr = server_with(Broadcaster::default());
    let base = format!("http://{addr}");
    let ada = Client::connect(&base).unwrap();
    sign_in_as(&ada, "ada@example.test");
    let alan = Client::connect(&base).unwrap();
    sign_in_as(&alan, "alan@example.test");

    let (ada_realtime, mut ada_events) = listen(addr, &ada);
    ada_realtime.join("presence-orders.1");
    let RealtimeEvent::Presence {
        channel,
        change: PresenceChange::Here(members),
    } = next_change(&mut ada_events)
    else {
        panic!("expected the members");
    };
    assert_eq!(channel, "presence-orders.1");
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].id, "ada@example.test");
    assert_eq!(members[0].info["email"], "ada@example.test");

    let (alan_realtime, mut alan_events) = listen(addr, &alan);
    alan_realtime.join("presence-orders.1");
    let RealtimeEvent::Presence {
        change: PresenceChange::Here(members),
        ..
    } = next_change(&mut alan_events)
    else {
        panic!("expected the members");
    };
    let mut ids: Vec<_> = members.iter().map(|member| member.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["ada@example.test", "alan@example.test"]);
    assert!(matches!(
        next_change(&mut ada_events),
        RealtimeEvent::Presence { change: PresenceChange::Joining(member), .. } if member.id == "alan@example.test"
    ));

    alan_realtime.leave("presence-orders.1");
    assert!(matches!(
        next_change(&mut ada_events),
        RealtimeEvent::Presence { change: PresenceChange::Leaving(member), .. }
            if member.id == "alan@example.test" && member.info["email"] == "alan@example.test"
    ));
}

#[test]
fn whispers_reach_the_other_members() {
    let addr = server_with(Broadcaster::default());
    let base = format!("http://{addr}");
    let ada = Client::connect(&base).unwrap();
    sign_in_as(&ada, "ada@example.test");
    let alan = Client::connect(&base).unwrap();
    sign_in_as(&alan, "alan@example.test");

    let (ada_realtime, mut ada_events) = listen(addr, &ada);
    ada_realtime.join("presence-orders.1");
    let (alan_realtime, mut alan_events) = listen(addr, &alan);
    alan_realtime.join("presence-orders.1");
    assert!(matches!(
        next_change(&mut alan_events),
        RealtimeEvent::Presence {
            change: PresenceChange::Here(_),
            ..
        }
    ));
    assert!(matches!(
        next_change(&mut ada_events),
        RealtimeEvent::Presence {
            change: PresenceChange::Here(_),
            ..
        }
    ));

    alan_realtime
        .whisper("presence-orders.1", "typing", json!({ "field": "note" }))
        .unwrap();
    let event = loop {
        match next_change(&mut ada_events) {
            RealtimeEvent::Broadcast(event) => break event,
            RealtimeEvent::Presence { .. } => continue,
            other => panic!("expected the whisper, got {other:?}"),
        }
    };
    assert_eq!(event.event, "client-typing");
    assert!(event.is_client_event());
    assert_eq!(event.data["field"], "note");
    assert_eq!(event.user_id.as_deref(), Some("alan@example.test"));

    // Public and encrypted channels refuse them before anything is sent.
    assert!(alan_realtime.whisper("news", "typing", json!({})).is_err());
    assert!(
        alan_realtime
            .whisper("private-encrypted-orders.1", "typing", json!({}))
            .is_err()
    );
}

#[test]
fn encrypted_channels_are_decrypted_with_the_shared_secret() {
    let broadcaster = Broadcaster::default();
    let addr = server_with(broadcaster.clone());
    let client = Client::connect(&format!("http://{addr}")).unwrap();
    sign_in(&client);

    let (realtime, mut events) = listen(addr, &client);
    realtime.join("private-encrypted-orders.1");
    assert!(matches!(
        next_event(&mut events),
        RealtimeEvent::Connected { .. }
    ));
    assert!(matches!(
        next_event(&mut events),
        RealtimeEvent::Subscribed { .. }
    ));

    broadcaster.broadcast(
        "private-encrypted-orders.1",
        "App\\Events\\OrderUpdated",
        json!({ "id": 1, "status": "shipped" }),
    );
    let RealtimeEvent::Broadcast(event) = next_event(&mut events) else {
        panic!("expected a broadcast");
    };
    // The server only relayed ciphertext; the client decrypted it.
    assert_eq!(event.data, json!({ "id": 1, "status": "shipped" }));
}

#[test]
fn guests_cannot_listen_to_private_channels() {
    let addr = server_with(Broadcaster::default());
    let client = Client::connect(&format!("http://{addr}")).unwrap();
    let live = visit(&client, "/live", VisitOptions::get());

    let (realtime, mut events) = listen(addr, &client);
    realtime.follow(&live.page);
    assert!(matches!(
        next_event(&mut events),
        RealtimeEvent::Connected { .. }
    ));
    assert_eq!(
        next_event(&mut events),
        RealtimeEvent::SubscriptionFailed {
            channel: "private-orders.1".into(),
            error: "authorization refused (HTTP 403)".into()
        }
    );
}

#[test]
fn a_wrong_application_key_stops_the_connection() {
    let addr = server();
    let client = Client::connect(&format!("http://{addr}")).unwrap();
    let config = RealtimeConfig::reverb(&format!("ws://{addr}"), "wrong").unwrap();
    let (_realtime, mut events, driver) =
        Realtime::new(config, client, TungsteniteConnector::new().unwrap());
    std::thread::spawn(move || block_on(driver));

    assert!(matches!(
        next_event(&mut events),
        RealtimeEvent::Closed { .. }
    ));
}

#[test]
fn infinite_scroll_appends_pages_and_keeps_the_url() {
    use inertia_gpui::navigation::ScrollMergeIntent;

    let client = client();
    let feed = visit(&client, "/feed", VisitOptions::get());
    assert_eq!(
        feed.page.props["posts"]["data"].as_array().unwrap().len(),
        10
    );

    for loaded in 2..=inertia_gpui_demo_backend::FEED_PAGES {
        let load = client
            .load_scroll_page("posts", ScrollMergeIntent::Append)
            .expect("a next page");
        let update = page(block_on(load));
        let posts = update.page.props["posts"]["data"].as_array().unwrap();
        assert_eq!(posts.len() as u64, loaded * 10);
        assert_eq!(
            posts.last().unwrap()["title"],
            format!("Post #{}", loaded * 10)
        );
        assert_eq!(update.page.url, "/feed", "the URL is kept");
    }
    assert!(
        client
            .load_scroll_page("posts", ScrollMergeIntent::Append)
            .is_none(),
        "no page after the last one"
    );
}

#[test]
fn once_props_are_sent_once_then_restored_by_the_client() {
    let client = client();
    let first = visit(&client, "/dashboard", VisitOptions::get());
    assert_eq!(first.page.props["plans"], json!(["Hobby", "Pro", "Team"]));

    visit(&client, "/", VisitOptions::get());
    let again = visit(&client, "/dashboard", VisitOptions::get());
    assert_eq!(
        again.page.props["plans"],
        json!(["Hobby", "Pro", "Team"]),
        "restored from the client's memory"
    );
}
