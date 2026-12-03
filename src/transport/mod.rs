//! HTTP transport.
//!
//! The [`Transport`] trait is the only thing the client needs from an HTTP
//! stack: send one request, return one response, never follow redirects.
//! Cookies, CSRF, redirects and the protocol headers are handled by the
//! client on top of it, so every transport behaves the same.
//!
//! The returned futures are runtime-agnostic: [`ReqwestTransport`] runs
//! reqwest on its own Tokio runtime and hands the result back through a
//! channel, so GPUI's executor (or any other) can await it.

pub mod cookies;
pub mod redirects;
pub mod storage;
pub mod uploads;

#[cfg(feature = "reqwest")]
mod client;

use std::fmt;
use std::sync::Arc;

use futures::future::BoxFuture;
use url::Url;

#[cfg(feature = "reqwest")]
pub use client::{DEFAULT_MAX_RESPONSE_SIZE, ReqwestTransport};
pub use cookies::CookieJar;
pub use redirects::RedirectPolicy;
pub use storage::{EncryptedFile, Storage};
pub use uploads::{FilePart, FormData, FormValue};

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Method {
    /// `GET`
    #[default]
    Get,
    /// `POST`
    Post,
    /// `PUT`
    Put,
    /// `PATCH`
    Patch,
    /// `DELETE`
    Delete,
}

impl Method {
    /// The method name.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    /// Whether the method changes server state (and needs a CSRF token).
    pub fn is_mutation(self) -> bool {
        !matches!(self, Method::Get)
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    /// The `Content-Type` header.
    pub content_type: String,
    /// The encoded body.
    pub bytes: Vec<u8>,
}

/// An outgoing request.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// The absolute URL.
    pub url: Url,
    /// The headers, names in lowercase.
    pub headers: Vec<(String, String)>,
    /// The body, if any.
    pub body: Option<Body>,
}

impl HttpRequest {
    /// A header value, by case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// A received response. Redirects are returned as-is.
#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// The headers, names in lowercase. Repeated headers (`set-cookie`) appear once per value.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first value of a header, by case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every value of a header, by case-insensitive name.
    pub fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Upload progress, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Bytes sent so far.
    pub sent: u64,
    /// Total bytes to send.
    pub total: u64,
}

impl Progress {
    /// Progress as a fraction between 0 and 1.
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            1.0
        } else {
            self.sent as f32 / self.total as f32
        }
    }
}

/// A callback for upload progress. It's called from the transport's
/// threads, so it must only forward the value (to a channel, an atomic...).
pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

/// Why a request didn't produce a response.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The server couldn't be reached.
    #[error("could not connect: {0}")]
    Connect(String),
    /// The request timed out.
    #[error("the request timed out")]
    Timeout,
    /// Any other failure while sending the request or reading the response.
    #[error("request failed: {0}")]
    Other(String),
}

/// Sends HTTP requests.
///
/// Implementations must not follow redirects nor manage cookies: the client
/// does both. Dropping the returned future should cancel the request.
pub trait Transport: Send + Sync + 'static {
    /// Send a request.
    fn send(
        &self,
        request: HttpRequest,
        progress: Option<ProgressFn>,
    ) -> BoxFuture<'static, Result<HttpResponse, TransportError>>;
}

impl<T: Transport + ?Sized> Transport for Arc<T> {
    fn send(
        &self,
        request: HttpRequest,
        progress: Option<ProgressFn>,
    ) -> BoxFuture<'static, Result<HttpResponse, TransportError>> {
        (**self).send(request, progress)
    }
}
