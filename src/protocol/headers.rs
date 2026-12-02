//! The HTTP headers of the Inertia protocol.
//!
//! The names match the server implementation (`inertia-laravel-rust`,
//! `src/header.rs`) and the official JavaScript client. They are lowercase,
//! since HTTP header names are case-insensitive.

/// Marks a request as an Inertia visit, and a response as an Inertia page.
pub const INERTIA: &str = "x-inertia";
/// The asset version the client is running, or the server's current version.
pub const VERSION: &str = "x-inertia-version";
/// The URL the client should perform a full visit to (`409 Conflict`).
pub const LOCATION: &str = "x-inertia-location";
/// The URL, fragment included, the client should visit after a redirect (`409 Conflict`).
pub const REDIRECT: &str = "x-inertia-redirect";
/// The component a partial reload is for.
pub const PARTIAL_COMPONENT: &str = "x-inertia-partial-component";
/// The comma-separated props a partial reload should include.
pub const PARTIAL_DATA: &str = "x-inertia-partial-data";
/// The comma-separated props a partial reload should exclude.
pub const PARTIAL_EXCEPT: &str = "x-inertia-partial-except";
/// The comma-separated props whose merge state should be reset.
pub const RESET: &str = "x-inertia-reset";
/// The error bag validation errors should be scoped to.
pub const ERROR_BAG: &str = "x-inertia-error-bag";
/// Whether an infinite scroll request wants to `append` or `prepend` its page.
pub const INFINITE_SCROLL_MERGE_INTENT: &str = "x-inertia-infinite-scroll-merge-intent";
/// The comma-separated once props the client already has.
pub const EXCEPT_ONCE_PROPS: &str = "x-inertia-except-once-props";
/// Set to `prefetch` when the client is prefetching a page.
pub const PURPOSE: &str = "purpose";

/// Sent by the JavaScript client on every visit; some backends use it to
/// detect XHR requests.
pub const X_REQUESTED_WITH: &str = "x-requested-with";
/// The cookie Laravel-style backends store the CSRF token in.
pub const XSRF_COOKIE: &str = "XSRF-TOKEN";
/// The header the CSRF token from [`XSRF_COOKIE`] is sent back in.
pub const XSRF_HEADER: &str = "x-xsrf-token";
