//! The application's cookie jar.
//!
//! A native client has no browser to keep the session cookie, so the client
//! keeps its own jar, in memory only. It honours `Domain`, `Path`, `Secure`,
//! `Max-Age` and `Expires` (via `cookie_store`), so a `Secure` session cookie
//! is never sent over plain HTTP.

use std::sync::Mutex;

use cookie_store::{CookieStore, RawCookie};
use percent_encoding::percent_decode_str;
use url::Url;

/// A thread-safe, in-memory cookie jar.
#[derive(Debug, Default)]
pub struct CookieJar {
    store: Mutex<CookieStore>,
}

impl CookieJar {
    /// An empty jar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Store the `Set-Cookie` headers of a response to `url`.
    pub fn store<'a>(&self, url: &Url, set_cookie: impl Iterator<Item = &'a str>) {
        let cookies = set_cookie.filter_map(|header| RawCookie::parse(header.to_owned()).ok());
        self.lock().store_response_cookies(cookies, url);
    }

    /// The `Cookie` header for a request to `url`, if any cookie applies.
    pub fn header_for(&self, url: &Url) -> Option<String> {
        let store = self.lock();
        let header = store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");

        (!header.is_empty()).then_some(header)
    }

    /// The value of a cookie that would be sent to `url`, percent-decoded.
    pub fn get(&self, url: &Url, name: &str) -> Option<String> {
        let store = self.lock();
        let value = store
            .get_request_values(url)
            .find(|(cookie, _)| *cookie == name)
            .map(|(_, value)| value.to_owned())?;

        Some(percent_decode_str(&value).decode_utf8_lossy().into_owned())
    }

    /// Forget every cookie (logout, account switch).
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Whether the jar holds no unexpired cookie.
    pub fn is_empty(&self) -> bool {
        self.lock().iter_unexpired().next().is_none()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CookieStore> {
        self.store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_sends_cookies() {
        let jar = CookieJar::new();
        let url = Url::parse("http://app.test/login").unwrap();

        jar.store(
            &url,
            ["session=abc; Path=/; HttpOnly", "XSRF-TOKEN=a%3Db; Path=/"].into_iter(),
        );

        // Cookie order isn't significant.
        let header = jar
            .header_for(&Url::parse("http://app.test/users").unwrap())
            .unwrap();
        let mut cookies: Vec<&str> = header.split("; ").collect();
        cookies.sort_unstable();
        assert_eq!(cookies, ["XSRF-TOKEN=a%3Db", "session=abc"]);
        assert_eq!(jar.get(&url, "XSRF-TOKEN").unwrap(), "a=b");
        assert_eq!(
            jar.header_for(&Url::parse("http://other.test/").unwrap()),
            None
        );
    }

    #[test]
    fn secure_cookies_stay_off_plain_http() {
        let jar = CookieJar::new();
        jar.store(
            &Url::parse("https://app.test/").unwrap(),
            ["session=abc; Secure"].into_iter(),
        );

        assert!(
            jar.header_for(&Url::parse("http://app.test/").unwrap())
                .is_none()
        );
        assert!(
            jar.header_for(&Url::parse("https://app.test/").unwrap())
                .is_some()
        );
    }

    #[test]
    fn clearing_forgets_everything() {
        let jar = CookieJar::new();
        let url = Url::parse("http://app.test/").unwrap();
        jar.store(&url, ["session=abc"].into_iter());
        jar.clear();

        assert!(jar.is_empty());
        assert!(jar.header_for(&url).is_none());
    }

    #[test]
    fn expired_cookies_are_removed() {
        let jar = CookieJar::new();
        let url = Url::parse("http://app.test/").unwrap();
        jar.store(&url, ["session=abc"].into_iter());
        jar.store(&url, ["session=; Max-Age=0"].into_iter());

        assert!(jar.header_for(&url).is_none());
    }
}
