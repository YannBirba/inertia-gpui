# Security

A desktop client holds a session like a browser does, without the browser's protections. What the
client does about it:

## Cookies

The cookie jar honours `Secure`, `Domain`, `Path` and expiry. By default it lives in memory, so a restart
signs the user out. To keep the session between launches, attach a storage:

```rust,ignore
use inertia_gpui::transport::EncryptedFile;

// Feature `keyring`: the key lives in the Keychain, the Secret Service or the Credential Manager.
let storage = EncryptedFile::with_keyring(data_dir.join("cookies.bin"), "com.example.admin")?;
if let Err(error) = client.cookies().persist_to(storage) {
    tracing::warn!(%error, "starting signed out"); // another key, a damaged file
}
```

Like a browser, only persistent cookies are saved (those with `Expires` or `Max-Age`; Laravel's session
cookie has one, `SESSION_LIFETIME`), never expired ones, and the file is rewritten only when they change.
`EncryptedFile` encrypts the jar with AES-256-GCM, writes it atomically and, on Unix, readable by the user
only; the key never touches the disk, the way browsers protect their own cookies. Without the `keyring`
feature, `EncryptedFile::new(path, key)` takes a key the app keeps itself, and any `Storage` can
replace it.

`Client::clear_session` forgets cookies (in the storage too), page, history and prefetched pages
(switching accounts or environments).

## CSRF

The `XSRF-TOKEN` cookie goes back as `X-XSRF-TOKEN` on mutations, and only to the backend's origin.
The names are configurable in `ClientConfig`.

## Redirects

The transport never follows redirects; the client does, with loop detection, a maximum number of
hops, and a same-origin policy (`RedirectPolicy`). Mutations become `GET` after a `303` (and a `302`,
like browsers). An `X-Inertia-Location` to another origin becomes `InertiaEvent::External`, and nothing
is opened unless your application decides to. `Client::request` (plain backend requests, channel
authorization) refuses other origins, so the session never leaks.

## TLS

Certificates are always verified (rustls). The client warns when it connects to a non-local backend over
plain HTTP.

## Limits

Requests time out after 30 seconds. Responses larger than 32 MiB are refused
(`ReqwestTransport::max_response_size` changes it), so a misbehaving server can't exhaust the memory.

The full review, threat model included, is in
[SECURITY-AUDIT.md](https://github.com/YannBirba/inertia-gpui/blob/main/docs/SECURITY-AUDIT.md).

## History

By default the history lives in memory only. To keep it between launches, like a browser tab, attach a
`Storage`; the call returns the saved page to show at launch:

```rust
let storage = EncryptedFile::with_keyring(data_dir.join("history.bin"), "com.example.app")?;
match client.persist_history(storage) {
    Ok(Some(update)) => { app.restore(update, window, cx).detach(); } // shown, then reloaded
    _ => app.visit("/", VisitOptions::get(), window, cx),
}
```

Pages sent with `encryptHistory` are only written to an encrypted storage (`Storage::is_encrypted`,
true for `EncryptedFile`). A plain storage never receives them, and a plain storage that holds some
anyway isn't trusted with them on load. The history is rewritten after each change, so `clearHistory`
(typically after a logout) and `Client::clear_session` wipe it on disk too. A saved history that can't
be read (another key, a damaged file) is reported and replaced on the next visit.

The cookies and the history can share the keyring entry: use the same service name.

## Asset version

A browser reloads to pick up new assets when the server's version changes. A native build can't, so the
choice is yours: `VersionPolicy::Adopt` (the default) adopts the server's version and redoes the visit;
`VersionPolicy::Strict` fails with `VisitError::VersionMismatch`, for builds that must match their
backend exactly (to ask the user to update, for instance).
