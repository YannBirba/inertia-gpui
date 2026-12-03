# Live props

A live prop refreshes when an event is broadcast on a channel. On the server:

```rust,ignore
inertia::live(order, [LiveListener::new(LiveChannel::private("orders.1"), ["OrderUpdated"])])
```

On the client, connect the app to your Reverb server once:

```rust,ignore
app.update(cx, |app, cx| {
    app.connect_reverb("wss://ws.example.com", "REVERB_APP_KEY", window, cx)
})
.expect("a valid Reverb URL");
```

From then on, `InertiaApp`:

1. listens to the channels of each page's live props, and leaves them when the page changes;
2. on `OrderUpdated`, reloads `order` in the background (a partial reload), respecting the prop's
   throttle;
3. publishes every realtime event as `InertiaEvent::Realtime`, for toasts or a connection indicator.

Listeners match both the name the server declares (`OrderUpdated`) and Laravel's default broadcast name,
the class name (`App\Events\OrderUpdated`).

## Private and presence channels

Like Laravel Echo, the client asks your backend for credentials: a form-encoded `POST /broadcasting/auth`
with the socket id and the channel name, sent with the session's cookies and CSRF token. Your channel
authorization callbacks decide. A refused channel is reported as `RealtimeEvent::SubscriptionFailed`.
Use `RealtimeConfig::auth_endpoint` for another path.

## Presence and other channels

The app can listen to channels of its own, on top of the page's live props: they stay when the page
changes, until it leaves them.

```rust,ignore
if let Some(realtime) = app.realtime() {
    realtime.join("presence-orders.1");
}
```

On presence channels the members arrive as `RealtimeEvent::Presence`, named like Laravel Echo's
callbacks:

| `PresenceChange` | |
|---|---|
| `Here(members)` | Subscribed: everyone on the channel, this user included |
| `Joining(member)` | Someone joined |
| `Leaving(member)` | Someone left (with the info they joined with) |

A `Member` has the `id` and the `info` your channel authorization callback returned for that user.

## Client events (whisper)

Like Echo's `whisper`, the app can send an event straight to the other subscribers of a private or presence
channel, without going through the backend: someone is typing, a cursor moved...

```rust,ignore
realtime.whisper("presence-chat.1", "typing", json!({ "name": "Ada" }))?; // sent as `client-typing`
```

Others receive it as a `RealtimeEvent::Broadcast` whose event is `client-typing`
(`BroadcastEvent::is_client_event`); on presence channels `user_id` says who sent it. Public and encrypted
channels refuse client events (`WhisperError::ChannelRefusesClientEvents`, as the Pusher protocol requires),
and a whisper sent before the channel is subscribed is dropped, like pusher-js does. Reverb only relays them
from members by default (`accept_client_events_from`).

## Encrypted channels

On `private-encrypted-` channels the server only relays ciphertext. The client gets the channel's key from
`/broadcasting/auth` (`shared_secret`, which Laravel derives from `PUSHER_ENCRYPTION_MASTER_KEY`) and
decrypts each payload (XSalsa20-Poly1305, like pusher-js) before delivering it. A payload that doesn't
decrypt is dropped with a warning. The key is forgotten when the socket closes, and fetched again on the
next one.

## Connection

The connection reconnects with exponential backoff (1 s to 30 s), pings the server when it's quiet, and
subscribes to the channels again after a reconnection. A server refusing the application (wrong key)
stops it: `RealtimeEvent::Closed`.

| `RealtimeEvent` | |
|---|---|
| `Connected { socket_id }` | Connected, channels are being subscribed |
| `Subscribed { channel }` | The server confirmed a channel |
| `Broadcast(event)` | An event on one of the channels (`channel`, `event`, `data`, decrypted) |
| `Presence { channel, change }` | The members of a presence channel changed |
| `SubscriptionFailed { channel, error }` | Authorization refused |
| `Disconnected { reason }` | Lost; reconnecting |
| `Closed { reason }` | Stopped for good |

## Other servers

Any Pusher-compatible server works (Reverb, Soketi, Pusher): build the configuration with
`RealtimeConfig::new(url)` for a full URL and pass it to `connect_realtime` with a `Connector`
(`TungsteniteConnector` is the default one).

## Limits

Pusher webhooks aren't supported: they're server-side.

## Tested against

Laravel 13 with the official `inertia-laravel` 3, with Laravel Reverb (PHP) and with Laravel for Rust's
Reverb server: live props driven by the server's own
`liveProps` metadata, public, private, presence and `private-encrypted-` channels, client events, authorized by Laravel's
`/broadcasting/auth` behind its CSRF middleware. The test is `tests/laravel.rs`, run by CI's `laravel` job; locally
it's ignored unless asked for, because it needs the app running: `tests/laravel-app/setup.sh <directory>`
builds and starts it.
