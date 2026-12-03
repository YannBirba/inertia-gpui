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

Client events (`client-` events sent by other clients) aren't supported, and neither are Pusher webhooks,
which are server-side.

## Tested against

Laravel 13 with Laravel Reverb and the official `inertia-laravel` 3: live props driven by the server's own
`liveProps` metadata, public, private, presence and `private-encrypted-` channels, authorized by Laravel's
`/broadcasting/auth` behind its CSRF middleware. The test is `tests/laravel.rs`, run by CI's `laravel` job; locally
it's ignored unless asked for, because it needs the app running: `tests/laravel-app/setup.sh <directory>`
builds and starts it.
