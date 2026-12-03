//! Visit options and outcomes.

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::forms::Errors;
use crate::protocol::Page;
use crate::transport::redirects::RedirectError;
use crate::transport::{FilePart, Method, ProgressFn, TransportError};

/// Which way an infinite scroll request merges its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollMergeIntent {
    /// Load the next page, appended.
    Append,
    /// Load the previous page, prepended.
    Prepend,
}

/// An optimistic update: from the current props, the props to show while
/// the visit is in flight. See [`VisitOptions::optimistic`].
pub type OptimisticFn = Arc<dyn Fn(&Map<String, Value>) -> Value + Send + Sync>;

/// How to perform a visit. Mirrors the JavaScript client's visit options
/// that make sense natively.
#[derive(Clone, Default)]
pub struct VisitOptions {
    /// The HTTP method.
    pub method: Method,
    /// The data: query string for `GET`, body otherwise.
    pub data: Map<String, Value>,
    /// Files, by flattened key (`avatar`, `photos[0]`). Their presence
    /// switches the body to `multipart/form-data`.
    pub files: Vec<(String, FilePart)>,
    /// Send `multipart/form-data` even without files.
    pub force_form_data: bool,
    /// Extra request headers.
    pub headers: Vec<(String, String)>,
    /// Partial reload: only these props.
    pub only: Vec<String>,
    /// Partial reload: all props except these.
    pub except: Vec<String>,
    /// Props whose merge state is reset (also requested).
    pub reset: Vec<String>,
    /// Scope validation errors to this bag.
    pub error_bag: Option<String>,
    /// Replace the current history entry instead of pushing one.
    pub replace: bool,
    /// Keep the current view (and its local state) when the component doesn't change.
    pub preserve_state: bool,
    /// Keep the current URL.
    pub preserve_url: bool,
    /// Keep the current validation errors if the response has none.
    pub preserve_errors: bool,
    /// A background visit (reloads, deferred props, polling): it doesn't
    /// cancel a navigation, and is discarded if the user navigated away.
    pub is_async: bool,
    /// Whether this visit loads deferred props.
    pub deferred_props: bool,
    /// Infinite scroll merge intent.
    pub scroll_merge_intent: Option<ScrollMergeIntent>,
    /// Upload progress callback.
    pub progress: Option<ProgressFn>,
    /// Props shown while the visit is in flight (see [`VisitOptions::optimistic`]).
    pub optimistic: Option<OptimisticFn>,
}

impl std::fmt::Debug for VisitOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisitOptions")
            .field("method", &self.method)
            .field("data", &self.data)
            .field("files", &self.files.len())
            .field("only", &self.only)
            .field("except", &self.except)
            .field("reset", &self.reset)
            .field("error_bag", &self.error_bag)
            .field("replace", &self.replace)
            .field("is_async", &self.is_async)
            .field("optimistic", &self.optimistic.is_some())
            .finish_non_exhaustive()
    }
}

impl VisitOptions {
    /// A `GET` visit.
    pub fn get() -> Self {
        Self::default()
    }

    /// A visit with the given method and data. Data that doesn't serialize
    /// to a JSON object is ignored.
    pub fn with_method(method: Method, data: impl Serialize) -> Self {
        Self {
            method,
            data: to_map(data),
            ..Self::default()
        }
    }

    /// A `POST` visit.
    pub fn post(data: impl Serialize) -> Self {
        Self::with_method(Method::Post, data)
    }

    /// A `PUT` visit.
    pub fn put(data: impl Serialize) -> Self {
        Self::with_method(Method::Put, data)
    }

    /// A `PATCH` visit.
    pub fn patch(data: impl Serialize) -> Self {
        Self::with_method(Method::Patch, data)
    }

    /// A `DELETE` visit.
    pub fn delete() -> Self {
        Self {
            method: Method::Delete,
            ..Self::default()
        }
    }

    /// Set the data.
    pub fn data(mut self, data: impl Serialize) -> Self {
        self.data = to_map(data);
        self
    }

    /// Only reload these props.
    pub fn only(mut self, props: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.only = props.into_iter().map(Into::into).collect();
        self
    }

    /// Reload all props but these.
    pub fn except(mut self, props: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.except = props.into_iter().map(Into::into).collect();
        self
    }

    /// Reset these merged props.
    pub fn reset(mut self, props: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.reset = props.into_iter().map(Into::into).collect();
        self
    }

    /// Add a file.
    pub fn file(mut self, key: impl Into<String>, file: FilePart) -> Self {
        self.files.push((key.into(), file));
        self
    }

    /// Add a header.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers
            .push((name.into().to_ascii_lowercase(), value.into()));
        self
    }

    /// Scope validation errors to a bag.
    pub fn error_bag(mut self, bag: impl Into<String>) -> Self {
        self.error_bag = Some(bag.into());
        self
    }

    /// Replace the current history entry.
    pub fn replace(mut self) -> Self {
        self.replace = true;
        self
    }

    /// Keep the current view's local state.
    pub fn preserve_state(mut self) -> Self {
        self.preserve_state = true;
        self
    }

    /// Keep the current URL.
    pub fn preserve_url(mut self) -> Self {
        self.preserve_url = true;
        self
    }

    /// Make this a background visit.
    pub fn background(mut self) -> Self {
        self.is_async = true;
        self
    }

    /// Report upload progress.
    pub fn on_progress(
        mut self,
        progress: impl Fn(crate::transport::Progress) + Send + Sync + 'static,
    ) -> Self {
        self.progress = Some(std::sync::Arc::new(progress));
        self
    }

    /// Update the page before the server answers, like the JavaScript
    /// client's `router.optimistic()`.
    ///
    /// `update` receives the current props and returns an object of props
    /// to replace (top-level keys; other props are kept):
    ///
    /// ```
    /// # use inertia_gpui::VisitOptions;
    /// # use serde_json::json;
    /// let options = VisitOptions::post(json!({ "title": "Write the docs" })).optimistic(|props| {
    ///     let mut todos = props["todos"].as_array().cloned().unwrap_or_default();
    ///     todos.push(json!({ "title": "Write the docs", "done": false }));
    ///     json!({ "todos": todos })
    /// });
    /// ```
    ///
    /// The client shows these props as soon as the visit starts
    /// ([`crate::Client::page`]); the history never records them. When
    /// the visit ends, they're dropped: on success the server's props
    /// replace them, and on failure (validation errors, an HTTP or network
    /// error, a cancellation) the page goes back to its confirmed props. A
    /// page that arrives in the meantime (a poll, a live prop) keeps the
    /// update on top, since `update` runs again on the new props: keep it
    /// a pure function of its input.
    ///
    /// The update only applies to the page the visit started from.
    pub fn optimistic(
        mut self,
        update: impl Fn(&Map<String, Value>) -> Value + Send + Sync + 'static,
    ) -> Self {
        self.optimistic = Some(Arc::new(update));
        self
    }

    /// Whether this is a partial reload.
    pub fn is_partial(&self) -> bool {
        !self.only.is_empty() || !self.except.is_empty() || !self.reset.is_empty()
    }
}

fn to_map(data: impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(data) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// A page the client installed.
#[derive(Debug, Clone)]
pub struct PageUpdate {
    /// The installed page, props merged.
    pub page: Page,
    /// The HTTP status of the final response (`4xx`/`5xx` for server error pages).
    pub status: u16,
    /// Whether the component changed, so the view must be replaced.
    pub component_changed: bool,
    /// Whether the view should keep its local state.
    pub preserve_state: bool,
    /// Validation errors, scoped to the visit's error bag.
    pub errors: Errors,
    /// Flash data for this visit (empty for deferred loads).
    pub flash: Map<String, Value>,
    /// Deferred groups to load now, as `(group, props)`.
    pub deferred: Vec<(String, Vec<String>)>,
    /// Whether the server asked to clear the history.
    pub cleared_history: bool,
}

impl PageUpdate {
    /// Whether the visit failed validation.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// How a visit ended.
#[derive(Debug, Clone)]
pub enum VisitOutcome {
    /// A page was installed.
    Page(Box<PageUpdate>),
    /// The server sent the client outside the application (`X-Inertia-Location`
    /// to another origin): open it with the system browser, if at all.
    External(url::Url),
    /// A background visit finished after the user navigated elsewhere; its
    /// response was dropped.
    Discarded,
}

impl VisitOutcome {
    /// The page update, if a page was installed.
    pub fn page(&self) -> Option<&PageUpdate> {
        match self {
            VisitOutcome::Page(update) => Some(update),
            _ => None,
        }
    }
}

/// Why a visit failed.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum VisitError {
    /// The visit was cancelled, or superseded by a newer navigation.
    #[error("the visit was cancelled")]
    Cancelled,
    /// The URL couldn't be resolved against the backend URL.
    #[error("invalid URL `{0}`")]
    InvalidUrl(String),
    /// The URL is outside the backend's origin.
    #[error("refusing to send an Inertia visit to another origin: {0}")]
    ForeignOrigin(url::Url),
    /// The request failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// A redirect couldn't be followed.
    #[error(transparent)]
    Redirect(#[from] RedirectError),
    /// The server answered with an error that isn't an Inertia page.
    #[error("the server responded with HTTP {status}")]
    Http {
        /// The status.
        status: u16,
        /// The body, for diagnostics.
        body: String,
    },
    /// The server answered successfully, but not with an Inertia page:
    /// usually a route that isn't handled by Inertia.
    #[error("the response to an Inertia visit was not an Inertia page (HTTP {status})")]
    NotInertia {
        /// The status.
        status: u16,
    },
    /// The page object couldn't be parsed.
    #[error("invalid page object: {0}")]
    InvalidPage(String),
    /// The server runs another version, and the client is configured to refuse it.
    #[error("the server version `{server}` doesn't match the client version `{client}`")]
    VersionMismatch {
        /// The client's version.
        client: String,
        /// The server's version.
        server: String,
    },
    /// There's no current page to reload.
    #[error("there is no current page")]
    NoPage,
}
