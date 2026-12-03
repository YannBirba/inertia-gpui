//! A scripted transport for protocol tests: no server, no GPUI.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use inertia_gpui::realtime::{Connector, RealtimeError, Socket};
use inertia_gpui::transport::{HttpRequest, HttpResponse, ProgressFn, Transport, TransportError};
use serde_json::Value;
use url::Url;

type Responder = Box<dyn FnOnce(&HttpRequest) -> Reply + Send>;

/// What the mock answers with.
pub enum Reply {
    Now(HttpResponse),
    /// Answer when the sender fires (to test cancellation and races).
    Later(oneshot::Receiver<HttpResponse>),
}

#[derive(Clone, Default)]
pub struct Mock {
    replies: Arc<Mutex<VecDeque<Responder>>>,
    pub requests: Arc<Mutex<Vec<HttpRequest>>>,
}

impl Mock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a response.
    pub fn reply(&self, response: HttpResponse) -> &Self {
        self.replies
            .lock()
            .unwrap()
            .push_back(Box::new(move |_| Reply::Now(response)));
        self
    }

    /// Queue a response computed from the request.
    pub fn reply_with(
        &self,
        respond: impl FnOnce(&HttpRequest) -> HttpResponse + Send + 'static,
    ) -> &Self {
        self.replies
            .lock()
            .unwrap()
            .push_back(Box::new(move |request| Reply::Now(respond(request))));
        self
    }

    /// Queue a response sent later; returns its sender.
    pub fn reply_later(&self) -> oneshot::Sender<HttpResponse> {
        let (sender, receiver) = oneshot::channel();
        self.replies
            .lock()
            .unwrap()
            .push_back(Box::new(move |_| Reply::Later(receiver)));
        sender
    }

    pub fn request(&self, index: usize) -> HttpRequest {
        self.requests.lock().unwrap()[index].clone()
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Transport for Mock {
    fn send(
        &self,
        request: HttpRequest,
        _progress: Option<ProgressFn>,
    ) -> BoxFuture<'static, Result<HttpResponse, TransportError>> {
        self.requests.lock().unwrap().push(request.clone());
        let responder =
            self.replies.lock().unwrap().pop_front().unwrap_or_else(|| {
                panic!("unexpected request: {} {}", request.method, request.url)
            });

        match responder(&request) {
            Reply::Now(response) => futures::future::ready(Ok(response)).boxed(),
            Reply::Later(receiver) => async move {
                receiver
                    .await
                    .map_err(|_| TransportError::Other("dropped".into()))
            }
            .boxed(),
        }
    }
}

/// An Inertia page response.
pub fn page(body: Value) -> HttpResponse {
    page_with_status(200, body)
}

pub fn page_with_status(status: u16, body: Value) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![
            ("x-inertia".into(), "true".into()),
            ("content-type".into(), "application/json".into()),
            ("vary".into(), "X-Inertia".into()),
        ],
        body: serde_json::to_vec(&body).unwrap(),
    }
}

pub fn redirect(status: u16, location: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("location".into(), location.into())],
        body: Vec::new(),
    }
}

pub fn with_header(mut response: HttpResponse, name: &str, value: &str) -> HttpResponse {
    response.headers.push((name.into(), value.into()));
    response
}

pub fn conflict(header: &str, value: &str) -> HttpResponse {
    HttpResponse {
        status: 409,
        headers: vec![(header.into(), value.into())],
        body: Vec::new(),
    }
}

/// The server side of a scripted socket.
pub struct Server {
    pub to_client: UnboundedSender<String>,
    pub from_client: UnboundedReceiver<String>,
}

impl Server {
    pub fn send(&self, frame: Value) {
        self.to_client.unbounded_send(frame.to_string()).unwrap();
    }

    /// The next frame the client sent, if any is waiting.
    pub fn try_receive(&mut self) -> Option<Value> {
        let frame = self.from_client.try_recv().ok()?;
        Some(serde_json::from_str(&frame).unwrap())
    }
}

/// Hands each connection to the test.
pub struct Scripted {
    pub servers: UnboundedSender<Server>,
}

impl Connector for Scripted {
    fn connect(&self, _: &Url) -> BoxFuture<'static, Result<Socket, RealtimeError>> {
        let (to_client, incoming) = mpsc::unbounded();
        let (outgoing, from_client) = mpsc::unbounded();
        let _ = self.servers.unbounded_send(Server {
            to_client,
            from_client,
        });
        futures::future::ready(Ok(Socket { outgoing, incoming })).boxed()
    }
}

impl Scripted {
    /// A connector, and the connections it opens.
    pub fn new() -> (Self, UnboundedReceiver<Server>) {
        let (servers, connections) = mpsc::unbounded();
        (Self { servers }, connections)
    }
}
