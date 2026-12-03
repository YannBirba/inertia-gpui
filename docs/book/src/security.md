# Security

A desktop client holds a session like a browser does, without the browser's protections. What the
client does about it:

## Cookies

An in-memory cookie jar honours `Secure`, `Domain`, `Path` and expiry. Cookies aren't written to disk
yet: persisting them waits for OS secure storage (Keychain, libsecret, Credential Manager), so a restart
signs the user out. `Client::clear_session` forgets cookies, page, history and prefetched pages (switching
accounts or environments).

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

## History

History lives in memory and is never written to disk, so pages sent with `encryptHistory` don't leave
memory. `clearHistory` (typically after a logout) empties it.

## Asset version

A browser reloads to pick up new assets when the server's version changes. A native build can't, so the
choice is yours: `VersionPolicy::Adopt` (the default) adopts the server's version and redoes the visit;
`VersionPolicy::Strict` fails with `VisitError::VersionMismatch`, for builds that must match their
backend exactly (to ask the user to update, for instance).
