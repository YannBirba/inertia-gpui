//! A [`Transport`] built on reqwest.

use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::BoxFuture;

use super::{HttpRequest, HttpResponse, Progress, ProgressFn, Transport, TransportError};

const CHUNK_SIZE: usize = 64 * 1024;

/// An HTTP transport backed by reqwest and rustls.
///
/// Reqwest needs Tokio, GPUI doesn't use it: the transport runs requests on
/// a Tokio runtime (its own, or one you pass) and returns futures any
/// executor can await. Dropping a future aborts its request.
///
/// Redirects and cookies are left to the client. TLS certificates are
/// always verified.
#[derive(Clone)]
pub struct ReqwestTransport {
    client: reqwest::Client,
    runtime: tokio::runtime::Handle,
    _owned: Option<Arc<tokio::runtime::Runtime>>,
}

impl std::fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReqwestTransport").finish_non_exhaustive()
    }
}

impl ReqwestTransport {
    /// A transport with its own two-thread Tokio runtime and a 30 second timeout.
    pub fn new() -> Result<Self, TransportError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("inertia-http")
            .enable_all()
            .build()
            .map_err(|error| TransportError::Other(error.to_string()))?;

        let client = Self::builder()
            .build()
            .map_err(|error| TransportError::Other(error.to_string()))?;

        Ok(Self {
            client,
            runtime: runtime.handle().clone(),
            _owned: Some(Arc::new(runtime)),
        })
    }

    /// A transport using a configured client on an existing runtime. The
    /// client must be built with [`ReqwestTransport::builder`] (or at least
    /// with redirects disabled).
    pub fn with_client(client: reqwest::Client, runtime: tokio::runtime::Handle) -> Self {
        Self {
            client,
            runtime,
            _owned: None,
        }
    }

    /// A client builder with the settings the protocol needs: no automatic
    /// redirects, no automatic cookies, a 30 second timeout.
    pub fn builder() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("inertia-gpui/", env!("CARGO_PKG_VERSION")))
    }
}

impl Transport for ReqwestTransport {
    fn send(
        &self,
        request: HttpRequest,
        progress: Option<ProgressFn>,
    ) -> BoxFuture<'static, Result<HttpResponse, TransportError>> {
        let client = self.client.clone();
        let (sender, receiver) = oneshot::channel();

        let task = self.runtime.spawn(async move {
            let _ = sender.send(execute(client, request, progress).await);
        });

        // Abort the request when the caller drops the future.
        let guard = AbortOnDrop(task.abort_handle());

        async move {
            let result = receiver.await;
            drop(guard);
            result.unwrap_or_else(|_| Err(TransportError::Other("the request was aborted".into())))
        }
        .boxed()
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn execute(
    client: reqwest::Client,
    request: HttpRequest,
    progress: Option<ProgressFn>,
) -> Result<HttpResponse, TransportError> {
    let method = reqwest::Method::from_bytes(request.method.as_str().as_bytes())
        .map_err(|error| TransportError::Other(error.to_string()))?;
    let mut builder = client.request(method, request.url);

    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }

    if let Some(body) = request.body {
        let total = body.bytes.len() as u64;
        builder = builder
            .header("content-type", body.content_type)
            .header("content-length", total.to_string());

        builder = match progress {
            Some(progress) => {
                progress(Progress { sent: 0, total });
                let chunks: Vec<Vec<u8>> =
                    body.bytes.chunks(CHUNK_SIZE).map(<[u8]>::to_vec).collect();
                let mut sent = 0u64;
                let stream = futures::stream::iter(chunks.into_iter().map(move |chunk| {
                    sent += chunk.len() as u64;
                    progress(Progress { sent, total });
                    Ok::<_, std::io::Error>(chunk)
                }));
                builder.body(reqwest::Body::wrap_stream(stream))
            }
            None => builder.body(body.bytes),
        };
    }

    let response = builder.send().await.map_err(map_error)?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect();
    let body = response.bytes().await.map_err(map_error)?.to_vec();

    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn map_error(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Connect(error.to_string())
    } else {
        TransportError::Other(error.to_string())
    }
}
