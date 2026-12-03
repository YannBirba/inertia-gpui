# Getting started

## Requirements

- Rust 1.88 or later.
- On Linux, GPUI needs `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libfontconfig-dev` and a Vulkan driver
  (`libvulkan1` or `mesa-vulkan-drivers`).
- An Inertia v3 backend. Nothing changes on the server: the first visit is an Inertia visit too
  (`X-Inertia: true`), so the backend answers with JSON instead of HTML.

## Dependencies

```toml
[dependencies]
inertia-gpui = { version = "0.3", features = ["gpui"] }
gpui = "0.2.2"
serde_json = "1"
```

| Feature | Default | What it adds |
|---|---|---|
| `reqwest` | yes | The HTTP transport (reqwest + rustls, on its own Tokio runtime) |
| `websocket` | yes | The WebSocket connector for live props (tokio-tungstenite + rustls) |
| `gpui` | no | The GPUI adapter: `InertiaApp`, `PageRegistry`, `Navigator`, `Poll` |
| `keyring` | no | `EncryptedFile::with_keyring`: the key of the cookie and history files in the OS secure storage |

> **GPUI 0.2.2 on recent Linux**: its `xattr` 0.2.3 dependency no longer builds with recent `libc`
> releases (0.2.190 dropped `ENOATTR` on Linux). If you hit `cannot find value ENOATTR`, copy the repository's
> [`vendor/xattr`](https://github.com/YannBirba/inertia-gpui/tree/main/vendor/xattr) (a one-line fix) and
> add `[patch.crates-io] xattr = { path = "vendor/xattr" }` to your workspace. Pinning
> `libc` to 0.2.189 also works, unless another dependency needs a newer one.

## One view per component

Each Inertia component the backend renders gets a GPUI view implementing `InertiaPage`:

```rust,ignore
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

    // Partial reloads, deferred props and validation errors of the same component land here.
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

## The root view

Register the components and mount `InertiaApp`, the root view:

```rust,ignore
use gpui::{AppContext, Application};
use inertia_gpui::gpui::{InertiaApp, PageRegistry};
use inertia_gpui::{Client, VisitOptions};

fn main() {
    let client = Client::connect("http://127.0.0.1:8000").unwrap();

    Application::new().run(move |cx| {
        cx.open_window(Default::default(), |window, cx| {
            let registry = PageRegistry::new().register::<UsersIndex>("Users/Index");
            let app = cx.new(|_| {
                InertiaApp::new(client, registry).with_title(|page| Some(page.component.clone()))
            });
            app.update(cx, |app, cx| app.visit("/users", VisitOptions::get(), window, cx));
            app
        })
        .unwrap();
    });
}
```

That's a working application: `InertiaApp` runs the visit off the UI thread, mounts the view registered
for the component the server sent, and sets the window title.

Next: [pages and navigation](pages.md).
