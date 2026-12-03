# Testing

The repository tests at four levels, and the same approach works for applications.

| Level | How | Where |
|---|---|---|
| Protocol | A scripted `Transport` answers each request | `tests/protocol.rs` |
| Realtime | A scripted `Connector` plays the server's socket | `tests/realtime.rs` |
| GPUI | GPUI's test harness (`#[gpui::test]`, `VisualTestContext`) with a scripted transport | `tests/gpui.rs` |
| Contract | The real client against the real `inertia-laravel-rust` server, over HTTP and WebSocket | `examples/laravel-rust-desktop/backend/tests` |
| End to end | The example's views under GPUI's harness, against the real server | `examples/laravel-rust-desktop/desktop/tests` |

```sh
cargo test                                                   # protocol, realtime, unit
cargo test --features gpui                                   # + GPUI
cargo test --workspace --all-features --ignore-rust-version  # + contract and end to end
```

For your own application, the end-to-end pattern is the most useful: start your backend (or a test
instance) on a free port, create the window with `cx.add_window_view`, drive the views, and wait for
the network:

```rust,ignore
#[gpui::test]
fn signing_in_shows_the_dashboard(cx: &mut TestAppContext) {
    cx.executor().allow_parking();          // real network
    let client = Client::connect(&start_backend()).unwrap();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(client, window, cx));
    // ... app.visit(...), then poll with cx.run_until_parked() until the component is there
}
```
