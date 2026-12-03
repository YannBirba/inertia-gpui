//! The client against a real Laravel app: the official `inertia-laravel`
//! adapter, Laravel's own session and CSRF middleware, and Reverb.
//!
//! Ignored by default: it needs the app running. Run it with
//!
//! ```sh
//! LARAVEL_TEST_APP=http://127.0.0.1:8000 REVERB_TEST_WS=ws://127.0.0.1:8080 \
//! REVERB_TEST_KEY=<REVERB_APP_KEY> cargo test --test laravel -- --ignored
//! ```
//!
//! `tests/laravel-app/setup.sh <directory>` builds and starts that app (it
//! prints the variables), as CI does. `tests/laravel-app/rust-reverb.sh
//! <directory>` then swaps its Reverb for Laravel for Rust's. What it provides, in its `web` routes:
//!
//! - `GET /dev/login/{name}`: logs in `{name}@example.test`, creating it;
//! - `GET /dev/fire/{kind}`: broadcasts now (`ShouldBroadcastNow`) an event
//!   `App\Events\Ping` with `{"kind": kind, "secret": "FR76 1234"}`, on
//!   `news` (public), `orders.1` (private), `room` (presence) or `secrets`
//!   (`EncryptedPrivateChannel`), for `kind` = `public`, `private`, `presence`,
//!   `encrypted`;
//! - channels: `orders.{id}` and `secrets` authorized for any user, `room`
//!   returning `['id' => $user->id, 'name' => $user->name]`, `forbidden`
//!   refused;
//! - `encryption_master_key_base64` set in the Reverb connection's options;
//! - Inertia pages, behind `auth` (`login` renders `Login`):
//!   - `GET /orders/1`: `Orders/Show` with `preserveBigIntegers()`, a live
//!     prop `order` (`{id, status}`, on `OrderUpdated`, channel
//!     `PrivateChannel('orders.1')`), a deferred `stats` (`{count: 3}`) and
//!     `tracking` = 9007199254740993;
//!   - `POST /orders/1/ship`: validates `note` (`required|min:3`), sets the
//!     status to `shipped`, broadcasts `OrderUpdated` on `orders.1`, and
//!     returns `Inertia::flash('message', 'Shipped')->back()`;
//!   - `GET /vault`: `Inertia::encryptHistory()`, renders `Vault`;
//!   - `POST /logout`: logs out, `Inertia::clearHistory()`, redirects to
//!     `/goodbye` (`Goodbye`).

#![cfg(all(feature = "reqwest", feature = "websocket"))]

use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::executor::block_on;
use inertia_gpui::realtime::{
    LiveSubscriptions, PresenceChange, Realtime, RealtimeConfig, RealtimeEvent,
    TungsteniteConnector,
};
use inertia_gpui::transport::Method;
use inertia_gpui::{Client, PageUpdate, VisitOptions, VisitOutcome};
use serde_json::json;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} (see the module docs)"))
}

fn signed_in(name: &str) -> Client {
    let client = Client::connect(&env("LARAVEL_TEST_APP")).unwrap();
    let response =
        block_on(client.request(Method::Get, &format!("/dev/login/{name}"), None, Vec::new()))
            .unwrap();
    assert_eq!(response.status, 200, "the app needs /dev/login/{{name}}");
    client
}

fn fire(client: &Client, kind: &str) {
    let response =
        block_on(client.request(Method::Get, &format!("/dev/fire/{kind}"), None, Vec::new()))
            .unwrap();
    assert_eq!(response.status, 200, "the app needs /dev/fire/{{kind}}");
}

fn listen(client: &Client) -> (Realtime, UnboundedReceiver<RealtimeEvent>) {
    let config = RealtimeConfig::reverb(&env("REVERB_TEST_WS"), &env("REVERB_TEST_KEY")).unwrap();
    let (realtime, events, driver) =
        Realtime::new(config, client.clone(), TungsteniteConnector::new().unwrap());
    std::thread::spawn(move || block_on(driver));
    (realtime, events)
}

/// The next event matching `wanted`, skipping the others (with a timeout).
fn wait_for(
    events: &mut UnboundedReceiver<RealtimeEvent>,
    what: &str,
    wanted: impl Fn(&RealtimeEvent) -> bool,
) -> RealtimeEvent {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let next = block_on(async {
            match futures::future::select(events.next(), futures_timer::Delay::new(left)).await {
                futures::future::Either::Left((event, _)) => event,
                futures::future::Either::Right(_) => None,
            }
        });
        match next {
            Some(event) if wanted(&event) => return event,
            Some(_) => continue,
            None => panic!("timed out waiting for {what}"),
        }
    }
}

fn subscribed(channel: &'static str) -> impl Fn(&RealtimeEvent) -> bool {
    move |event| matches!(event, RealtimeEvent::Subscribed { channel: c } if c == channel)
}

fn broadcast_on(channel: &'static str) -> impl Fn(&RealtimeEvent) -> bool {
    move |event| matches!(event, RealtimeEvent::Broadcast(b) if b.channel == channel)
}

#[test]
#[ignore = "needs a Laravel app with Reverb, see the module docs"]
fn realtime_channels_work_against_a_real_reverb() {
    let ada = signed_in("ada");
    let (realtime, mut events) = listen(&ada);
    realtime.set_channels(["news", "private-orders.1", "private-encrypted-secrets"]);

    wait_for(&mut events, "the connection", |event| {
        matches!(event, RealtimeEvent::Connected { .. })
    });

    // Public, private (authorized by /broadcasting/auth with the session and
    // the CSRF token) and encrypted channels.
    for (channel, kind) in [
        ("news", "public"),
        ("private-orders.1", "private"),
        ("private-encrypted-secrets", "encrypted"),
    ] {
        fire(&ada, kind);
        let RealtimeEvent::Broadcast(event) = wait_for(&mut events, channel, broadcast_on(channel))
        else {
            unreachable!()
        };
        assert_eq!(event.event, "App\\Events\\Ping");
        assert_eq!(event.data["kind"], kind, "decrypted on encrypted channels");
        assert_eq!(event.data["secret"], "FR76 1234");
    }

    // Presence: everyone on subscribing, then arrivals and departures.
    realtime.join("presence-room");
    let RealtimeEvent::Presence {
        change: PresenceChange::Here(members),
        ..
    } = wait_for(&mut events, "the members", |event| {
        matches!(
            event,
            RealtimeEvent::Presence {
                change: PresenceChange::Here(_),
                ..
            }
        )
    })
    else {
        unreachable!()
    };
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].info["name"], "Ada");

    let bob = signed_in("bob");
    let (bob_realtime, mut bob_events) = listen(&bob);
    bob_realtime.join("presence-room");
    wait_for(
        &mut bob_events,
        "bob's subscription",
        subscribed("presence-room"),
    );
    let RealtimeEvent::Presence {
        change: PresenceChange::Joining(member),
        ..
    } = wait_for(&mut events, "bob joining", |event| {
        matches!(
            event,
            RealtimeEvent::Presence {
                change: PresenceChange::Joining(_),
                ..
            }
        )
    })
    else {
        unreachable!()
    };
    assert_eq!(member.info["name"], "Bob");

    fire(&bob, "presence");
    wait_for(
        &mut events,
        "the presence broadcast",
        broadcast_on("presence-room"),
    );

    // A whisper (client event) from Bob, stamped with his id by Reverb.
    bob_realtime
        .whisper("presence-room", "typing", json!({ "field": "note" }))
        .unwrap();
    let RealtimeEvent::Broadcast(whisper) = wait_for(
        &mut events,
        "bob's whisper",
        |event| matches!(event, RealtimeEvent::Broadcast(b) if b.event == "client-typing"),
    ) else {
        unreachable!()
    };
    assert_eq!(whisper.data["field"], "note");
    assert_eq!(whisper.user_id.as_deref(), member.id.as_str().into());

    bob_realtime.leave("presence-room");
    let RealtimeEvent::Presence {
        change: PresenceChange::Leaving(member),
        ..
    } = wait_for(&mut events, "bob leaving", |event| {
        matches!(
            event,
            RealtimeEvent::Presence {
                change: PresenceChange::Leaving(_),
                ..
            }
        )
    })
    else {
        unreachable!()
    };
    assert_eq!(member.info["name"], "Bob");

    // A channel the backend refuses.
    realtime.join("private-forbidden");
    wait_for(
        &mut events,
        "the refusal",
        |event| matches!(event, RealtimeEvent::SubscriptionFailed { channel, .. } if channel == "private-forbidden"),
    );
}

fn visit(client: &Client, url: &str, options: VisitOptions) -> PageUpdate {
    match block_on(client.visit(url, options)).unwrap() {
        VisitOutcome::Page(update) => *update,
        other => panic!("expected a page from {url}, got {other:?}"),
    }
}

#[test]
#[ignore = "needs a Laravel app with inertia-laravel and Reverb, see the module docs"]
fn the_protocol_works_against_inertia_laravel() {
    let ada = signed_in("ada");

    // Shared props, big integers, deferred props.
    let show = visit(&ada, "/orders/1", VisitOptions::get());
    assert_eq!(show.page.component, "Orders/Show");
    assert_eq!(show.page.props["auth"]["user"]["name"], "Ada");
    assert_eq!(
        show.page.prop::<u64>("tracking").unwrap().unwrap(),
        9007199254740993
    );
    assert_eq!(show.deferred.len(), 1);
    let (_, props) = show.deferred[0].clone();
    block_on(ada.load_deferred(props)).unwrap();
    assert_eq!(ada.page().unwrap().props["stats"]["count"], 3);

    // The live prop's channel, from the server's own metadata.
    let mut plan = LiveSubscriptions::for_page(&ada.page().unwrap());
    let (realtime, mut events) = listen(&ada);
    realtime.follow_plan(&plan);
    wait_for(
        &mut events,
        "the live channel",
        subscribed("private-orders.1"),
    );

    // Laravel's CSRF middleware accepts the token; validation errors come
    // back on the same page.
    let failed = visit(
        &ada,
        "/orders/1/ship",
        VisitOptions::post(json!({ "note": "" })),
    );
    assert_eq!(failed.page.component, "Orders/Show");
    assert!(failed.has_errors());
    assert!(!failed.errors.get("note").is_empty());

    let shipped = visit(
        &ada,
        "/orders/1/ship",
        VisitOptions::post(json!({ "note": "fragile" })),
    );
    assert!(!shipped.has_errors());
    assert_eq!(shipped.flash["message"], "Shipped");
    assert_eq!(shipped.page.props["order"]["status"], "shipped");

    // The broadcast reaches the live prop, whose reload brings the new value.
    // (The other test broadcasts on this channel too.)
    let RealtimeEvent::Broadcast(event) = wait_for(
        &mut events,
        "OrderUpdated",
        |event| matches!(event, RealtimeEvent::Broadcast(b) if b.event == "OrderUpdated"),
    ) else {
        unreachable!()
    };
    let options = plan
        .on_event(&event.channel, &event.event, std::time::Instant::now())
        .expect("the live prop listens for OrderUpdated");
    let reloaded = block_on(ada.reload(options)).unwrap();
    assert_eq!(
        reloaded.page().unwrap().page.props["order"]["status"],
        "shipped"
    );

    // History encryption and clearing.
    let vault = visit(&ada, "/vault", VisitOptions::get());
    assert!(vault.page.encrypt_history);
    let goodbye = visit(&ada, "/logout", VisitOptions::post(json!({})));
    assert_eq!(goodbye.page.component, "Goodbye");
    assert!(goodbye.cleared_history);
    assert_eq!(ada.history().len(), 1);

    // Signed out: Laravel redirects to the login page.
    let login = visit(&ada, "/orders/1", VisitOptions::get());
    assert_eq!(login.page.component, "Login");
}
