//! Optimistic updates: shown while a visit is in flight, replaced by the
//! server's props on success, rolled back otherwise.

mod support;

use futures::FutureExt;
use futures::executor::block_on;
use inertia_gpui::transport::HttpResponse;
use inertia_gpui::{Client, ClientConfig, VisitError, VisitOptions};
use serde_json::{Value, json};
use support::*;

fn client(mock: &Mock) -> Client {
    let mut config = ClientConfig::parse("http://app.test").unwrap();
    config.version = Some("1".into());
    Client::new(config, mock.clone())
}

fn todos_page(todos: Value) -> Value {
    json!({
        "component": "Todos/Index",
        "props": { "errors": {}, "todos": todos, "count": 1 },
        "url": "/todos",
        "version": "1",
    })
}

/// A client on the todo list, with one todo.
fn on_todos(mock: &Mock) -> Client {
    mock.reply(page(todos_page(json!(["Buy milk"]))));
    let client = client(mock);
    block_on(client.visit("/todos", VisitOptions::get())).unwrap();
    client
}

/// Add `title` to the todos, optimistically.
fn add(title: &'static str) -> VisitOptions {
    VisitOptions::post(json!({ "title": title })).optimistic(move |props| {
        let mut todos = props["todos"].as_array().cloned().unwrap_or_default();
        todos.push(json!(title));
        json!({ "todos": todos })
    })
}

fn todos(client: &Client) -> Value {
    client.page().unwrap().props["todos"].clone()
}

#[test]
fn the_update_shows_at_once_and_the_server_props_replace_it() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    let answer = mock.reply_later();

    let mut visit = Box::pin(client.visit("/todos", add("Write docs")));
    // Shown before the request is even sent.
    assert_eq!(todos(&client), json!(["Buy milk", "Write docs"]));
    assert!(client.has_optimistic_updates());
    assert!((&mut visit).now_or_never().is_none());

    // Other props are untouched; the confirmed page and the history aren't changed.
    assert_eq!(client.page().unwrap().props["count"], json!(1));
    assert_eq!(
        client.confirmed_page().unwrap().props["todos"],
        json!(["Buy milk"])
    );
    assert_eq!(
        client.history().current().unwrap().page.props["todos"],
        json!(["Buy milk"])
    );

    // The server's version wins (here it also normalized the title).
    let _ = answer.send(page(todos_page(json!(["Buy milk", "Write the docs"]))));
    let update = block_on(visit).unwrap();
    assert_eq!(
        update.page().unwrap().page.props["todos"],
        json!(["Buy milk", "Write the docs"])
    );
    assert_eq!(todos(&client), json!(["Buy milk", "Write the docs"]));
    assert!(!client.has_optimistic_updates());
}

#[test]
fn a_failed_visit_rolls_back() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    mock.reply(HttpResponse {
        status: 500,
        body: b"Server Error".to_vec(),
        ..HttpResponse::default()
    });

    let visit = client.visit("/todos", add("Write docs"));
    assert_eq!(todos(&client), json!(["Buy milk", "Write docs"]));

    assert!(matches!(
        block_on(visit),
        Err(VisitError::Http { status: 500, .. })
    ));
    assert_eq!(todos(&client), json!(["Buy milk"]));
    assert!(!client.has_optimistic_updates());
}

#[test]
fn validation_errors_roll_back_to_the_server_props() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    // Laravel redirects back with the errors and the unchanged props.
    mock.reply(redirect(302, "/todos"));
    mock.reply(page(json!({
        "component": "Todos/Index",
        "props": { "errors": { "title": "The title field is required." }, "todos": ["Buy milk"], "count": 1 },
        "url": "/todos",
        "version": "1",
    })));

    let update = block_on(client.visit("/todos", add(""))).unwrap();
    let update = update.page().unwrap();
    assert!(update.has_errors());
    assert_eq!(update.page.props["todos"], json!(["Buy milk"]));
    assert_eq!(todos(&client), json!(["Buy milk"]));
}

#[test]
fn cancelled_and_dropped_visits_roll_back() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    let _first = mock.reply_later();
    let _second = mock.reply_later();

    // Superseded by another navigation.
    let mut first = Box::pin(client.visit("/todos", add("Write docs")));
    assert!((&mut first).now_or_never().is_none());
    client.cancel();
    assert!(matches!(block_on(first), Err(VisitError::Cancelled)));
    assert_eq!(todos(&client), json!(["Buy milk"]));

    // Dropped before it ends.
    let mut second = Box::pin(client.visit("/todos", add("Walk the dog")));
    assert!((&mut second).now_or_never().is_none());
    assert_eq!(todos(&client), json!(["Buy milk", "Walk the dog"]));
    drop(second);
    assert_eq!(todos(&client), json!(["Buy milk"]));

    // Never polled at all.
    let third = client.visit("/todos", add("Water the plants"));
    assert_eq!(todos(&client), json!(["Buy milk", "Water the plants"]));
    drop(third);
    assert_eq!(todos(&client), json!(["Buy milk"]));
}

#[test]
fn updates_stack_and_end_independently() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    let first_answer = mock.reply_later();
    let second_answer = mock.reply_later();

    // Background visits don't cancel each other.
    let mut first = Box::pin(client.visit("/todos", add("Write docs").background()));
    let mut second = Box::pin(client.visit("/todos", add("Walk the dog").background()));
    assert!((&mut first).now_or_never().is_none());
    assert!((&mut second).now_or_never().is_none());
    assert_eq!(
        todos(&client),
        json!(["Buy milk", "Write docs", "Walk the dog"])
    );

    // The first one fails: only its update goes away.
    drop(first_answer);
    assert!(block_on(first).is_err());
    assert_eq!(todos(&client), json!(["Buy milk", "Walk the dog"]));

    let _ = second_answer.send(page(todos_page(json!(["Buy milk", "Walk the dog"]))));
    block_on(second).unwrap();
    assert_eq!(todos(&client), json!(["Buy milk", "Walk the dog"]));
    assert!(!client.has_optimistic_updates());
}

#[test]
fn a_page_arriving_meanwhile_keeps_the_update_on_top() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    let answer = mock.reply_later();
    // A poll brings a todo added elsewhere.
    mock.reply(page(todos_page(json!(["Buy milk", "Call mum"]))));

    let mut visit = Box::pin(client.visit("/todos", add("Write docs")));
    assert!((&mut visit).now_or_never().is_none());

    let poll = block_on(client.reload(VisitOptions::get().only(["todos"]))).unwrap();
    // The update runs again on the new props, in the poll's result too.
    assert_eq!(
        poll.page().unwrap().page.props["todos"],
        json!(["Buy milk", "Call mum", "Write docs"])
    );
    assert_eq!(
        todos(&client),
        json!(["Buy milk", "Call mum", "Write docs"])
    );

    let _ = answer.send(page(todos_page(json!([
        "Buy milk",
        "Call mum",
        "Write docs"
    ]))));
    block_on(visit).unwrap();
    assert!(!client.has_optimistic_updates());
}

#[test]
fn the_update_only_applies_to_the_page_it_was_made_on() {
    let mock = Mock::new();
    let client = on_todos(&mock);
    let answer = mock.reply_later();
    mock.reply(page(json!({
        "component": "Todos/Index", "props": { "errors": {}, "todos": ["Archived"], "count": 1 },
        "url": "/todos/archived", "version": "1",
    })));

    let mut visit = Box::pin(client.visit("/todos", add("Write docs").background()));
    assert!((&mut visit).now_or_never().is_none());

    // Same component, another URL: not this page's update.
    block_on(client.visit("/todos/archived", VisitOptions::get())).unwrap();
    assert_eq!(todos(&client), json!(["Archived"]));

    drop(answer);
    let _ = block_on(visit);
}
