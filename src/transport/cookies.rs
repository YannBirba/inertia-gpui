//! The application's cookie jar.
//!
//! A native client has no browser to keep the session cookie, so the client
//! keeps its own jar. It honours `Domain`, `Path`, `Secure`, `Max-Age` and
//! `Expires` (via `cookie_store`), so a `Secure` session cookie is never sent
//! over plain HTTP.
//!
//! The jar lives in memory unless a [`CookieStorage`] is attached with
//! [`CookieJar::persist_to`]: the session then survives a restart.

use std::io;
use std::sync::{Arc, Mutex};

use cookie_store::{CookieStore, RawCookie};
use percent_encoding::percent_decode_str;
use url::Url;

use super::storage::CookieStorage;

/// A thread-safe cookie jar, in memory or persisted.
#[derive(Default)]
pub struct CookieJar {
    store: Mutex<CookieStore>,
    persistence: Mutex<Option<Persistence>>,
}

struct Persistence {
    storage: Arc<dyn CookieStorage>,
    /// What was last saved, to skip writes when nothing changed.
    saved: Vec<u8>,
}

impl std::fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CookieJar")
            .field("persisted", &self.is_persisted())
            .finish_non_exhaustive()
    }
}

impl CookieJar {
    /// An empty jar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the jar in `storage` from now on: the cookies saved there are
    /// loaded (replacing the jar's), and the persistent cookies are saved
    /// again whenever they change. Session cookies (without `Expires` or
    /// `Max-Age`) stay in memory, like in a browser.
    ///
    /// When the saved jar can't be read (another key, a damaged file), the
    /// error is returned and the jar is still attached, empty: the next
    /// response overwrites the storage.
    pub fn persist_to(&self, storage: impl CookieStorage) -> io::Result<()> {
        let storage: Arc<dyn CookieStorage> = Arc::new(storage);
        let loaded = storage.load();

        let saved = match &loaded {
            Ok(Some(bytes)) => match cookie_store::serde::json::load(bytes.as_slice()) {
                Ok(store) => {
                    *self.lock() = store;
                    bytes.clone()
                }
                Err(error) => {
                    *self.lock() = CookieStore::default();
                    return self.attach(
                        storage,
                        Vec::new(),
                        Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("invalid saved cookie jar: {error}"),
                        )),
                    );
                }
            },
            Ok(None) | Err(_) => {
                *self.lock() = CookieStore::default();
                Vec::new()
            }
        };
        self.attach(storage, saved, loaded.map(drop))
    }

    fn attach(
        &self,
        storage: Arc<dyn CookieStorage>,
        saved: Vec<u8>,
        result: io::Result<()>,
    ) -> io::Result<()> {
        *self.persistence_lock() = Some(Persistence { storage, saved });
        result
    }

    /// Whether the jar is kept in a [`CookieStorage`].
    pub fn is_persisted(&self) -> bool {
        self.persistence_lock().is_some()
    }

    /// Store the `Set-Cookie` headers of a response to `url`.
    pub fn store<'a>(&self, url: &Url, set_cookie: impl Iterator<Item = &'a str>) {
        let mut cookies = set_cookie
            .filter_map(|header| RawCookie::parse(header.to_owned()).ok())
            .peekable();
        if cookies.peek().is_none() {
            return;
        }
        self.lock().store_response_cookies(cookies, url);
        self.save();
    }

    /// Save the persistent cookies, if a storage is attached and they changed.
    fn save(&self) {
        let mut persistence = self.persistence_lock();
        let Some(persistence) = persistence.as_mut() else {
            return;
        };
        let mut bytes = Vec::new();
        if let Err(error) = cookie_store::serde::json::save(&self.lock(), &mut bytes) {
            tracing::warn!(%error, "couldn't serialize the cookie jar");
            return;
        }
        if bytes == persistence.saved {
            return;
        }
        match persistence.storage.save(&bytes) {
            Ok(()) => persistence.saved = bytes,
            Err(error) => tracing::warn!(%error, "couldn't save the cookie jar"),
        }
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

    /// Forget every cookie (logout, account switch), in the storage too.
    pub fn clear(&self) {
        self.lock().clear();
        self.save();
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

    fn persistence_lock(&self) -> std::sync::MutexGuard<'_, Option<Persistence>> {
        self.persistence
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

    /// A storage in memory that counts its writes.
    #[derive(Clone, Default)]
    struct Memory {
        saved: Arc<Mutex<Option<Vec<u8>>>>,
        writes: Arc<Mutex<usize>>,
    }

    impl CookieStorage for Memory {
        fn load(&self) -> io::Result<Option<Vec<u8>>> {
            Ok(self.saved.lock().unwrap().clone())
        }

        fn save(&self, jar: &[u8]) -> io::Result<()> {
            *self.saved.lock().unwrap() = Some(jar.to_vec());
            *self.writes.lock().unwrap() += 1;
            Ok(())
        }
    }

    impl Memory {
        fn writes(&self) -> usize {
            *self.writes.lock().unwrap()
        }
    }

    #[test]
    fn persistent_cookies_survive_a_restart() {
        let memory = Memory::default();
        let url = Url::parse("https://app.test/").unwrap();

        let jar = CookieJar::new();
        jar.persist_to(memory.clone()).unwrap();
        jar.store(
            &url,
            [
                "laravel_session=abc; Max-Age=7200; Path=/; Secure; HttpOnly",
                "remember_web=xyz; Expires=Wed, 01 Jan 2120 00:00:00 GMT; Path=/",
                "flash=once; Path=/",
            ]
            .into_iter(),
        );
        assert_eq!(memory.writes(), 1);

        // Another launch.
        let jar = CookieJar::new();
        jar.persist_to(memory.clone()).unwrap();
        assert_eq!(jar.get(&url, "laravel_session").as_deref(), Some("abc"));
        assert_eq!(jar.get(&url, "remember_web").as_deref(), Some("xyz"));
        // Session cookies stay in memory, like in a browser.
        assert_eq!(jar.get(&url, "flash"), None);
    }

    #[test]
    fn unchanged_jars_are_not_written_again_and_clearing_wipes_the_storage() {
        let memory = Memory::default();
        let url = Url::parse("https://app.test/").unwrap();
        let jar = CookieJar::new();
        jar.persist_to(memory.clone()).unwrap();

        jar.store(&url, ["session=abc; Max-Age=7200"].into_iter());
        jar.store(&url, ["session=abc; Max-Age=7200"].into_iter());
        // Only a session cookie changed: nothing to save.
        jar.store(&url, ["flash=once"].into_iter());
        jar.store(&url, std::iter::empty());
        assert_eq!(memory.writes(), 1);

        jar.clear();
        assert_eq!(memory.writes(), 2);
        let jar = CookieJar::new();
        jar.persist_to(memory).unwrap();
        assert!(jar.is_empty());
    }

    #[test]
    fn an_unreadable_storage_starts_empty_and_is_overwritten() {
        let memory = Memory::default();
        *memory.saved.lock().unwrap() = Some(b"not json".to_vec());
        let url = Url::parse("https://app.test/").unwrap();

        let jar = CookieJar::new();
        jar.store(&url, ["old=1; Max-Age=60"].into_iter());
        let error = jar.persist_to(memory.clone()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(jar.is_persisted());
        assert!(jar.is_empty());

        jar.store(&url, ["session=abc; Max-Age=7200"].into_iter());
        let jar = CookieJar::new();
        jar.persist_to(memory).unwrap();
        assert_eq!(jar.get(&url, "session").as_deref(), Some("abc"));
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
