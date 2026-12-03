# Architecture

```text
┌────────────────────────── GPUI adapter (feature "gpui") ───────────────────────────┐
│  InertiaApp (root view) · PageRegistry · Navigator · Poll · InertiaEvent            │
└───────────────┬─────────────────────────────────────────────────┬──────────────────┘
                │                                                 │
┌───────────────▼──────────── Inertia client ─────────┐   ┌───────▼──── realtime ─────────────┐
│ navigation: Client, visits, history, prefetch       │   │ LiveSubscriptions · PusherSession │
│ props: merge engine, deferred, once                 │   │ Realtime driver · Connector       │
│ forms: Form, Errors          protocol: page, headers│   └───────────────┬───────────────────┘
└───────────────┬─────────────────────────────────────┘                   │
┌───────────────▼──────────── HTTP transport ─────────┐   ┌───────────────▼── WebSocket ──────┐
│ Transport trait · ReqwestTransport · cookies ·      │   │ TungsteniteConnector              │
│ redirects · multipart                               │   │ (feature "websocket")             │
└─────────────────────────────────────────────────────┘   └───────────────────────────────────┘
```

Only the top layer knows GPUI. The others are plain Rust, return `Send + 'static` futures that don't
depend on a runtime, and are tested on their own.

- **Network off the UI thread**: reqwest and tungstenite run on their own small Tokio runtimes and hand
  results back through channels. GPUI's executor awaits them and applies a result only if the view still
  exists.
- **Stale responses**: each navigation has an id; a new one cancels the previous request, and a late
  background response for another page is discarded.
- **No I/O in the protocol logic**: the merge engine and the Pusher session are pure functions of their
  inputs, which keeps them deterministic and unit-tested.

The full design is [RFC-001](https://github.com/YannBirba/inertia-gpui/blob/main/docs/RFC-001.md).
