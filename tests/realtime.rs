//! The realtime driver against a scripted WebSocket and a scripted backend.

mod support;

use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::Either;
use futures_timer::Delay;
use inertia_gpui::realtime::{Realtime, RealtimeConfig, RealtimeEvent};
use inertia_gpui::transport::{HttpResponse, Method};
use inertia_gpui::{Client, ClientConfig, VisitOptions, VisitOutcome};
use serde_json::{Value, json};
use support::{Mock, Scripted, Server, page, with_header};

fn receive(server: &mut Server) -> Value {
    serde_json::from_str(&within(server.from_client.next()).expect("socket closed")).unwrap()
}

fn within<F: std::future::Future + Unpin>(future: F) -> F::Output {
    match futures::executor::block_on(futures::future::select(
        future,
        Delay::new(Duration::from_secs(5)),
    )) {
        Either::Left((output, _)) => output,
        Either::Right(_) => panic!("timed out"),
    }
}

fn connected(socket_id: &str) -> Value {
    json!({
        "event": "pusher:connection_established",
        "data": json!({ "socket_id": socket_id, "activity_timeout": 30 }).to_string(),
    })
}

fn live_page() -> Value {
    json!({
        "component": "Orders/Show", "url": "/orders/1", "version": "1",
        "props": { "order": { "status": "pending" } },
        "liveProps": { "order": {
            "listeners": [{ "channel": { "name": "orders.1", "type": "private" }, "events": ["OrderUpdated"] }],
        }},
    })
}

fn auth_reply(auth: &str) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: json!({ "auth": auth }).to_string().into_bytes(),
    }
}

fn start(
    mock: &Mock,
) -> (
    Client,
    Realtime,
    UnboundedReceiver<RealtimeEvent>,
    UnboundedReceiver<Server>,
) {
    let client = Client::new(
        ClientConfig::parse("http://app.test").unwrap(),
        mock.clone(),
    );
    let (scripted, connections) = Scripted::new();
    let mut config = RealtimeConfig::reverb("ws://ws.test", "key").unwrap();
    config.reconnect_min = Duration::from_millis(10);

    let (realtime, events, driver) = Realtime::new(config, client.clone(), scripted);
    std::thread::spawn(move || futures::executor::block_on(driver));
    (client, realtime, events, connections)
}

#[test]
fn authorizes_private_channels_with_the_session_and_delivers_events() {
    let mock = Mock::new();
    mock.reply(with_header(
        page(live_page()),
        "set-cookie",
        "XSRF-TOKEN=token-1; Path=/",
    ));
    let (client, realtime, mut events, mut connections) = start(&mock);

    let VisitOutcome::Page(update) =
        futures::executor::block_on(client.visit("/orders/1", VisitOptions::get())).unwrap()
    else {
        panic!("expected a page");
    };
    realtime.follow(&update.page);

    // Credentials come from the backend, with the session and CSRF token.
    mock.reply(auth_reply("key:signature"));
    let mut server = within(connections.next()).unwrap();
    server.send(connected("1.1"));
    assert_eq!(
        within(events.next()),
        Some(RealtimeEvent::Connected {
            socket_id: "1.1".into()
        })
    );
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:subscribe", "data": { "channel": "private-orders.1", "auth": "key:signature" } })
    );

    let auth = mock.request(1);
    assert_eq!(auth.method, Method::Post);
    assert_eq!(auth.url.as_str(), "http://app.test/broadcasting/auth");
    assert_eq!(auth.header("x-xsrf-token"), Some("token-1"));
    assert_eq!(auth.header("cookie"), Some("XSRF-TOKEN=token-1"));
    assert_eq!(
        String::from_utf8(auth.body.unwrap().bytes).unwrap(),
        "socket_id=1.1&channel_name=private-orders.1"
    );

    server.send(json!({ "event": "pusher_internal:subscription_succeeded", "channel": "private-orders.1", "data": "{}" }));
    server.send(json!({ "event": "App\\Events\\OrderUpdated", "channel": "private-orders.1", "data": "{\"id\":1}" }));
    assert_eq!(
        within(events.next()),
        Some(RealtimeEvent::Subscribed {
            channel: "private-orders.1".into()
        })
    );
    let Some(RealtimeEvent::Broadcast(event)) = within(events.next()) else {
        panic!("expected a broadcast");
    };
    assert_eq!(event.event, "App\\Events\\OrderUpdated");
    assert_eq!(event.data, json!({ "id": 1 }));

    // Server pings are answered.
    server.send(json!({ "event": "pusher:ping", "data": {} }));
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:pong", "data": {} })
    );

    // Leaving the page unsubscribes.
    realtime.set_channels(Vec::<String>::new());
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:unsubscribe", "data": { "channel": "private-orders.1" } })
    );
}

#[test]
fn reconnects_and_subscribes_again() {
    let mock = Mock::new();
    let (_client, realtime, mut events, mut connections) = start(&mock);
    realtime.set_channels(["orders"]);

    let mut server = within(connections.next()).unwrap();
    server.send(connected("1.1"));
    within(events.next());
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:subscribe", "data": { "channel": "orders" } })
    );

    // The server goes away.
    drop(server);
    assert!(matches!(
        within(events.next()),
        Some(RealtimeEvent::Disconnected { .. })
    ));

    let mut server = within(connections.next()).unwrap();
    server.send(connected("2.2"));
    assert_eq!(
        within(events.next()),
        Some(RealtimeEvent::Connected {
            socket_id: "2.2".into()
        })
    );
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:subscribe", "data": { "channel": "orders" } })
    );

    // A refused application stops the driver.
    server.send(json!({ "event": "pusher:error", "data": { "code": 4001, "message": "Application does not exist" } }));
    assert_eq!(
        within(events.next()),
        Some(RealtimeEvent::Closed {
            reason: "Application does not exist".into()
        })
    );
    assert_eq!(within(events.next()), None);
}

#[test]
fn refused_authorizations_are_reported() {
    let mock = Mock::new();
    mock.reply(HttpResponse {
        status: 403,
        ..HttpResponse::default()
    });
    let (_client, realtime, mut events, mut connections) = start(&mock);
    realtime.set_channels(["private-orders.2"]);

    let server = within(connections.next()).unwrap();
    server.send(connected("1.1"));
    within(events.next());
    assert_eq!(
        within(events.next()),
        Some(RealtimeEvent::SubscriptionFailed {
            channel: "private-orders.2".into(),
            error: "authorization refused (HTTP 403)".into()
        })
    );
}

#[test]
fn joined_channels_stay_when_the_page_changes() {
    let mock = Mock::new();
    let (_client, realtime, mut events, mut connections) = start(&mock);
    realtime.set_channels(["orders"]);
    realtime.join("chat");

    let mut server = within(connections.next()).unwrap();
    server.send(connected("1.1"));
    within(events.next());
    let mut subscribed = vec![receive(&mut server), receive(&mut server)];
    subscribed.sort_by_key(|frame| frame["data"]["channel"].as_str().unwrap().to_owned());
    assert_eq!(
        subscribed,
        [
            json!({ "event": "pusher:subscribe", "data": { "channel": "chat" } }),
            json!({ "event": "pusher:subscribe", "data": { "channel": "orders" } }),
        ]
    );

    // Another page without live props: only its channels go.
    realtime.set_channels(Vec::<String>::new());
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:unsubscribe", "data": { "channel": "orders" } })
    );
    realtime.leave("chat");
    assert_eq!(
        receive(&mut server),
        json!({ "event": "pusher:unsubscribe", "data": { "channel": "chat" } })
    );
}
