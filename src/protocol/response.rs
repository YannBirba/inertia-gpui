//! Interpreting HTTP responses according to the protocol.

use super::headers;
use super::page::Page;
use crate::transport::HttpResponse;

/// What an HTTP response means for the visit that received it.
#[derive(Debug)]
pub enum Classified {
    /// An Inertia page. `status` is kept: a `4xx`/`5xx` page is an error
    /// page rendered by the server, still installed like any other.
    Page {
        /// The HTTP status.
        status: u16,
        /// The page object.
        page: Box<Page>,
    },
    /// A redirect to follow (`301`, `302`, `303`, `307`, `308`).
    Redirect {
        /// The HTTP status.
        status: u16,
        /// The `Location` header, unresolved.
        location: String,
    },
    /// `409 Conflict` with `X-Inertia-Location`: a full visit to the URL.
    Location {
        /// The URL to visit.
        url: String,
        /// The server's asset version, when sent (version mismatch).
        version: Option<String>,
    },
    /// `409 Conflict` with `X-Inertia-Redirect`: a `GET` visit that keeps the fragment.
    FragmentRedirect {
        /// The URL to visit, fragment included.
        url: String,
    },
    /// A response that isn't part of the Inertia protocol.
    NonInertia {
        /// The HTTP status.
        status: u16,
        /// The body, for diagnostics.
        body: Vec<u8>,
    },
    /// The server said it was an Inertia page, but the body isn't one.
    InvalidPage {
        /// The HTTP status.
        status: u16,
        /// Why the body couldn't be parsed.
        error: serde_json::Error,
    },
}

/// Classify a response. Redirects are never followed by the transport, so
/// the client sees every status and header.
pub fn classify(response: HttpResponse) -> Classified {
    let status = response.status;

    if status == 409 {
        if let Some(url) = response.header(headers::LOCATION) {
            return Classified::Location {
                url: url.to_owned(),
                version: response.header(headers::VERSION).map(str::to_owned),
            };
        }
        if let Some(url) = response.header(headers::REDIRECT) {
            return Classified::FragmentRedirect {
                url: url.to_owned(),
            };
        }
    }

    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        if let Some(location) = response.header("location") {
            return Classified::Redirect {
                status,
                location: location.to_owned(),
            };
        }
    }

    if response.header(headers::INERTIA).is_some() {
        return match Page::from_json(&response.body) {
            Ok(page) => Classified::Page {
                status,
                page: Box::new(page),
            },
            Err(error) => Classified::InvalidPage { status, error },
        };
    }

    Classified::NonInertia {
        status,
        body: response.body,
    }
}
