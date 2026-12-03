# The example application

[`examples/laravel-rust-desktop`](https://github.com/YannBirba/inertia-gpui/tree/main/examples/laravel-rust-desktop)
has two parts:

- `backend/`: an Inertia server on [`inertia-laravel-rust`](https://github.com/inertiajs/inertia-laravel-rust)
  and Axum. It covers users CRUD with validation, deferred, shared and live props, login and logout,
  uploads, an external redirect, Laravel-style CSRF, and a small Pusher-compatible WebSocket endpoint
  standing in for Reverb.
- `desktop/`: the GPUI client for it.

```sh
cargo run -p inertia-gpui-demo-backend --ignore-rust-version   # http://127.0.0.1:8000
cargo run -p inertia-gpui-demo-desktop
```

Things to try:

- **Users**: create a user with an empty name. The errors appear under the fields and the text stays.
- **Dashboard**: the stats are deferred. They arrive after the page, then poll every 10 seconds.
- **Log in**, then **Live**: run a second copy of the app and ship the order from there. The first window
  updates by itself.
- **Documents**: upload files with the system dialog.
- **Back**: pages come back from the history without a request.

`INERTIA_BACKEND_URL` points the app at another backend. `INERTIA_REVERB_URL` and `INERTIA_REVERB_KEY`
point it at a real Reverb.
