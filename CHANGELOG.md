# Changelog

## 0.3.1

No API change.

- RFC-001 is now written in English, with BCP 14 (RFC 2119) requirement keywords.
- README: crates.io and docs.rs badges.
- CI: the Laravel tests also run against Laravel for Rust's Reverb server; release tags publish to
  crates.io.

## 0.3.0

First release on crates.io.

- **Presence channels**: `RealtimeEvent::Presence` with `PresenceChange::Here`/`Joining`/`Leaving`;
  `Realtime::join`/`leave` for channels the app follows on top of the live props.
- **Client events**: `Realtime::whisper` (Echo's `whisper`) on private and presence channels; received
  ones are `BroadcastEvent`s with `is_client_event()` and the sender's `user_id`.
- **Encrypted channels**: `private-encrypted-` payloads decrypted with the shared secret from
  `/broadcasting/auth` (XSalsa20-Poly1305); events that can't be decrypted are dropped.
- **History persistence**: `Client::persist_history` and `InertiaApp::restore`. `encryptHistory` pages are
  only written to an encrypted storage.
- `CookieStorage` is renamed `Storage`, with `is_encrypted`.
- **Security**: `Client::prefetch` refuses other origins; page paths starting with `//` are normalized;
  `ReqwestTransport` refuses responses above 32 MiB (`max_response_size`); `#![forbid(unsafe_code)]`.
  See [docs/SECURITY-AUDIT.md](docs/SECURITY-AUDIT.md).
- `RealtimeEvent`, `BroadcastEvent` and the other public types that may grow are `#[non_exhaustive]`.
- Minimum Rust version: 1.88.

## 0.2.0

- **Optimistic updates**: `VisitOptions::optimistic`, rolled back on failure or cancellation.
- **Big integers**: `preserveBigIntegers` markers become numbers; `protocol::big_integer` beyond 64 bits.
- **Persisted cookies**: `CookieJar::persist_to` with `EncryptedFile` (AES-256-GCM), the key in the OS
  keyring (feature `keyring`).

## 0.1.0

The Inertia v3 protocol and the GPUI adapter: visits, redirects, versioning, partial reloads, merge props,
deferred and once props, forms and validation errors, uploads, flash data, prefetching, polling, infinite
scroll, live props over Reverb, history with back/forward and remembered state. A kitchen sink example with
downloadable binaries.
