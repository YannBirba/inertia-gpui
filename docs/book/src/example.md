# The kitchen sink

The kitchen sink is a desktop app that shows every feature. It embeds its demo backend, so it runs on its
own. **Download it** from the [releases](https://github.com/YannBirba/inertia-gpui/releases) (Linux x86_64,
macOS Apple silicon, Windows x86_64), or run it from source:

```sh
cargo run -p inertia-gpui-demo-desktop --ignore-rust-version
```

Linux needs `libxkbcommon`, `libxkbcommon-x11`, `fontconfig` and a Vulkan driver. The binaries aren't
signed: on macOS, right-click → *Open* the first time; on Windows, confirm the SmartScreen prompt.

## The source

[`examples/laravel-rust-desktop`](https://github.com/YannBirba/inertia-gpui/tree/main/examples/laravel-rust-desktop)
has two parts:

- `backend/`: an Inertia server on [`inertia-laravel-rust`](https://github.com/inertiajs/inertia-laravel-rust)
  and Axum. It covers users CRUD with validation, deferred, shared and live props, login and logout,
  uploads, an external redirect, Laravel-style CSRF, and a small Pusher-compatible WebSocket endpoint
  standing in for Reverb.
- `desktop/`: the kitchen sink, the GPUI client for it. Unless `INERTIA_BACKEND_URL` is set, it starts the
  backend in the same process.

Things to try:

- **Users**: create a user with an empty name. The errors appear under the fields and the text stays.
- **Home**: a tour of the features. The users list is prefetched, so opening it is instant.
- **Dashboard**: the stats are deferred. They arrive after the page, then poll every 10 seconds. The plans
  are a once prop.
- **Feed**: infinite scroll. Each page is merged into the same view.
- **Log in**, then **Live**: run a second copy of the app and ship the order from there. The first window
  updates by itself.
- **Documents**: upload files with the system dialog.
- **Back**: pages come back from the history without a request.

`INERTIA_BACKEND_URL` points the app at another backend (`cargo run -p inertia-gpui-demo-backend
--ignore-rust-version` serves `http://127.0.0.1:8000`). `INERTIA_REVERB_URL` and `INERTIA_REVERB_KEY`
point it at a real Reverb.
