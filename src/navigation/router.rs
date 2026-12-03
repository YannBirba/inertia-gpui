//! The Inertia client: visits, page state, history.
//!
//! [`Client`] owns the current page and the history behind a mutex, and
//! returns `Send + 'static` futures that don't borrow it, so they can run
//! on any executor (GPUI's foreground executor in the adapter). It never
//! touches GPUI types.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::future::{AbortHandle, Abortable};
use url::Url;

use super::history::History;
use super::visit::{
    OptimisticFn, PageUpdate, ScrollMergeIntent, VisitError, VisitOptions, VisitOutcome,
};
use crate::forms::Errors;
use crate::props::deferred;
use crate::props::merge::{self, MergeContext};
use crate::protocol::{Classified, Page, classify, headers};
use crate::transport::uploads::{FormData, data_into_query, json_body};
use crate::transport::{
    Body, CookieJar, HttpRequest, Method, ProgressFn, RedirectPolicy, Storage, Transport,
};

/// What to do when the server runs another asset version than the client.
///
/// A browser reloads to pick up new assets. A native build can't, so the
/// choice is the application's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionPolicy {
    /// Adopt the server's version and redo the visit (the default).
    #[default]
    Adopt,
    /// Fail with [`VisitError::VersionMismatch`], for builds that must
    /// match their backend exactly.
    Strict,
}

/// Client configuration.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// The backend's base URL; relative visit URLs resolve against it.
    pub base_url: Url,
    /// The version to announce before the server sent one. With `None` the
    /// first visit learns it from the server (one extra round trip).
    pub version: Option<String>,
    /// What to do on a version mismatch.
    pub version_policy: VersionPolicy,
    /// How redirects are followed.
    pub redirects: RedirectPolicy,
    /// The cookie holding the CSRF token.
    pub xsrf_cookie: String,
    /// The header the CSRF token is sent in, on mutations.
    pub xsrf_header: String,
    /// Headers sent with every visit.
    pub headers: Vec<(String, String)>,
    /// How long a prefetched page stays usable.
    pub prefetch_ttl: Duration,
}

impl ClientConfig {
    /// A configuration with defaults for the given backend.
    pub fn new(base_url: Url) -> Self {
        Self {
            base_url,
            version: None,
            version_policy: VersionPolicy::default(),
            redirects: RedirectPolicy::default(),
            xsrf_cookie: headers::XSRF_COOKIE.into(),
            xsrf_header: headers::XSRF_HEADER.into(),
            headers: Vec::new(),
            prefetch_ttl: Duration::from_secs(30),
        }
    }

    /// Parse the base URL.
    pub fn parse(base_url: &str) -> Result<Self, url::ParseError> {
        Ok(Self::new(Url::parse(base_url)?))
    }
}

/// A native Inertia client. Cheap to clone; clones share state.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.inner.config.base_url.as_str())
            .finish_non_exhaustive()
    }
}

struct Inner {
    config: ClientConfig,
    transport: Box<dyn Transport>,
    cookies: CookieJar,
    state: Mutex<State>,
    /// Where the history is kept between launches, if anywhere.
    history_storage: OnceLock<HistoryStorage>,
}

/// A storage for the history, with the last bytes written to it.
struct HistoryStorage {
    storage: Box<dyn Storage>,
    /// Serializes the saves, so the last state always wins.
    saved: Mutex<Vec<u8>>,
}

/// The format of a saved history.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedHistory {
    version: u32,
    history: History,
}

const SAVED_HISTORY_VERSION: u32 = 1;

#[derive(Default)]
struct State {
    page: Option<Page>,
    history: History,
    version: Option<String>,
    /// Bumped by each navigation; a navigation response whose id is stale is dropped.
    navigation: u64,
    in_flight: Option<AbortHandle>,
    prefetched: HashMap<String, (Page, Instant)>,
    /// Optimistic updates of visits in flight, oldest first. `page` stays
    /// the server's (confirmed) page; these are applied on top when it's read.
    optimistic: Vec<Optimistic>,
    next_optimistic: u64,
}

/// An optimistic update, applied to the page it was made on.
struct Optimistic {
    id: u64,
    component: String,
    url: String,
    update: OptimisticFn,
}

impl State {
    /// The page as shown: the confirmed page with the optimistic updates
    /// that apply to it.
    fn displayed(&self) -> Option<Page> {
        self.page.clone().map(|page| self.with_optimistic(page))
    }

    fn with_optimistic(&self, mut page: Page) -> Page {
        for pending in &self.optimistic {
            if pending.component != page.component
                || strip_fragment(&pending.url) != strip_fragment(&page.url)
            {
                continue;
            }
            if let serde_json::Value::Object(props) = (pending.update)(&page.props) {
                page.props.extend(props);
            }
        }
        page
    }

    fn drop_optimistic(&mut self, id: u64) {
        self.optimistic.retain(|pending| pending.id != id);
    }
}

/// Drops a visit's optimistic update when the visit ends, however it ends
/// (including a dropped future).
struct OptimisticGuard {
    inner: Arc<Inner>,
    id: Option<u64>,
}

impl Drop for OptimisticGuard {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            lock(&self.inner).drop_optimistic(id);
        }
    }
}

/// The page a visit started from, to detect stale background responses.
#[derive(Clone)]
struct Origin {
    component: Option<String>,
    url: Option<String>,
}

impl Client {
    /// A client with the given configuration and transport.
    pub fn new(config: ClientConfig, transport: impl Transport) -> Self {
        let version = config.version.clone();
        Self {
            inner: Arc::new(Inner {
                config,
                transport: Box::new(transport),
                cookies: CookieJar::new(),
                state: Mutex::new(State {
                    version,
                    ..State::default()
                }),
                history_storage: OnceLock::new(),
            }),
        }
    }

    /// A client for `base_url` over [`crate::transport::ReqwestTransport`].
    #[cfg(feature = "reqwest")]
    pub fn connect(base_url: &str) -> Result<Self, ClientError> {
        let config = ClientConfig::parse(base_url)
            .map_err(|_| ClientError::InvalidBaseUrl(base_url.into()))?;
        if config.base_url.scheme() == "http" && !is_loopback(&config.base_url) {
            tracing::warn!(url = %config.base_url, "connecting to a remote backend over plain HTTP");
        }
        let transport = crate::transport::ReqwestTransport::new()?;
        Ok(Self::new(config, transport))
    }

    /// The configuration.
    pub fn config(&self) -> &ClientConfig {
        &self.inner.config
    }

    /// The cookie jar.
    pub fn cookies(&self) -> &CookieJar {
        &self.inner.cookies
    }

    /// The current page, with the optimistic updates of visits in flight
    /// (see [`VisitOptions::optimistic`]).
    pub fn page(&self) -> Option<Page> {
        self.lock().displayed()
    }

    /// Read the current page without cloning it (unless optimistic updates
    /// are pending).
    pub fn with_page<R>(&self, read: impl FnOnce(Option<&Page>) -> R) -> R {
        let state = self.lock();
        if state.optimistic.is_empty() {
            read(state.page.as_ref())
        } else {
            let page = state.displayed();
            drop(state);
            read(page.as_ref())
        }
    }

    /// The current page as the server last sent it, without optimistic updates.
    pub fn confirmed_page(&self) -> Option<Page> {
        self.lock().page.clone()
    }

    /// Whether optimistic updates are waiting for their visits.
    pub fn has_optimistic_updates(&self) -> bool {
        !self.lock().optimistic.is_empty()
    }

    /// The version the client announces.
    pub fn version(&self) -> Option<String> {
        self.lock().version.clone()
    }

    /// A copy of the history.
    pub fn history(&self) -> History {
        self.lock().history.clone()
    }

    /// Whether there's a page to go back to.
    pub fn can_go_back(&self) -> bool {
        self.lock().history.can_go_back()
    }

    /// Whether there's a page to go forward to.
    pub fn can_go_forward(&self) -> bool {
        self.lock().history.can_go_forward()
    }

    /// Resolve a URL against the backend's base URL.
    pub fn resolve(&self, url: &str) -> Result<Url, VisitError> {
        self.inner
            .config
            .base_url
            .join(url)
            .map_err(|_| VisitError::InvalidUrl(url.to_owned()))
    }

    /// Visit a URL.
    ///
    /// A non-background visit cancels the previous one: its future resolves
    /// to [`VisitError::Cancelled`]. Dropping the future cancels the request.
    pub fn visit(
        &self,
        url: &str,
        options: VisitOptions,
    ) -> impl Future<Output = Result<VisitOutcome, VisitError>> + Send + use<> {
        let inner = self.inner.clone();
        let target = self.resolve(url);

        let (navigation, origin, abort, optimistic) = {
            let mut state = self.lock();
            let origin = Origin {
                component: state.page.as_ref().map(|page| page.component.clone()),
                url: state.page.as_ref().map(|page| page.url.clone()),
            };
            // Registered now, so the update shows before the first poll.
            let shown = state
                .page
                .as_ref()
                .map(|page| (page.component.clone(), page.url.clone()));
            let optimistic = match (&options.optimistic, shown) {
                (Some(update), Some((component, url))) => {
                    state.next_optimistic += 1;
                    let id = state.next_optimistic;
                    let pending = Optimistic {
                        id,
                        component,
                        url,
                        update: update.clone(),
                    };
                    state.optimistic.push(pending);
                    Some(id)
                }
                _ => None,
            };
            if options.is_async {
                (state.navigation, origin, None, optimistic)
            } else {
                state.navigation += 1;
                if let Some(previous) = state.in_flight.take() {
                    previous.abort();
                }
                let (handle, registration) = AbortHandle::new_pair();
                state.in_flight = Some(handle);
                (state.navigation, origin, Some(registration), optimistic)
            }
        };
        let guard = OptimisticGuard {
            inner: inner.clone(),
            id: optimistic,
        };

        async move {
            let _guard = guard;
            let target = target?;
            let run = run(inner, target, options, navigation, origin, optimistic);
            match abort {
                Some(registration) => Abortable::new(run, registration)
                    .await
                    .unwrap_or(Err(VisitError::Cancelled)),
                None => run.await,
            }
        }
    }

    /// Reload the current page in the background, typically with
    /// [`VisitOptions::only`] for a partial reload.
    pub fn reload(
        &self,
        options: VisitOptions,
    ) -> impl Future<Output = Result<VisitOutcome, VisitError>> + Send + use<> {
        let url = self.lock().page.as_ref().map(|page| page.url.clone());
        let options = VisitOptions {
            is_async: true,
            preserve_state: true,
            ..options
        };
        let visit = url.map(|url| self.visit(&url, options));

        async move {
            match visit {
                Some(visit) => visit.await,
                None => Err(VisitError::NoPage),
            }
        }
    }

    /// Load one deferred group (see [`PageUpdate::deferred`]).
    pub fn load_deferred(
        &self,
        props: Vec<String>,
    ) -> impl Future<Output = Result<VisitOutcome, VisitError>> + Send + use<> {
        self.reload(deferred::group_visit(props))
    }

    /// Load the next (or previous) page of an infinite scroll prop.
    pub fn load_scroll_page(
        &self,
        prop: &str,
        intent: ScrollMergeIntent,
    ) -> Option<impl Future<Output = Result<VisitOutcome, VisitError>> + Send + use<>> {
        let (url, page_name, page) = {
            let state = self.lock();
            let current = state.page.as_ref()?;
            let scroll = current.metadata.scroll_props.get(prop)?;
            let page = match intent {
                ScrollMergeIntent::Append => scroll.next_page.clone()?,
                ScrollMergeIntent::Prepend => scroll.previous_page.clone()?,
            };
            (current.url.clone(), scroll.page_name.clone(), page)
        };

        let mut data = serde_json::Map::new();
        data.insert(page_name, page);
        let options = VisitOptions {
            data,
            only: vec![prop.to_owned()],
            scroll_merge_intent: Some(intent),
            preserve_url: true,
            is_async: true,
            preserve_state: true,
            ..VisitOptions::default()
        };
        Some(self.visit(&url, options))
    }

    /// Prefetch a `GET` page, so a later visit to it is instant.
    pub fn prefetch(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<(), VisitError>> + Send + use<> {
        let inner = self.inner.clone();
        let target = self.resolve(url);

        async move {
            let target = target?;
            let options = VisitOptions {
                headers: vec![(headers::PURPOSE.into(), "prefetch".into())],
                is_async: true,
                ..VisitOptions::default()
            };
            let snapshot = snapshot(&inner);
            let (_, page, _, _) = match fetch(&inner, target.clone(), &options, &snapshot).await {
                Ok(fetched) => fetched,
                Err(Fetched::External(url)) => return Err(VisitError::ForeignOrigin(url)),
                Err(Fetched::Error(error)) => return Err(error),
            };
            let mut state = lock(&inner);
            state
                .prefetched
                .insert(cache_key(&target), (page, Instant::now()));
            Ok(())
        }
    }

    /// Restore the previous page from the history, without a request.
    pub fn back(&self) -> Option<PageUpdate> {
        self.move_in_history(History::back)
    }

    /// Restore the next page from the history, without a request.
    pub fn forward(&self) -> Option<PageUpdate> {
        self.move_in_history(History::forward)
    }

    fn move_in_history(
        &self,
        step: fn(&mut History) -> Option<&super::history::HistoryEntry>,
    ) -> Option<PageUpdate> {
        let mut state = self.lock();
        let previous_component = state.page.as_ref().map(|page| page.component.clone());
        let page = step(&mut state.history)?.page.clone();

        // Moving in the history is a navigation: in-flight visits are stale.
        state.navigation += 1;
        if let Some(handle) = state.in_flight.take() {
            handle.abort();
        }
        state.page = Some(page.clone());
        let page = state.with_optimistic(page);
        drop(state);
        save_history(&self.inner);

        Some(PageUpdate {
            component_changed: previous_component.as_deref() != Some(page.component.as_str()),
            errors: page.errors(),
            page,
            status: 200,
            preserve_state: false,
            flash: serde_json::Map::new(),
            deferred: Vec::new(),
            cleared_history: false,
        })
    }

    /// Remember view state on the current history entry.
    pub fn remember(&self, key: impl Into<String>, value: serde_json::Value) {
        if let Some(entry) = self.lock().history.current_mut() {
            entry.remembered.insert(key.into(), value);
        }
        save_history(&self.inner);
    }

    /// View state remembered on the current history entry.
    pub fn remembered(&self, key: &str) -> Option<serde_json::Value> {
        self.lock().history.current()?.remembered.get(key).cloned()
    }

    /// Cancel the in-flight navigation, if any.
    pub fn cancel(&self) {
        let mut state = self.lock();
        state.navigation += 1;
        if let Some(handle) = state.in_flight.take() {
            handle.abort();
        }
    }

    /// Forget everything tied to the session: cookies, page, history,
    /// prefetched pages. Use it when switching accounts or environments; after
    /// a logout visit, the server's redirect usually clears the history itself.
    pub fn clear_session(&self) {
        self.cancel();
        self.inner.cookies.clear();
        let mut state = self.lock();
        state.page = None;
        state.history.reset();
        state.prefetched.clear();
        state.optimistic.clear();
        drop(state);
        save_history(&self.inner);
    }

    /// Send a plain (non-Inertia) request to the backend, with the session's
    /// cookies and, on mutations, its CSRF token: broadcasting
    /// authorization, JSON endpoints, downloads...
    ///
    /// Only the backend's origin is allowed (the session must not leak);
    /// redirects are returned as-is.
    pub fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<Body>,
        extra_headers: Vec<(String, String)>,
    ) -> impl Future<Output = Result<crate::transport::HttpResponse, VisitError>> + Send + use<>
    {
        let inner = self.inner.clone();
        let target = self.resolve(url);

        async move {
            let url = target?;
            if url.origin() != inner.config.base_url.origin() {
                return Err(VisitError::ForeignOrigin(url));
            }

            let mut list: Vec<(String, String)> = inner.config.headers.clone();
            let mut set = |name: &str, value: String| {
                list.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
                list.push((name.to_owned(), value));
            };
            set("accept", "application/json".into());
            set(headers::X_REQUESTED_WITH, "XMLHttpRequest".into());
            for (name, value) in extra_headers {
                set(&name, value);
            }
            if method.is_mutation() {
                if let Some(token) = inner.cookies.get(&url, &inner.config.xsrf_cookie) {
                    set(&inner.config.xsrf_header, token);
                }
            }
            if let Some(cookie) = inner.cookies.header_for(&url) {
                set("cookie", cookie);
            }

            let request = HttpRequest {
                method,
                url: url.clone(),
                headers: list,
                body,
            };
            let response = inner.transport.send(request, None).await?;
            inner.cookies.store(&url, response.headers("set-cookie"));
            Ok(response)
        }
    }

    /// Keep the history in `storage` from now on, so it survives a restart
    /// the way a browser tab's does. Returns the saved page to show at
    /// launch, if the client has none yet; show it, then reload it to get
    /// fresh props.
    ///
    /// The history is saved after each change (visits, back and forward,
    /// remembered state, `clearHistory`, [`Client::clear_session`]). Pages
    /// marked `encryptHistory` are only saved to an encrypted storage
    /// ([`Storage::is_encrypted`], such as
    /// [`crate::transport::EncryptedFile`]); otherwise they are left out.
    ///
    /// When the saved history can't be read (another key, a damaged file,
    /// another format), the error is returned and the storage is still
    /// attached: the next change overwrites it. A history can only be
    /// persisted once per client.
    pub fn persist_history(&self, storage: impl Storage) -> io::Result<Option<PageUpdate>> {
        let storage = HistoryStorage {
            storage: Box::new(storage),
            saved: Mutex::new(Vec::new()),
        };
        let loaded = storage.storage.load();
        if self.inner.history_storage.set(storage).is_err() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the history is already persisted",
            ));
        }

        let bytes = match loaded? {
            Some(bytes) => bytes,
            None => {
                save_history(&self.inner);
                return Ok(None);
            }
        };
        let saved: SavedHistory = serde_json::from_slice(&bytes)
            .ok()
            .filter(|saved: &SavedHistory| {
                saved.version == SAVED_HISTORY_VERSION && saved.history.is_consistent()
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid saved history"))?;
        let storage = self.inner.history_storage.get().expect("just attached");
        let history = if storage.storage.is_encrypted() {
            saved.history
        } else {
            // Never trust a plain storage with encrypted pages.
            saved.history.without_encrypted_pages()
        };

        let mut state = self.lock();
        if state.page.is_some() {
            // The app already shows a page: it wins, and is saved below.
            drop(state);
            save_history(&self.inner);
            return Ok(None);
        }
        let Some(page) = history.current().map(|entry| entry.page.clone()) else {
            return Ok(None);
        };
        state.history = history;
        state.page = Some(page.clone());
        drop(state);
        *storage
            .saved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = bytes;

        Ok(Some(PageUpdate {
            component_changed: true,
            errors: page.errors(),
            page,
            status: 200,
            preserve_state: false,
            flash: serde_json::Map::new(),
            deferred: Vec::new(),
            cleared_history: false,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.inner)
    }
}

/// Write the history to its storage, if it's persisted and changed. The
/// state lock is only held to serialize it.
fn save_history(inner: &Inner) {
    let Some(storage) = inner.history_storage.get() else {
        return;
    };
    let mut saved = storage
        .saved
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let history = {
        let state = lock(inner);
        if storage.storage.is_encrypted() {
            state.history.clone()
        } else {
            state.history.without_encrypted_pages()
        }
    };
    let bytes = match serde_json::to_vec(&SavedHistory {
        version: SAVED_HISTORY_VERSION,
        history,
    }) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(%error, "couldn't serialize the history");
            return;
        }
    };
    if *saved == bytes {
        return;
    }
    match storage.storage.save(&bytes) {
        Ok(()) => *saved = bytes,
        Err(error) => tracing::warn!(%error, "couldn't save the history"),
    }
}

/// Why a client couldn't be created.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The base URL isn't valid.
    #[error("invalid base URL `{0}`")]
    InvalidBaseUrl(String),
    /// The transport couldn't start.
    #[error(transparent)]
    Transport(#[from] crate::transport::TransportError),
}

fn lock(inner: &Inner) -> MutexGuard<'_, State> {
    inner
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(feature = "reqwest")]
fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn cache_key(url: &Url) -> String {
    let mut url = url.clone();
    url.set_fragment(None);
    url.into()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// What the request headers depend on, read once at the start of a visit.
struct Snapshot {
    component: Option<String>,
    /// The current page's absolute URL, sent as `Referer`: servers redirect
    /// "back" to it after a failed validation, as browsers send it for free.
    referer: Option<Url>,
    version: Option<String>,
    once_props: Vec<String>,
}

fn snapshot(inner: &Inner) -> Snapshot {
    let state = lock(inner);
    Snapshot {
        component: state.page.as_ref().map(|page| page.component.clone()),
        referer: state
            .page
            .as_ref()
            .and_then(|page| inner.config.base_url.join(&page.url).ok())
            .map(|mut url| {
                url.set_fragment(None);
                url
            }),
        version: state.version.clone(),
        once_props: state
            .page
            .as_ref()
            .map(|page| merge::loaded_once_props(page, now_millis()))
            .unwrap_or_default(),
    }
}

async fn run(
    inner: Arc<Inner>,
    target: Url,
    options: VisitOptions,
    navigation: u64,
    origin: Origin,
    optimistic: Option<u64>,
) -> Result<VisitOutcome, VisitError> {
    if !inner
        .config
        .redirects
        .allows(&inner.config.base_url, &target)
    {
        return Err(VisitError::ForeignOrigin(target));
    }

    // A mutation may change any page: drop what was prefetched, like the
    // JavaScript client.
    if options.method.is_mutation() {
        lock(&inner).prefetched.clear();
    }

    // A fresh prefetched page answers a plain GET visit without a request.
    let prefetched =
        if options.method == Method::Get && options.data.is_empty() && !options.is_partial() {
            let mut state = lock(&inner);
            let key = cache_key(&target);
            match state.prefetched.remove(&key) {
                Some((page, at)) if at.elapsed() < inner.config.prefetch_ttl => Some(page),
                _ => None,
            }
        } else {
            None
        };

    let (status, page, options, requested) = match prefetched {
        Some(page) => (200, page, options, target),
        None => {
            let snapshot = snapshot(&inner);
            match fetch(&inner, target.clone(), &options, &snapshot).await {
                Ok((status, page, full_reload, final_url)) => {
                    let options = if full_reload {
                        full_visit(options)
                    } else {
                        options
                    };
                    (status, page, options, final_url)
                }
                Err(Fetched::External(url)) => return Ok(VisitOutcome::External(url)),
                Err(Fetched::Error(error)) => return Err(error),
            }
        }
    };

    let outcome = apply(
        &inner, page, status, &options, &requested, navigation, &origin, optimistic,
    );
    save_history(&inner);
    outcome
}

enum Fetched {
    External(Url),
    Error(VisitError),
}

impl<E: Into<VisitError>> From<E> for Fetched {
    fn from(error: E) -> Self {
        Fetched::Error(error.into())
    }
}

/// Visit options for a "full page load" (an `X-Inertia-Location` response).
fn full_visit(options: VisitOptions) -> VisitOptions {
    VisitOptions {
        method: Method::Get,
        headers: options.headers,
        replace: options.replace,
        ..VisitOptions::default()
    }
}

/// Send a visit and follow redirects until a page arrives. Returns the
/// status, the page, and whether a location visit turned it into a full visit.
async fn fetch(
    inner: &Inner,
    target: Url,
    options: &VisitOptions,
    snapshot: &Snapshot,
) -> Result<(u16, Page, bool, Url), Fetched> {
    let config = &inner.config;
    // Requests carry the app's headers and the visit's data: only the
    // backend's origin (and the allowed ones) receive them.
    if !config.redirects.allows(&config.base_url, &target) {
        return Err(Fetched::External(target));
    }
    let mut options = options.clone();
    let mut version = snapshot.version.clone();
    let mut url = target;
    let mut method = options.method;
    let mut body = encode(&mut url, &options);
    let mut chain = vec![(method, url.clone())];
    let mut adopted_version = false;
    let mut full_reload = false;

    loop {
        let request = build_request(
            inner,
            method,
            &url,
            &options,
            body.clone(),
            snapshot,
            version.as_deref(),
        );
        let progress: Option<ProgressFn> = options.progress.clone().filter(|_| body.is_some());
        tracing::debug!(method = %method, url = %url, "inertia visit");

        let response = inner.transport.send(request, progress).await?;
        inner.cookies.store(&url, response.headers("set-cookie"));

        match classify(response) {
            Classified::Page { status, page } => return Ok((status, *page, full_reload, url)),
            Classified::Redirect { status, location } => {
                let (next_method, next_url, keeps_body) =
                    config
                        .redirects
                        .next(&config.base_url, &chain, status, &location)?;
                method = next_method;
                url = next_url;
                if !keeps_body {
                    body = None;
                }
            }
            Classified::FragmentRedirect { url: location } => {
                let (_, next_url, _) =
                    config
                        .redirects
                        .next(&config.base_url, &chain, 303, &location)?;
                method = Method::Get;
                url = next_url;
                body = None;
            }
            Classified::Location {
                url: location,
                version: server,
            } => {
                let next = url
                    .join(&location)
                    .map_err(|_| VisitError::InvalidUrl(location.clone()))?;

                if let Some(server) = server.filter(|server| Some(server) != version.as_ref()) {
                    let client = version.clone().unwrap_or_default();
                    if config.version_policy == VersionPolicy::Strict || adopted_version {
                        return Err(VisitError::VersionMismatch { client, server }.into());
                    }
                    tracing::info!(client, server, "adopting the server's asset version");
                    adopted_version = true;
                    lock(inner).version = Some(server.clone());
                    version = Some(server);
                }

                if !config.redirects.allows(&config.base_url, &next) {
                    return Err(Fetched::External(next));
                }
                if chain.len() > config.redirects.max_redirects {
                    return Err(VisitError::Redirect(
                        crate::transport::redirects::RedirectError::TooMany(
                            config.redirects.max_redirects,
                        ),
                    )
                    .into());
                }

                // Natively, a "full page load" is a fresh, non-partial GET visit.
                options = full_visit(options);
                full_reload = true;
                method = Method::Get;
                url = next;
                body = None;
            }
            Classified::NonInertia { status, body } => {
                return Err(if status >= 400 {
                    VisitError::Http {
                        status,
                        body: String::from_utf8_lossy(&body).chars().take(2048).collect(),
                    }
                } else {
                    VisitError::NotInertia { status }
                }
                .into());
            }
            Classified::InvalidPage { error, .. } => {
                return Err(VisitError::InvalidPage(error.to_string()).into());
            }
        }

        chain.push((method, url.clone()));
    }
}

/// Encode the visit data: into the query string for `GET`, else as a body.
fn encode(url: &mut Url, options: &VisitOptions) -> Option<Body> {
    if options.method == Method::Get {
        if !options.data.is_empty() {
            data_into_query(url, &options.data);
        }
        return None;
    }

    if !options.files.is_empty() || options.force_form_data {
        let mut form = FormData::from_json(&options.data);
        for (key, file) in &options.files {
            form = form.file(key.clone(), file.clone());
        }
        Some(form.to_multipart())
    } else {
        Some(json_body(&options.data))
    }
}

fn build_request(
    inner: &Inner,
    method: Method,
    url: &Url,
    options: &VisitOptions,
    body: Option<Body>,
    snapshot: &Snapshot,
    version: Option<&str>,
) -> HttpRequest {
    let mut list: Vec<(String, String)> = inner.config.headers.clone();
    list.extend(options.headers.iter().cloned());

    let mut set = |name: &str, value: String| {
        list.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        list.push((name.to_owned(), value));
    };

    set("accept", "text/html, application/xhtml+xml".into());
    set(headers::X_REQUESTED_WITH, "XMLHttpRequest".into());
    set(headers::INERTIA, "true".into());

    if let Some(version) = version {
        set(headers::VERSION, version.to_owned());
    }
    if !snapshot.once_props.is_empty() {
        set(headers::EXCEPT_ONCE_PROPS, snapshot.once_props.join(","));
    }
    if options.is_partial() {
        if let Some(component) = &snapshot.component {
            set(headers::PARTIAL_COMPONENT, component.clone());
        }
    }
    let only: Vec<&str> = options
        .only
        .iter()
        .chain(&options.reset)
        .map(String::as_str)
        .collect();
    if !only.is_empty() {
        set(headers::PARTIAL_DATA, only.join(","));
    }
    if !options.except.is_empty() {
        set(headers::PARTIAL_EXCEPT, options.except.join(","));
    }
    if !options.reset.is_empty() {
        set(headers::RESET, options.reset.join(","));
    }
    if let Some(bag) = options.error_bag.as_ref().filter(|bag| !bag.is_empty()) {
        set(headers::ERROR_BAG, bag.clone());
    }
    if let Some(intent) = options.scroll_merge_intent {
        let intent = match intent {
            ScrollMergeIntent::Append => "append",
            ScrollMergeIntent::Prepend => "prepend",
        };
        set(headers::INFINITE_SCROLL_MERGE_INTENT, intent.into());
    }

    // The CSRF token only goes back to the backend that set it.
    if method.is_mutation() && url.origin() == inner.config.base_url.origin() {
        if let Some(token) = inner.cookies.get(url, &inner.config.xsrf_cookie) {
            set(&inner.config.xsrf_header, token);
        }
    }
    if let Some(referer) = snapshot
        .referer
        .as_ref()
        .filter(|referer| referer.origin() == url.origin())
    {
        set("referer", referer.to_string());
    }
    if let Some(cookie) = inner.cookies.header_for(url) {
        set("cookie", cookie);
    }

    HttpRequest {
        method,
        url: url.clone(),
        headers: list,
        body,
    }
}

/// Install a received page: merge props, update history, compute the outcome.
#[allow(clippy::too_many_arguments)]
fn apply(
    inner: &Inner,
    mut page: Page,
    status: u16,
    options: &VisitOptions,
    requested: &Url,
    navigation: u64,
    origin: &Origin,
    optimistic: Option<u64>,
) -> Result<VisitOutcome, VisitError> {
    let mut state = lock(inner);
    // The server answered: this visit's optimistic update is over, whatever
    // happens to the response.
    if let Some(id) = optimistic {
        state.drop_optimistic(id);
    }

    if options.is_async {
        if !should_set_page(origin, &page, state.page.as_ref()) {
            return Ok(VisitOutcome::Discarded);
        }
    } else if state.navigation != navigation {
        return Err(VisitError::Cancelled);
    }

    let ctx = MergeContext {
        only: &options.only,
        except: &options.except,
        reset: &options.reset,
        deferred_request: options.deferred_props,
        preserve_errors: options.preserve_errors,
    };

    if let Some(current) = &state.page {
        merge::merge_response(current, &mut page, &ctx);
    }

    page.url = match (&state.page, options.preserve_url) {
        (Some(current), true) => current.url.clone(),
        _ => page_url(&page, requested, &inner.config.base_url),
    };

    if let Some(version) = &page.version {
        state.version = Some(version.clone());
    }

    let component_changed = state
        .page
        .as_ref()
        .is_none_or(|current| current.component != page.component);
    let same_url = state
        .page
        .as_ref()
        .is_some_and(|current| strip_fragment(&current.url) == strip_fragment(&page.url));

    // The history keeps a snapshot without the one-time flash data.
    let mut snapshot = page.clone();
    snapshot.flash.clear();
    if options.replace || same_url {
        state.history.replace(snapshot);
    } else {
        state.history.push(snapshot);
    }
    if page.clear_history {
        state.history.clear();
    }

    let errors = scoped_errors(&page, options.error_bag.as_deref());
    let flash = if options.deferred_props {
        serde_json::Map::new()
    } else {
        page.flash.clone()
    };
    let deferred = if options.is_partial() {
        Vec::new()
    } else {
        deferred::pending_groups(&page)
    };

    if !options.is_async {
        state.in_flight = None;
    }
    state.prefetched.remove(&cache_key(requested));
    state.page = Some(page.clone());
    // Updates of other visits still in flight stay on top.
    let page = state.with_optimistic(page);

    let cleared_history = page.clear_history;
    Ok(VisitOutcome::Page(Box::new(PageUpdate {
        page,
        status,
        component_changed,
        preserve_state: options.preserve_state && !component_changed,
        errors,
        flash,
        deferred,
        cleared_history,
    })))
}

/// Whether a background response still applies (the JavaScript client's
/// `shouldSetPage`).
fn should_set_page(origin: &Origin, response: &Page, current: Option<&Page>) -> bool {
    if origin.component.as_deref() != Some(response.component.as_str()) {
        return true;
    }
    let Some(current) = current else { return true };
    if origin.component.as_deref() != Some(current.component.as_str()) {
        return false;
    }
    origin.url.as_deref().map(path_of) == Some(path_of(&current.url))
}

fn path_of(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

fn strip_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// The URL to record for a page: the server's, with the requested fragment
/// kept when the server didn't redirect elsewhere (or asked to keep it).
fn page_url(page: &Page, requested: &Url, base: &Url) -> String {
    let Ok(mut url) = requested.join(&page.url).or_else(|_| base.join(&page.url)) else {
        return page.url.clone();
    };

    let keep_fragment = page.preserve_fragment || {
        let mut without = requested.clone();
        without.set_fragment(None);
        url.fragment().is_none() && without == url
    };
    if keep_fragment && url.fragment().is_none() {
        url.set_fragment(requested.fragment());
    }

    // A path starting with `//` would later resolve as another host.
    let mut relative = format!("/{}", url.path().trim_start_matches('/'));
    if let Some(query) = url.query() {
        relative.push('?');
        relative.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        relative.push('#');
        relative.push_str(fragment);
    }
    relative
}

/// The validation errors for a visit: scoped to its error bag, if any.
fn scoped_errors(page: &Page, error_bag: Option<&str>) -> Errors {
    let Some(errors) = page.props.get("errors") else {
        return Errors::default();
    };
    match error_bag {
        Some(bag) => errors.get(bag).map(Errors::from_value).unwrap_or_default(),
        None => Errors::from_value(errors),
    }
}
