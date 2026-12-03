# Security audit

Review of inertia-gpui, December 2026, after the history persistence (PR #11). It covers the library, not
the demo backend (a test fixture).

## Threat model

The client trusts **its backend** (the base URL the app gives it) for content, as a browser trusts the site
it loads. It does not trust:

- **other origins**: anything a URL, a redirect or a page might point to;
- **the network**: TLS is always verified (rustls), plain HTTP to a non-local host logs a warning;
- **values echoed by the backend**: paths, URLs and props that may carry user input;
- **the local disk**: other users of the machine, backups, a stolen laptop;
- **the WebSocket server** beyond the channels the backend authorized.

## What was checked

| Area | Result |
|---|---|
| Requests to other origins | Visits, reloads, form submissions and plain requests (`Client::request`) refuse other origins (`VisitError::ForeignOrigin`) unless allowed in `RedirectPolicy`. **Fixed:** `Client::prefetch` didn't check its first URL and could send the app's headers (an `Authorization`, say) to any host; the check now sits in the request loop itself, so every path goes through it |
| Redirects | Followed by the client, never the transport: same-origin policy at each hop, loop detection, hop limit, mutations become `GET` after `303`/`302`. `X-Inertia-Location` to another origin becomes `InertiaEvent::External` and nothing is opened |
| Page URLs | The page's URL is reduced to a path, the server's origin is dropped. **Fixed:** a path starting with `//` (`http://app//evil.test/x`, a path echoed by the backend) was kept and resolved as another host on the next reload; it's normalized to a single `/` |
| Cookies | `cookie_store` enforces `Domain`, `Path`, `Secure` and expiry: the session never reaches another host. Persisted: persistent cookies only, encrypted (see below) |
| CSRF | `X-XSRF-TOKEN` only on mutations to the backend's origin; `Referer` only to the same origin |
| Response size | **Fixed:** response bodies were read without limit. `ReqwestTransport` now refuses bodies above 32 MiB (`max_response_size`), by `Content-Length` and while streaming. WebSocket messages are capped by tungstenite (64 MiB per message, 16 MiB per frame) |
| Timeouts | 30 s per request (reqwest), reconnection with backoff for the WebSocket |
| Storage at rest | `EncryptedFile`: AES-256-GCM, a fresh 96-bit random nonce per write, authenticated (a damaged or foreign file fails to load, nothing is half-read), written atomically with `0600`. The key lives in the OS keyring (feature `keyring`) or with the app |
| History | `encryptHistory` pages only reach an encrypted storage; a plain storage is not trusted with them on load either. `clearHistory` and `clear_session` wipe the file |
| Realtime | Private, presence and encrypted channels are authorized through `/broadcasting/auth` with the session (same-origin `Client::request`). Encrypted channels: an event without a key, or that fails to decrypt (XSalsa20-Poly1305), is dropped, never passed on in clear. Nonce length checked; no panics on malformed frames |
| Parsing | Pages, frames and saved files are parsed with serde, without `unwrap` on input. Component names are only map keys, never paths or code |
| Logs | No cookies, tokens, bodies or props are logged. Visit URLs (with query strings) are logged at `debug` level |
| Unsafe code | None in the library, enforced with `#![forbid(unsafe_code)]` (`vendor/xattr` is GPUI's dependency, patched for a build issue only) |
| Dependencies | **Fixed:** `time` 0.3.45 (RUSTSEC-2026-0009, stack exhaustion) updated to 0.3.47 in the lockfile. `cargo audit` now runs in CI |

## Remaining notices

`cargo audit` reports no vulnerability. It still lists warnings, all in GPUI's dependency tree (or the
keyring's D-Bus stack), with no fixed version available from this crate's side:

- unmaintained: `async-std`, `instant`, `paste`, `pin-utils`, `proc-macro-error2`, `rustls-pemfile`,
  `rustybuzz`, `ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`;
- unsound: `git2` 0.20 (RUSTSEC-2026-0183/0184), a dependency of `gpui_util`; the affected functions
  (`Remote::list`, blame hunks) aren't used at runtime.

They go away as GPUI updates.

## Not covered

- The `keyring` backends themselves (no Secret Service in CI); they are the `keyring` crate's.
- Binary signing (macOS notarization, Windows code signing): the release binaries aren't signed yet.
- What the application does with props, links and `InertiaEvent::External`: opening a URL is its decision.
