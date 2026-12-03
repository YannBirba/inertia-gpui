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

## Connection

The connection reconnects with exponential backoff (1 s to 30 s), pings the server when it's quiet, and
subscribes to the channels again after a reconnection. A server refusing the application (wrong key)
stops it: `RealtimeEvent::Closed`.

| `RealtimeEvent` | |
|---|---|
| `Connected { socket_id }` | Connected, channels are being subscribed |
| `Subscribed { channel }` | The server confirmed a channel |
| `Broadcast(event)` | An event on one of the page's channels (`channel`, `event`, `data`) |
| `SubscriptionFailed { channel, error }` | Authorization refused |
| `Disconnected { reason }` | Lost; reconnecting |
| `Closed { reason }` | Stopped for good |

## Other servers

Any Pusher-compatible server works (Reverb, Soketi, Pusher): build the configuration with
`RealtimeConfig::new(url)` for a full URL and pass it to `connect_realtime` with a `Connector`
(`TungsteniteConnector` is the default one).

## Limits

Presence member events aren't exposed, and `private-encrypted-` payloads aren't decrypted. Their events
still trigger reloads, since the reload doesn't need the payload.
