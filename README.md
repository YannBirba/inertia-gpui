# inertia-gpui

[![crates.io](https://img.shields.io/crates/v/inertia-gpui.svg)](https://crates.io/crates/inertia-gpui)
[![docs.rs](https://img.shields.io/docsrs/inertia-gpui)](https://docs.rs/inertia-gpui)

A native Rust client for the [Inertia.js](https://inertiajs.com) **v3** protocol, with an adapter for
[GPUI](https://www.gpui.rs).

Your backend (for instance Laravel for Rust with [`inertia-laravel-rust`](https://github.com/inertiajs/inertia-laravel-rust))
keeps routing, controllers, authentication, validation and data, and returns Inertia pages. `inertia-gpui`
fetches those pages and hands them to **native GPUI views**: no browser, no WebView, no HTML, no JavaScript.

```
GPUI views  ◀──  inertia-gpui (registry · client · props merge · transport)  ◀── HTTP ──  Inertia backend
```

**Documentation: [yannbirba.github.io/inertia-gpui](https://yannbirba.github.io/inertia-gpui/)** (guide and API
reference). On crates.io: [`inertia-gpui`](https://crates.io/crates/inertia-gpui). The design is described in [docs/RFC-001.md](docs/RFC-001.md), and what's implemented is listed in
[docs/STATUS.md](docs/STATUS.md).

## Quick start

```toml
[dependencies]
inertia-gpui = { version = "0.3", features = ["gpui"] }
gpui = "0.2.2"
```

Rust 1.88 or later. On Linux, if GPUI fails to build with `cannot find value ENOATTR`, patch its `xattr`
dependency as described in [Getting started](https://yannbirba.github.io/inertia-gpui/guide/getting-started.html).

Write one GPUI view per Inertia component:

```rust
use gpui::{Context, IntoElement, ParentElement, Render, Window, div};
use inertia_gpui::gpui::{InertiaPage, Navigator};
use inertia_gpui::Page;

struct UsersIndex {
    users: Vec<serde_json::Value>,
    inertia: Navigator,
}

impl InertiaPage for UsersIndex {
    fn new(page: &Page, inertia: Navigator, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { users: page.prop("users").and_then(Result::ok).unwrap_or_default(), inertia }
    }

    // Partial reloads, deferred props and form errors land here (same component).
    fn page_updated(&mut self, page: &Page, _: &mut Window, cx: &mut Context<Self>) {
        self.users = page.prop("users").and_then(Result::ok).unwrap_or_default();
        cx.notify();
    }
}

impl Render for UsersIndex {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.users.iter().map(|user| user["name"].to_string()))
    }
}
```

Register the components and mount the root view:

```rust
use gpui::{AppContext, Application};
use inertia_gpui::gpui::{InertiaApp, PageRegistry};
use inertia_gpui::{Client, VisitOptions};

fn main() {
    let client = Client::connect("http://127.0.0.1:8000").unwrap();

    Application::new().run(move |cx| {
        cx.open_window(Default::default(), |window, cx| {
            let registry = PageRegistry::new().register::<UsersIndex>("Users/Index");
            let app = cx.new(|_| InertiaApp::new(client, registry).with_title(|page| Some(page.component.clone())));
            app.update(cx, |app, cx| app.visit("/users", VisitOptions::get(), window, cx));
            app
        })
        .unwrap();
    });
}
```

Navigate from a page with its `Navigator`: `inertia.visit("/users/1", VisitOptions::get(), window, cx)`,
`inertia.reload(VisitOptions::get().only(["stats"]), window, cx)`, `inertia.back(window, cx)`.

### Forms

The backend validates. A failed submission redirects back and the errors arrive in the `errors` prop;
`Form` carries them to the view, keeps the values, and tracks the submission state:

```rust
let options = self.form.start(Method::Post);          // processing = true
let submit = self.inertia.submit("/users", options, window, cx);
cx.spawn(async move |this, cx| {
    let result = submit.await;
    this.update(cx, |this, cx| { this.form.finish(&result); cx.notify() }).ok(); // errors or success
})
.detach();
```

Files go through `form.set_file("avatar", FilePart::read(path)?)`. A form with files is sent as
`multipart/form-data`, with upload progress.

To show the result before the server answers, add an optimistic update. It's rolled back if the visit
fails, and replaced by the server's props when it succeeds:

```rust
let options = self.form.start(Method::Post).optimistic(|props| {
    let mut todos = props["todos"].as_array().cloned().unwrap_or_default();
    todos.push(json!({ "title": "Write the docs" }));
    json!({ "todos": todos })
});
```

### Live props

Props declared live on the server (`inertia::live(...)` with channel listeners) refresh when their broadcast
event arrives. Connect the app to your Reverb (or any Pusher-compatible) server once:

```rust
app.update(cx, |app, cx| app.connect_reverb("wss://ws.example.com", "REVERB_APP_KEY", window, cx))
    .expect("a valid Reverb URL");
```

From then on, `InertiaApp` listens to the channels of each page's live props and reloads the props an event
refreshes, in the background and throttled. Private and presence channels are authorized through your
backend's `/broadcasting/auth` with the session's cookies and CSRF token, like Laravel Echo does;
`private-encrypted-` payloads are decrypted with the channel's shared secret. Every realtime event
(broadcasts, presence members joining and leaving, refused channels, reconnections) is also published as
`InertiaEvent::Realtime`. `app.realtime().join("presence-chat")` listens to a channel of the app's own,
whatever the page.

Without GPUI, `realtime::Realtime` gives you the same connection as a handle, a stream of events and a driver
future to spawn on any executor.

### Without GPUI

The client knows nothing about GPUI. Without the `gpui` feature you get the protocol client alone, and you
can await its futures on any executor:

```rust
let client = inertia_gpui::Client::connect("http://127.0.0.1:8000")?;
if let VisitOutcome::Page(update) = client.visit("/users", VisitOptions::get()).await? {
    println!("{}: {:?}", update.page.component, update.page.props);
}
```

## Layers

| Module | Role | Knows GPUI? |
|---|---|---|
| `protocol` | Page object v3, headers, response classification | no |
| `transport` | `Transport` trait, reqwest transport, cookie jar, redirects, multipart | no |
| `props` | Merge engine (merge, prepend, deep merge, match on, once props), deferred props | no |
| `navigation` | `Client`: visits, history, cancellation, stale responses, prefetch, infinite scroll | no |
| `forms` | `Form`, `Errors` | no |
| `realtime` | Live props: Pusher protocol (Reverb), channel authorization, reconnection, WebSocket connector | no |
| `gpui` | `PageRegistry`, `InertiaApp`, `Navigator`, `Poll` | yes |

The prop merge rules are ported from the official JavaScript client, so a partial reload merges the same way
natively as in a browser.

## Native specifics

- **First visit**: it's an Inertia visit too (`X-Inertia: true`), so the backend returns JSON, not HTML.
- **Version**: the browser reloads on a version mismatch. A native build can't, so by default the client
  adopts the server's version (`VersionPolicy::Adopt`). Use `VersionPolicy::Strict` to refuse a mismatch.
- **Cookies and CSRF**: the client keeps a cookie jar that honours `Secure`, `Domain`, `Path` and expiry, in
  memory or persisted between launches (`client.cookies().persist_to(EncryptedFile::with_keyring(..))`: an
  encrypted file whose key lives in the OS secure storage). On mutations it sends the `XSRF-TOKEN` cookie back as `X-XSRF-TOKEN`, like Laravel expects. It also
  sends `Referer`, which servers use to redirect "back" after a failed validation.
- **Redirects**: the client follows redirects itself (the transport never does), with loop detection and a
  same-origin policy. `X-Inertia-Location` to another origin becomes an `InertiaEvent::External`. Nothing is
  opened automatically.
- **History**: in memory, or kept between launches with `client.persist_history(storage)` and restored with
  `InertiaApp::restore`. Going back restores the snapshot without a request. `clearHistory` empties it
  (on disk too). `encryptHistory` pages are only written to an encrypted storage (`EncryptedFile`).
- **Features**: `reqwest` (HTTP transport) and `websocket` (realtime connector) are on by default; `gpui`
  adds the adapter, `keyring` the OS secure storage for persisted cookies and history. Without the defaults, bring your own `Transport` and `Connector`.
- **Polling** pauses while the window is inactive (the native counterpart of a background tab), unless
  `keep_alive()` is set.

## Kitchen sink

The kitchen sink is a desktop app that shows every feature: CRUD with validation, deferred, once and live
props, infinite scroll, prefetching, polling, uploads with the native file dialog, sessions and logout. It
embeds its demo backend, so it runs on its own.

**Download it** from the [releases](https://github.com/YannBirba/inertia-gpui/releases) (Linux x86_64, macOS
Apple silicon, Windows x86_64), or run it from source:

```sh
cargo run -p inertia-gpui-demo-desktop --ignore-rust-version
```

- Linux needs `libxkbcommon`, `libxkbcommon-x11`, `fontconfig` and a Vulkan driver.
- The binaries aren't signed: on macOS, right-click → *Open* the first time (or
  `xattr -d com.apple.quarantine inertia-gpui-kitchen-sink`). On Windows, SmartScreen asks for confirmation.

Log in, open *Live*, and ship the order from a second copy of the app: the first window updates by itself.

## Example and tests

`examples/laravel-rust-desktop/` contains:

- `backend/`: a demo Inertia server (`inertia-laravel-rust` + Axum) with the scenarios of RFC §14.2 (CRUD,
  validation, deferred, once, shared and live props, infinite scroll, login/logout, uploads, external redirect,
  CSRF). It also serves a small Pusher-compatible WebSocket endpoint standing in for Reverb.
- `desktop/`: the kitchen sink, a GPUI client for it. Set `INERTIA_BACKEND_URL` to point it at a backend
  running elsewhere (`cargo run -p inertia-gpui-demo-backend --ignore-rust-version` serves
  `http://127.0.0.1:8000`).

| Command | What it runs |
|---|---|
| `cargo test` | Unit and protocol tests (scripted HTTP, no server, no GPUI) |
| `cargo test --features gpui` | Also GPUI integration tests (`gpui::test`, scripted HTTP) |
| `cargo test --workspace --all-features --ignore-rust-version` | Also contract tests against the real server (HTTP and WebSocket), and end-to-end tests of the desktop example |

`inertia-laravel-rust` declares `rust-version = 1.99` but builds with older toolchains, hence
`--ignore-rust-version` for the example crates. The library itself has no such requirement.

On Linux, GPUI needs `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libfontconfig-dev` and `libvulkan1` (or
`mesa-vulkan-drivers`). This repository patches GPUI 0.2.2's `xattr` dependency
([`vendor/xattr`](vendor/xattr)), which no longer builds with recent `libc` releases. The patch only applies
when building this repository. Applications depending on `gpui` 0.2.2 may need the same patch.

## License

MIT
