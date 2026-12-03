# Implementation status

Status of the RFC-001 plan ([RFC-001.md](RFC-001.md)). ✅ done and tested · 🟡 partial · ⏳ not started.

"Contract" means tested against the real `inertia-laravel-rust` server over HTTP
(`examples/laravel-rust-desktop/backend/tests/contract.rs`). "GPUI" means tested with GPUI's own harness.

## Phase 0 — Technical validation ✅

| Item | Status | Notes |
|---|---|---|
| Demo backend | ✅ | `examples/laravel-rust-desktop/backend` (inertia-laravel-rust + Axum) |
| Route returning an Inertia page | ✅ | Contract |
| JSON response with `X-Inertia` | ✅ | The first visit is an Inertia visit too |
| Required headers identified | ✅ | `X-Inertia`, `X-Inertia-Version`, plus `Referer` for "back" redirects (see below) |
| Sessions and CSRF | ✅ | Cookie jar + `XSRF-TOKEN` → `X-XSRF-TOKEN`. Checked against Laravel 13's own session and CSRF middleware (`tests/laravel.rs`). The demo backend's CSRF middleware is a Laravel-style stand-in (`inertia-laravel-rust` ships none); Laravel for Rust's hasn't been checked |
| Minimal GPUI app | ✅ | `examples/laravel-rust-desktop/desktop` |
| Page received and deserialized | ✅ | |

## Phase 1 — Protocol and transport ✅

| Item | Status | Notes |
|---|---|---|
| Page object v3 | ✅ | All server fields, optional fields tolerated |
| Headers | ✅ | Every header of `header.rs`, names identical |
| Async HTTP transport | ✅ | `Transport` trait; `ReqwestTransport` on its own Tokio runtime, executor-agnostic futures |
| Cookies | ✅ | `Secure`/`Domain`/`Path`/expiry honoured. In memory, or persisted with `CookieJar::persist_to`: persistent cookies only, `EncryptedFile` (AES-256-GCM, atomic, `0600`) with its key in the OS secure storage (feature `keyring`); unit + contract. The keyring itself is untested here (no Secret Service in CI) |
| HTTP methods | ✅ | GET (query string), POST/PUT/PATCH/DELETE (JSON or multipart) |
| Redirects | ✅ | Followed by the client: 301/302/303/307/308, loops, max hops, same origin |
| `409` + `X-Inertia-Location` / `X-Inertia-Redirect` | ✅ | Same origin → fresh visit; other origin → `External` |
| Network errors | ✅ | Structured `VisitError` |
| Versioning | ✅ | `Adopt` (default) or `Strict` |

## Phase 2 — Pages and GPUI navigation ✅

| Item | Status | Notes |
|---|---|---|
| Page registry | ✅ | Names are only map keys, never paths or code |
| Mount / update / replace | ✅ | GPUI; a component change replaces the view, the same component updates it |
| History, back, forward | ✅ | Snapshot restored without a request. In memory, or persisted with `Client::persist_history` |
| Unknown pages | ✅ | `Status::Failed` + `InertiaEvent::UnknownComponent` |
| Never blocking the UI thread | ✅ | Network on transport threads; results applied on GPUI's executor if the entity still exists |
| Stale responses | ✅ | A new navigation cancels the previous one; late background responses are discarded |

## Phase 3 — Props and forms ✅

| Item | Status | Notes |
|---|---|---|
| Shared props | ✅ | Contract |
| Partial reloads (`only`, `except`, `reset`) | ✅ | Contract |
| Merge / prepend / deep merge / match on | ✅ | Ported from the JavaScript client, unit-tested |
| Deferred props | ✅ | Loaded per group after mounting; contract + GPUI |
| Form submissions, validation errors, error bags | ✅ | Contract + GPUI + example end-to-end test |
| Flash data | ✅ | `InertiaEvent::Flash`; not kept in history |
| Multipart uploads | ✅ | Several files, progress callback; contract |

## Phase 4 — Advanced features 🟡

| Item | Status | Notes |
|---|---|---|
| Once props | ✅ | `X-Inertia-Except-Once-Props` + restore with expiry |
| Prefetching | ✅ | `Client::prefetch` / `Navigator::prefetch`, TTL cache, `Purpose: prefetch`, flushed by mutations |
| Polling | ✅ | `Poll`, pauses in inactive windows |
| Infinite scroll | ✅ | `Client::load_scroll_page` / `Navigator::load_scroll_page`, merge intent header, URL kept; contract + GPUI + end-to-end. No list widget: that's up to the app |
| Optimistic updates | ✅ | `VisitOptions::optimistic`: shown at once, dropped when the visit ends (server props on success, rollback on failure, cancellation or a dropped task), stacked, re-applied over pages arriving meanwhile, never in the history; protocol + GPUI + end-to-end |
| Live props | ✅ | Pusher protocol (Reverb), `/broadcasting/auth` with the session, reconnection, throttled reloads; contract tests over a real WebSocket + GPUI + end-to-end. Presence members (`Here`/`Joining`/`Leaving`) and `private-encrypted-` channels (shared secret, XSalsa20-Poly1305); channels joined by the app on top of the live props; client events (`Realtime::whisper`) |
| History encryption | ✅ | `Client::persist_history` + `InertiaApp::restore`: `encryptHistory` pages only go to an encrypted storage (`EncryptedFile`, key in the OS keyring) and are dropped from plain ones, on save and on load; `clearHistory` and `clear_session` wipe the file; protocol + GPUI |
| Big integers | ✅ | With `preserveBigIntegers`, `{"$bigint": ...}` markers in props and flash become numbers when the page is parsed; beyond 64 bits they stay markers, read with `protocol::big_integer`; unit + contract |

## Phase 5 — Stabilization 🟡

| Item | Status |
|---|---|
| Server compatibility tests | ✅ 19 contract tests (HTTP and WebSocket) |
| GPUI tests | ✅ 13 tests + 3 end-to-end tests of the kitchen sink |
| Concurrency / cancellation tests | ✅ protocol and GPUI (late responses, released entities) |
| Logout tests | ✅ contract (`clearHistory`, session) |
| Security tests | ✅ other origins (visits, prefetch, redirects), `Secure` cookies, CSRF scoped to the backend's origin, page URLs, response size, encrypted storage. Audit: [SECURITY-AUDIT.md](SECURITY-AUDIT.md); `cargo audit` in CI |
| Public docs | ✅ Guide (mdBook) + API reference on GitHub Pages (`docs/book`, `.github/workflows/pages.yml`) |
| Full example | ✅ The kitchen sink (`examples/laravel-rust-desktop`), with the backend embedded |
| Downloadable binaries | 🟡 `.github/workflows/release.yml` builds Linux, macOS and Windows on `v*` tags. Not signed |
| crates.io release | 🟡 Ready: `cargo publish --dry-run` passes (0.3.0, 48 files), LICENSE, CHANGELOG, MSRV 1.88 checked in CI, public enums `#[non_exhaustive]`. docs.rs builds without `gpui` (the `xattr` issue below); the full API is on Pages. Publishing needs the owner's crates.io token |

## Next

- **Signed binaries** (macOS notarization, Windows code signing) for the kitchen sink.

## Known limitations

- **Real Laravel**: `tests/laravel.rs` (ignored by default, needs the app running) passed against Laravel 13
  with the official `inertia-laravel` 3.8 and Laravel Reverb: shared and deferred props, big integers,
  validation errors, flash, `encryptHistory`, `clearHistory`, the auth redirect, live props from the
  server's own `liveProps` metadata, public, private, presence and `private-encrypted-` channels
  (ciphertext on the wire, decrypted by the client), and client events. It runs in CI (`laravel` job,
  `tests/laravel-app/setup.sh`), against Laravel Reverb (PHP) and again against Laravel for Rust's own
  Reverb server (`laravel-rust-reverb`, `tests/laravel-app/rust-reverb.sh`). The demo backend's
  WebSocket server is still a stand-in (it's embedded in the app; `laravel-rust-reverb` only
  ships as a console command).
- **GPUI 0.2.2 on recent Linux**: its `xattr` 0.2.3 dependency no longer builds with recent `libc`; this
  repository patches it (`vendor/xattr`).
- **Rendering not checked visually**: the container used for development can't show GPUI frames. Under Xvfb
  with Mesa's lavapipe (software Vulkan), GPUI loads the driver, maps its 900×640 window (32-bit ARGB visual)
  and renders, but captures of the window and of the screen are uniformly black, even with Mesa's software
  presentation forced (`MESA_VK_WSI_DEBUG=sw`). The example is verified through GPUI's test harness against
  the real backend, and the release binaries build on Linux, macOS and Windows, but nobody has looked at
  them here: try a release binary on a desktop