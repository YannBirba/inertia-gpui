//! Redirect rules.
//!
//! The transport never follows redirects: the client does, so it sees every
//! status and header, keeps cookies from intermediate responses, refuses to
//! leave the allowed origins and detects loops.

use url::{Origin, Url};

use super::Method;

/// How redirects are followed.
#[derive(Debug, Clone)]
pub struct RedirectPolicy {
    /// The most redirects a single visit may follow.
    pub max_redirects: usize,
    /// Extra origins redirects may lead to, besides the backend's own.
    pub allowed_origins: Vec<Origin>,
}

impl Default for RedirectPolicy {
    fn default() -> Self {
        Self {
            max_redirects: 10,
            allowed_origins: Vec::new(),
        }
    }
}

/// Why a redirect wasn't followed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RedirectError {
    /// The `Location` header isn't a valid URL.
    #[error("invalid redirect location `{0}`")]
    InvalidLocation(String),
    /// The redirect leads to an origin that isn't allowed.
    #[error("refusing to follow a redirect to another origin: {0}")]
    ForeignOrigin(Url),
    /// The redirect leads back to a URL already visited in this chain.
    #[error("redirect loop detected at {0}")]
    Loop(Url),
    /// Too many redirects.
    #[error("too many redirects (more than {0})")]
    TooMany(usize),
}

impl RedirectPolicy {
    /// Whether requests may be sent to `url`, given the backend's base URL.
    pub fn allows(&self, base: &Url, url: &Url) -> bool {
        let origin = url.origin();
        origin == base.origin() || self.allowed_origins.contains(&origin)
    }

    /// Resolve and check the next hop of a redirect chain.
    ///
    /// `chain` holds the requests already made by this visit, as
    /// `(method, url)`, the current one last.
    pub fn next(
        &self,
        base: &Url,
        chain: &[(Method, Url)],
        status: u16,
        location: &str,
    ) -> Result<(Method, Url, bool), RedirectError> {
        let (method, current) = chain.last().cloned().unwrap_or((Method::Get, base.clone()));

        let url = current
            .join(location)
            .map_err(|_| RedirectError::InvalidLocation(location.to_owned()))?;

        if !self.allows(base, &url) {
            return Err(RedirectError::ForeignOrigin(url));
        }
        if chain.len() > self.max_redirects {
            return Err(RedirectError::TooMany(self.max_redirects));
        }

        let (method, keeps_body) = next_method(status, method);

        if chain.iter().any(|(seen_method, seen)| {
            *seen_method == method && without_fragment(seen) == without_fragment(&url)
        }) {
            return Err(RedirectError::Loop(url));
        }

        Ok((method, url, keeps_body))
    }
}

/// The method to use after a redirect, and whether the body is kept, as
/// `fetch` does: `303` (and `301`/`302` after a `POST`) switch to `GET`,
/// `307`/`308` keep the method and body.
pub fn next_method(status: u16, method: Method) -> (Method, bool) {
    match status {
        303 if method != Method::Get => (Method::Get, false),
        301 | 302 if method == Method::Post => (Method::Get, false),
        307 | 308 => (method, true),
        _ => (method, method != Method::Get),
    }
}

fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn see_other_switches_to_get() {
        let policy = RedirectPolicy::default();
        let base = url("http://app.test/");
        let chain = [(Method::Put, url("http://app.test/users/1"))];

        let (method, next, keeps_body) = policy.next(&base, &chain, 303, "/users").unwrap();

        assert_eq!(method, Method::Get);
        assert_eq!(next, url("http://app.test/users"));
        assert!(!keeps_body);
    }

    #[test]
    fn temporary_redirects_keep_the_method() {
        assert_eq!(next_method(307, Method::Post), (Method::Post, true));
        assert_eq!(next_method(302, Method::Post), (Method::Get, false));
        assert_eq!(next_method(302, Method::Get), (Method::Get, false));
    }

    #[test]
    fn foreign_origins_are_refused() {
        let policy = RedirectPolicy::default();
        let base = url("https://app.test/");
        let chain = [(Method::Get, url("https://app.test/"))];

        assert!(matches!(
            policy.next(&base, &chain, 302, "https://evil.test/"),
            Err(RedirectError::ForeignOrigin(_))
        ));
        assert!(matches!(
            policy.next(&base, &chain, 302, "http://app.test/"),
            Err(RedirectError::ForeignOrigin(_))
        ));
    }

    #[test]
    fn loops_are_detected() {
        let policy = RedirectPolicy::default();
        let base = url("http://app.test/");
        let chain = [
            (Method::Get, url("http://app.test/a")),
            (Method::Get, url("http://app.test/b")),
        ];

        assert!(matches!(
            policy.next(&base, &chain, 302, "/a"),
            Err(RedirectError::Loop(_))
        ));
    }

    #[test]
    fn chains_are_bounded() {
        let policy = RedirectPolicy {
            max_redirects: 1,
            ..Default::default()
        };
        let base = url("http://app.test/");
        let chain = [
            (Method::Get, url("http://app.test/a")),
            (Method::Get, url("http://app.test/b")),
        ];

        assert!(matches!(
            policy.next(&base, &chain, 302, "/c"),
            Err(RedirectError::TooMany(1))
        ));
    }
}
