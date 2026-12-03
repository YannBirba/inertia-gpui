# Introduction

`inertia-gpui` is a native Rust client for the [Inertia.js](https://inertiajs.com) **v3** protocol, with an
adapter for [GPUI](https://www.gpui.rs), the UI framework of the Zed editor.

With Inertia, the backend does the routing, the controllers, the authentication, the validation and the
data, and answers each visit with a *page*: a component name and its props. A browser client renders that
page with React, Vue or Svelte. `inertia-gpui` renders it with **native GPUI views**: no browser, no WebView,
no HTML, no JavaScript.

```text
GPUI views  ◀──  inertia-gpui (registry · client · props merge · transport)  ◀── HTTP / WebSocket ──  Inertia backend
```

Your Laravel (or Laravel for Rust, Rails, Django, Adonis...) application stays as it is. The same routes
can serve the web app and the desktop app.

## What you get

- **The whole protocol**: page objects, partial reloads, deferred, merged, once and scroll props, the
  asset version, `409` locations, fragment redirects, flash data, history clearing.
- **The same merge rules as the official JavaScript client**, ported, so partial reloads behave the
  same natively.
- **Navigation without blocking the UI thread**: visits run on the transport's threads, stale responses
  are discarded, a new navigation cancels the previous one, back and forward restore pages without a request.
- **Forms**: values, submission state, server-side validation errors, error bags, multipart uploads with
  progress.
- **Live props** over WebSockets (Laravel Reverb, Pusher protocol), with channel authorization through
  your backend's session.
- **A session like a browser's**: cookie jar, Laravel-style CSRF token, redirects followed with a
  same-origin policy.

## Status

The library implements the RFC that designed it ([RFC-001](https://github.com/YannBirba/inertia-gpui/blob/main/docs/RFC-001.md)).
What's done and what isn't is tracked in [STATUS.md](https://github.com/YannBirba/inertia-gpui/blob/main/docs/STATUS.md).
It hasn't been released on crates.io yet.
