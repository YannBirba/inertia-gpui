//! A [`Connector`] built on tokio-tungstenite (feature `websocket`).

use std::sync::Arc;

use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use futures::{FutureExt, SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

use super::driver::{Connector, RealtimeError, Socket};

/// Opens WebSockets with tokio-tungstenite and rustls, on a Tokio runtime
/// of its own (or one you pass). The sockets it returns are plain
/// channels, usable from any executor.
#[derive(Clone)]
pub struct TungsteniteConnector {
    runtime: tokio::runtime::Handle,
    _owned: Option<Arc<tokio::runtime::Runtime>>,
}

impl std::fmt::Debug for TungsteniteConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TungsteniteConnector")
            .finish_non_exhaustive()
    }
}

impl TungsteniteConnector {
    /// A connector with its own one-thread Tokio runtime.
    pub fn new() -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("inertia-ws")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: runtime.handle().clone(),
            _owned: Some(Arc::new(runtime)),
        })
    }

    /// A connector on an existing Tokio runtime.
    pub fn with_runtime(runtime: tokio::runtime::Handle) -> Self {
        Self {
            runtime,
            _owned: None,
        }
    }
}

impl Connector for TungsteniteConnector {
    fn connect(&self, url: &Url) -> BoxFuture<'static, Result<Socket, RealtimeError>> {
        let url = url.to_string();
        let (opened, result) = oneshot::channel();

        self.runtime.spawn(async move {
            let stream = match tokio_tungstenite::connect_async(url.as_str()).await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    let _ = opened.send(Err(RealtimeError::Connect(error.to_string())));
                    return;
                }
            };

            let (outgoing, mut to_send) = mpsc::unbounded::<String>();
            let (received, incoming) = mpsc::unbounded::<String>();
            if opened.send(Ok(Socket { outgoing, incoming })).is_err() {
                return;
            }

            let (mut sink, mut stream) = stream.split();
            loop {
                tokio::select! {
                    frame = to_send.next() => match frame {
                        Some(text) => {
                            if sink.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                        // The driver dropped the socket.
                        None => {
                            let _ = sink.close().await;
                            break;
                        }
                    },
                    message = stream.next() => match message {
                        Some(Ok(Message::Text(text))) => {
                            if received.unbounded_send(text.to_string()).is_err() {
                                let _ = sink.close().await;
                                break;
                            }
                        }
                        // Pings are answered by tungstenite; binary frames aren't part of the protocol.
                        Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                        Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    },
                }
            }
        });

        async move {
            result
                .await
                .unwrap_or_else(|_| Err(RealtimeError::Connect("the connector stopped".into())))
        }
        .boxed()
    }
}
