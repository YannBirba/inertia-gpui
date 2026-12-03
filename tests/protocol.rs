//! Protocol tests: the client against scripted HTTP responses, without a
//! server and without GPUI.

mod support;

use futures::FutureExt;
use futures::executor::block_on;
use inertia_gpui::navigation::VersionPolicy;
use inertia_gpui::transport::Method;
use inertia_gpui::{Client, ClientConfig, FilePart, VisitError, VisitOptions, VisitOutcome};
use serde_json::json;
use support::*;

fn client(mock: &Mock) -> Client {
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());
    Client::new(config, mock.clone())
}

fn users_page() -> serde_json::Value {
    json!({
        "component": "Users/Index",
        "props": { "errors": {}, "auth": { "user": "ada" }, "users": [{ "id": 1 }], "statistics": { "count": 1 } },
        "url": "/users",
        "version": "1",
        "sharedProps": ["auth"],
    })
}

fn update(outcome: VisitOutcome) -> inertia_gpui::PageUpdate {
    match outcome {
        VisitOutcome::Page(update) => *update,
        other => panic!("expected a page, got {other:?}"),
    }
}

#[test]
fn the_first_visit_asks_for_json_with_inertia_headers() {
    let mock = Mock::new();
    mock.reply(page(users_page()));
    let client = client(&mock);

    let update = update(block_on(client.visit("/users", VisitOptions::get())).unwrap());

    let request = mock.request(0);
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.url.as_str(), "http://app.test/users");
    assert_eq!(request.header("x-inertia"), Some("true"));
    assert_eq!(request.header("x-inertia-version"), Some("1"));
    assert_eq!(request.header("x-requested-with"), Some("XMLHttpRequest"));
    assert!(request.header("x-inertia-partial-component").is_none());

    assert_eq!(update.page.component, "Users/Index");
    assert!(update.component_changed);
    assert_eq!(update.page.metadata.shared_props, ["auth"]);
    assert_eq!(client.page().unwrap().url, "/users");
}

#[test]
fn an_unknown_version_is_learned_from_the_server() {
    let mock = Mock::new();
    mock.reply(with_header(
        conflict("x-inertia-location", "http://app.test/users"),
        "x-inertia-version",
        "abc",
    ));
    mock.reply(page(
        json!({ "component": "Users/Index", "props": {}, "url": "/users", "version": "abc" }),
    ));
    let client = Client::new(
        ClientConfig::parse("http://app.test").unwrap(),
        mock.clone(),
    );

    block_on(client.visit("/users", VisitOptions::get())).unwrap();

    assert!(mock.request(0).header("x-inertia-version").is_none());
    assert_eq!(mock.request(1).header("x-inertia-version"), Some("abc"));
    assert_eq!(client.version().as_deref(), Some("abc"));
}

#[test]
fn a_strict_client_refuses_another_version() {
    let mock = Mock::new();
    mock.reply(with_header(
        conflict("x-inertia-location", "/users"),
        "x-inertia-version",
        "2",
    ));
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());
    config.version_policy = VersionPolicy::Strict;
    let client = Client::new(config, mock.clone());

    let error = block_on(client.visit("/users", VisitOptions::get())).unwrap_err();

    assert!(matches!(error, VisitError::VersionMismatch { ref server, .. } if server == "2"));
}

#[test]
fn failed_validation_redirects_back_with_errors_and_keeps_cookies() {
    let mock = Mock::new();
    mock.reply(with_header(
        page(users_page()),
        "set-cookie",
        "XSRF-TOKEN=tok%3D1; Path=/",
    ));
    mock.reply(with_header(
        redirect(302, "/users/create"),
        "set-cookie",
        "session=s2; Path=/; HttpOnly",
    ));
    mock.reply(page(json!({
        "component": "Users/Create",
        "props": { "errors": { "email": "The email field is required." } },
        "url": "/users/create",
        "version": "1",
    })));
    let client = client(&mock);

    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    let update = update(
        block_on(client.visit("/users", VisitOptions::post(json!({ "email": "" })))).unwrap(),
    );

    let post = mock.request(1);
    assert_eq!(post.method, Method::Post);
    assert_eq!(post.header("x-xsrf-token"), Some("tok=1"));
    assert_eq!(post.header("cookie"), Some("XSRF-TOKEN=tok%3D1"));
    assert_eq!(
        post.header("referer"),
        Some("http://app.test/users"),
        "servers redirect back to the referer"
    );
    assert_eq!(
        String::from_utf8(post.body.unwrap().bytes).unwrap(),
        r#"{"email":""}"#
    );

    let follow = mock.request(2);
    assert_eq!(
        follow.method,
        Method::Get,
        "a 302 after POST is followed with GET"
    );
    assert!(follow.body.is_none());
    assert_eq!(follow.header("x-inertia"), Some("true"));
    assert!(follow.header("cookie").unwrap().contains("session=s2"));
    assert!(
        follow.header("x-xsrf-token").is_none(),
        "GET requests carry no CSRF token"
    );

    assert!(update.has_errors());
    assert_eq!(
        update.errors.first("email"),
        Some("The email field is required.")
    );
}

#[test]
fn see_other_after_put_becomes_get() {
    let mock = Mock::new();
    mock.reply(redirect(303, "/users/1"));
    mock.reply(page(
        json!({ "component": "Users/Show", "props": {}, "url": "/users/1", "version": "1" }),
    ));
    let client = client(&mock);

    block_on(client.visit("/users/1", VisitOptions::put(json!({ "name": "Ada" })))).unwrap();

    assert_eq!(mock.request(0).method, Method::Put);
    assert_eq!(mock.request(1).method, Method::Get);
}

#[test]
fn redirect_loops_and_foreign_redirects_are_refused() {
    let mock = Mock::new();
    mock.reply(redirect(302, "/b"));
    mock.reply(redirect(302, "/a"));
    let client = client(&mock);
    assert!(matches!(
        block_on(client.visit("/a", VisitOptions::get())),
        Err(VisitError::Redirect(_))
    ));

    let mock = Mock::new();
    mock.reply(redirect(302, "https://evil.test/"));
    let client = self::client(&mock);
    assert!(matches!(
        block_on(client.visit("/a", VisitOptions::get())),
        Err(VisitError::Redirect(_))
    ));
}

#[test]
fn visits_to_other_origins_are_refused() {
    let mock = Mock::new();
    let client = client(&mock);

    assert!(matches!(
        block_on(client.visit("https://elsewhere.test/", VisitOptions::get())),
        Err(VisitError::ForeignOrigin(_))
    ));
    assert_eq!(mock.request_count(), 0);

    assert!(matches!(
        block_on(client.prefetch("https://elsewhere.test/")),
        Err(VisitError::ForeignOrigin(_))
    ));
    assert_eq!(mock.request_count(), 0);
}

#[test]
fn page_urls_never_become_protocol_relative() {
    let mock = Mock::new();
    // A path echoed by the server, starting with `//`.
    mock.reply(page(json!({
        "component": "Users/Index", "props": {}, "url": "http://app.test//evil.test/x?a=1", "version": "1",
    })));
    mock.reply(page(users_page()));
    let client = client(&mock);
    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    assert_eq!(client.page().unwrap().url, "/evil.test/x?a=1");

    // A reload stays on the backend.
    block_on(client.reload(VisitOptions::get())).unwrap();
    assert_eq!(
        mock.request(1).url.as_str(),
        "http://app.test/evil.test/x?a=1"
    );
}

#[test]
fn partial_reloads_send_their_headers_and_merge() {
    let mock = Mock::new();
    mock.reply(page(users_page()));
    mock.reply(page(json!({
        "component": "Users/Index",
        "props": { "statistics": { "count": 2 } },
        "url": "/users",
        "version": "1",
    })));
    let client = client(&mock);

    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    let update = update(block_on(client.reload(VisitOptions::get().only(["statistics"]))).unwrap());

    let request = mock.request(1);
    assert_eq!(
        request.header("x-inertia-partial-component"),
        Some("Users/Index")
    );
    assert_eq!(request.header("x-inertia-partial-data"), Some("statistics"));
    assert!(!update.component_changed);
    assert_eq!(update.page.props["statistics"], json!({ "count": 2 }));
    assert_eq!(
        update.page.props["users"],
        json!([{ "id": 1 }]),
        "props not requested are kept"
    );
    assert_eq!(update.page.props["auth"], json!({ "user": "ada" }));
    assert_eq!(
        client.history().len(),
        1,
        "a reload replaces the history entry"
    );
}

#[test]
fn reset_props_are_requested_and_announced() {
    let mock = Mock::new();
    mock.reply(page(users_page()));
    mock.reply(page(json!({ "component": "Users/Index", "props": { "users": [] }, "url": "/users", "version": "1" })));
    let client = client(&mock);

    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    block_on(client.reload(VisitOptions::get().only(["statistics"]).reset(["users"]))).unwrap();

    let request = mock.request(1);
    assert_eq!(
        request.header("x-inertia-partial-data"),
        Some("statistics,users")
    );
    assert_eq!(request.header("x-inertia-reset"), Some("users"));
}

#[test]
fn deferred_groups_are_reported_and_loaded() {
    let mock = Mock::new();
    mock.reply(page(json!({
        "component": "Dashboard",
        "props": { "errors": {} },
        "url": "/dashboard",
        "version": "1",
        "deferredProps": { "default": ["stats"], "slow": ["chart"] },
        "flash": { "message": "Welcome" },
    })));
    mock.reply(page(json!({
        "component": "Dashboard",
        "props": { "chart": [1, 2] },
        "url": "/dashboard",
        "version": "1",
    })));
    let client = client(&mock);

    let first = update(block_on(client.visit("/dashboard", VisitOptions::get())).unwrap());
    assert_eq!(first.deferred.len(), 2);
    assert_eq!(first.flash["message"], "Welcome");

    let (_, props) = first.deferred[1].clone();
    let loaded = update(block_on(client.load_deferred(props)).unwrap());

    assert_eq!(
        mock.request(1).header("x-inertia-partial-data"),
        Some("chart")
    );
    assert_eq!(loaded.page.props["chart"], json!([1, 2]));
    assert!(
        loaded.deferred.is_empty(),
        "deferred loads don't trigger more loads"
    );
    assert!(loaded.flash.is_empty(), "deferred loads don't replay flash");
    assert!(inertia_gpui::props::deferred::pending_groups(&loaded.page).len() == 1);
}

#[test]
fn once_props_are_announced_and_restored() {
    let mock = Mock::new();
    mock.reply(page(json!({
        "component": "Billing", "props": { "plans": ["basic"] }, "url": "/billing", "version": "1",
        "onceProps": { "plans": { "prop": "plans", "expiresAt": null } },
    })));
    mock.reply(page(json!({
        "component": "Checkout", "props": {}, "url": "/checkout", "version": "1",
        "onceProps": { "plans": { "prop": "plans", "expiresAt": null } },
    })));
    let client = client(&mock);

    block_on(client.visit("/billing", VisitOptions::get())).unwrap();
    let update = update(block_on(client.visit("/checkout", VisitOptions::get())).unwrap());

    assert_eq!(
        mock.request(1).header("x-inertia-except-once-props"),
        Some("plans")
    );
    assert_eq!(update.page.props["plans"], json!(["basic"]));
}

#[test]
fn location_conflicts_to_other_origins_leave_the_app() {
    let mock = Mock::new();
    mock.reply(conflict(
        "x-inertia-location",
        "https://billing.stripe.test/session",
    ));
    let client = client(&mock);

    let outcome = block_on(client.visit("/subscribe", VisitOptions::post(json!({})))).unwrap();

    assert!(
        matches!(outcome, VisitOutcome::External(url) if url.host_str() == Some("billing.stripe.test"))
    );
}

#[test]
fn location_conflicts_on_the_same_origin_become_full_visits() {
    let mock = Mock::new();
    mock.reply(page(users_page()));
    mock.reply(conflict("x-inertia-location", "/login"));
    mock.reply(page(
        json!({ "component": "Auth/Login", "props": {}, "url": "/login", "version": "1" }),
    ));
    let client = client(&mock);

    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    let update = update(block_on(client.reload(VisitOptions::get().only(["statistics"]))).unwrap());

    let request = mock.request(2);
    assert_eq!(request.url.path(), "/login");
    assert!(
        request.header("x-inertia-partial-data").is_none(),
        "a full visit isn't partial"
    );
    assert_eq!(update.page.component, "Auth/Login");
}

#[test]
fn fragment_redirects_keep_the_fragment() {
    let mock = Mock::new();
    mock.reply(conflict("x-inertia-redirect", "/users#created"));
    mock.reply(page(
        json!({ "component": "Users/Index", "props": {}, "url": "/users", "version": "1" }),
    ));
    let client = client(&mock);

    let update = update(
        block_on(client.visit("/users", VisitOptions::post(json!({ "name": "Ada" })))).unwrap(),
    );

    assert_eq!(mock.request(1).method, Method::Get);
    assert_eq!(update.page.url, "/users#created");
}

#[test]
fn non_inertia_responses_are_errors() {
    let mock = Mock::new();
    mock.reply(inertia_gpui::transport::HttpResponse {
        status: 500,
        headers: vec![],
        body: b"Server Error".to_vec(),
    });
    mock.reply(inertia_gpui::transport::HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "text/html".into())],
        body: b"<html>".to_vec(),
    });
    let client = client(&mock);

    assert!(matches!(
        block_on(client.visit("/", VisitOptions::get())),
        Err(VisitError::Http { status: 500, .. })
    ));
    assert!(matches!(
        block_on(client.visit("/", VisitOptions::get())),
        Err(VisitError::NotInertia { status: 200 })
    ));
}

#[test]
fn inertia_error_pages_are_installed_with_their_status() {
    let mock = Mock::new();
    mock.reply(page_with_status(
        404,
        json!({ "component": "Errors/NotFound", "props": {}, "url": "/nope", "version": "1" }),
    ));
    let client = client(&mock);

    let update = update(block_on(client.visit("/nope", VisitOptions::get())).unwrap());

    assert_eq!(update.status, 404);
    assert_eq!(update.page.component, "Errors/NotFound");
}

#[test]
fn a_new_navigation_cancels_the_previous_one() {
    let mock = Mock::new();
    let slow = mock.reply_later();
    mock.reply(page(
        json!({ "component": "B", "props": {}, "url": "/b", "version": "1" }),
    ));
    let client = client(&mock);

    // Futures are lazy: poll the first visit once so its request is sent.
    let mut first = Box::pin(client.visit("/a", VisitOptions::get()));
    assert!((&mut first).now_or_never().is_none());
    let second = client.visit("/b", VisitOptions::get());

    let (first, second) = block_on(async {
        // The second visit completes first; then the slow response arrives.
        let second = second.await;
        let _ = slow.send(page(
            json!({ "component": "A", "props": {}, "url": "/a", "version": "1" }),
        ));
        (first.await, second)
    });

    assert!(matches!(first, Err(VisitError::Cancelled)));
    assert_eq!(update(second.unwrap()).page.component, "B");
    assert_eq!(client.page().unwrap().component, "B");
}

#[test]
fn stale_background_responses_are_discarded() {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "A", "props": { "x": 1 }, "url": "/a", "version": "1" }),
    ));
    let slow = mock.reply_later();
    mock.reply(page(
        json!({ "component": "B", "props": {}, "url": "/b", "version": "1" }),
    ));
    let client = client(&mock);

    block_on(client.visit("/a", VisitOptions::get())).unwrap();
    let mut reload = Box::pin(client.reload(VisitOptions::get().only(["x"])));
    assert!((&mut reload).now_or_never().is_none());
    block_on(client.visit("/b", VisitOptions::get())).unwrap();
    let _ = slow.send(page(
        json!({ "component": "A", "props": { "x": 2 }, "url": "/a", "version": "1" }),
    ));

    assert!(matches!(block_on(reload).unwrap(), VisitOutcome::Discarded));
    assert_eq!(client.page().unwrap().component, "B");
}

#[test]
fn history_goes_back_without_a_request_and_clear_history_empties_it() {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "A", "props": {}, "url": "/a", "version": "1" }),
    ));
    mock.reply(page(json!({ "component": "B", "props": {}, "url": "/b", "version": "1", "flash": { "ok": true } })));
    mock.reply(page(json!({ "component": "Login", "props": {}, "url": "/login", "version": "1", "clearHistory": true })));
    let client = client(&mock);

    block_on(client.visit("/a", VisitOptions::get())).unwrap();
    block_on(client.visit("/b", VisitOptions::get())).unwrap();
    client.remember("scroll", json!(120));

    let back = client.back().unwrap();
    assert_eq!(back.page.component, "A");
    assert!(back.component_changed);
    let forward = client.forward().unwrap();
    assert!(
        forward.page.flash.is_empty(),
        "flash isn't kept in the history"
    );
    assert_eq!(client.remembered("scroll"), Some(json!(120)));
    assert_eq!(mock.request_count(), 2);

    let logout = update(block_on(client.visit("/logout", VisitOptions::post(json!({})))).unwrap());
    assert!(logout.cleared_history);
    assert_eq!(client.history().len(), 1);
    assert!(!client.can_go_back());
}

#[test]
fn uploads_use_multipart() {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "A", "props": {}, "url": "/a", "version": "1" }),
    ));
    let client = client(&mock);

    let options = VisitOptions::post(json!({ "title": "Doc" })).file(
        "document",
        FilePart::new("a.txt", "text/plain", b"hello".to_vec()),
    );
    block_on(client.visit("/documents", options)).unwrap();

    let body = mock.request(0).body.unwrap();
    assert!(
        body.content_type
            .starts_with("multipart/form-data; boundary=")
    );
    let text = String::from_utf8_lossy(&body.bytes);
    assert!(text.contains("filename=\"a.txt\""));
    assert!(text.contains("hello"));
}

#[test]
fn error_bags_scope_errors() {
    let mock = Mock::new();
    mock.reply(page(json!({
        "component": "Settings", "props": { "errors": { "password": { "current": "Wrong password." } } },
        "url": "/settings", "version": "1",
    })));
    let client = client(&mock);

    let update = update(
        block_on(client.visit(
            "/settings/password",
            VisitOptions::put(json!({})).error_bag("password"),
        ))
        .unwrap(),
    );

    assert_eq!(
        mock.request(0).header("x-inertia-error-bag"),
        Some("password")
    );
    assert_eq!(update.errors.first("current"), Some("Wrong password."));
}

#[test]
fn prefetched_pages_answer_visits_without_a_request() {
    let mock = Mock::new();
    mock.reply(page(
        json!({ "component": "A", "props": {}, "url": "/a", "version": "1" }),
    ));
    let client = client(&mock);

    block_on(client.prefetch("/a")).unwrap();
    assert_eq!(mock.request(0).header("purpose"), Some("prefetch"));
    assert!(
        client.page().is_none(),
        "prefetching doesn't install the page"
    );

    let update = update(block_on(client.visit("/a", VisitOptions::get())).unwrap());
    assert_eq!(update.page.component, "A");
    assert_eq!(mock.request_count(), 1);
}

#[test]
fn mutations_flush_prefetched_pages() {
    let mock = Mock::new();
    let a = json!({ "component": "A", "props": {}, "url": "/a", "version": "1" });
    mock.reply(page(a.clone()));
    mock.reply(page(
        json!({ "component": "B", "props": {}, "url": "/b", "version": "1" }),
    ));
    mock.reply(page(a));
    let client = client(&mock);

    block_on(client.prefetch("/a")).unwrap();
    block_on(client.visit("/b", VisitOptions::post(json!({})))).unwrap();
    block_on(client.visit("/a", VisitOptions::get())).unwrap();

    assert_eq!(
        mock.request_count(),
        3,
        "the prefetched /a was stale after the POST"
    );
    assert_eq!(mock.request(2).url.path(), "/a");
}

#[test]
fn get_data_is_sent_as_query_string() {
    let mock = Mock::new();
    mock.reply(page(json!({ "component": "Users/Index", "props": {}, "url": "/users?search=ada", "version": "1" })));
    let client = client(&mock);

    block_on(client.visit(
        "/users",
        VisitOptions::get().data(json!({ "search": "ada" })),
    ))
    .unwrap();

    assert_eq!(
        mock.request(0).url.as_str(),
        "http://app.test/users?search=ada"
    );
    assert!(mock.request(0).body.is_none());
}

#[test]
fn infinite_scroll_loads_the_next_page() {
    let mock = Mock::new();
    mock.reply(page(json!({
        "component": "Feed", "props": { "posts": [1, 2] }, "url": "/feed", "version": "1",
        "mergeProps": ["posts"],
        "scrollProps": { "posts": { "pageName": "page", "previousPage": null, "nextPage": 2, "currentPage": 1, "reset": false } },
    })));
    mock.reply(page(json!({
        "component": "Feed", "props": { "posts": [3, 4] }, "url": "/feed?page=2", "version": "1",
        "mergeProps": ["posts"],
        "scrollProps": { "posts": { "pageName": "page", "previousPage": 1, "nextPage": null, "currentPage": 2, "reset": false } },
    })));
    let client = client(&mock);

    block_on(client.visit("/feed", VisitOptions::get())).unwrap();
    let next = client
        .load_scroll_page("posts", inertia_gpui::navigation::ScrollMergeIntent::Append)
        .unwrap();
    let update = update(block_on(next).unwrap());

    let request = mock.request(1);
    assert_eq!(request.url.as_str(), "http://app.test/feed?page=2");
    assert_eq!(
        request.header("x-inertia-infinite-scroll-merge-intent"),
        Some("append")
    );
    assert_eq!(update.page.props["posts"], json!([1, 2, 3, 4]));
    assert_eq!(update.page.url, "/feed", "infinite scroll keeps the URL");
    assert!(
        client
            .load_scroll_page("posts", inertia_gpui::navigation::ScrollMergeIntent::Append)
            .is_none()
    );
}

#[test]
fn clearing_the_session_forgets_cookies_and_history() {
    let mock = Mock::new();
    mock.reply(with_header(page(users_page()), "set-cookie", "session=abc"));
    let client = client(&mock);

    block_on(client.visit("/users", VisitOptions::get())).unwrap();
    assert!(!client.cookies().is_empty());

    client.clear_session();

    assert!(client.cookies().is_empty());
    assert!(client.page().is_none());
    assert!(client.history().is_empty());
}
