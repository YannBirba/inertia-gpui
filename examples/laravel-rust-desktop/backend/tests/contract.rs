//! Backend contract tests (RFC-001 §14.2): the real `inertia-gpui` client,
//! over real HTTP, against a real `inertia-laravel-rust` server.

use std::net::SocketAddr;

use futures::executor::block_on;
use inertia_gpui::navigation::VersionPolicy;
use inertia_gpui::realtime::LiveSubscriptions;
use inertia_gpui::transport::ReqwestTransport;
use inertia_gpui::{
    Client, ClientConfig, FilePart, PageUpdate, VisitError, VisitOptions, VisitOutcome,
};
use serde_json::json;

/// Start the demo backend on a free port, in its own runtime.
fn server() -> SocketAddr {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            sender.send(listener.local_addr().unwrap()).unwrap();
            inertia_gpui_demo_backend::serve(listener).await.unwrap();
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
