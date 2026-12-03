//! A minimal Pusher-compatible WebSocket server, standing in for Laravel
//! Reverb: `GET /app/{key}` speaks the Pusher protocol (version 7),
//! `POST /broadcasting/auth` signs private and presence channels like
//! Laravel does (HMAC-SHA256 of `socket_id:channel[:channel_data]`).
//!
//! It's enough for the demo and the tests: no presence member events, no
//! client events, no encrypted channels.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::mpsc;
use tower_sessions::Session;

/// The application key clients connect with (`REVERB_APP_KEY`).
pub const APP_KEY: &str = "demo-key";
const APP_SECRET: &str = "demo-secret";

/// The connected sockets and their channels.
#[derive(Clone, Default)]
pub struct Broadcaster {
    sockets: Arc<Mutex<HashMap<String, Connection>>>,
    next: Arc<AtomicU64>,
}

struct Connection {
    sender: mpsc::UnboundedSender<String>,
    channels: HashSet<String>,
}

impl Broadcaster {
    /// Send an event to every socket subscribed to `channel`.
    pub fn broadcast(&self, channel: &str, event: &str, data: Value) {
        let frame =
            json!({ "event": event, "channel": channel, "data": data.to_string() }).to_string();
        for connection in self.sockets.lock().unwrap().values() {
            if connection.channels.contains(channel) {
                let _ = connection.sender.send(frame.clone());
            }
        }
    }

    /// How many sockets listen to `channel`.
    pub fn subscribers(&self, channel: &str) -> usize {
        self.sockets
            .lock()
            .unwrap()
            .values()
            .filter(|connection| connection.channels.contains(channel))
            .count()
    }
}

/// `app_key:signature` for a socket and a channel.
fn sign(socket_id: &str, channel: &str, channel_data: Option<&str>) -> String {
    let mut message = format!("{socket_id}:{channel}");
    if let Some(data) = channel_data {
        message.push(':');
        message.push_str(data);
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(APP_SECRET.as_bytes()).expect("any key length");
    mac.update(message.as_bytes());
    format!("{APP_KEY}:{}", hex::encode(mac.finalize().into_bytes()))
}

/// `GET /app/{key}`: the WebSocket endpoint.
pub async fn socket(
    Path(key): Path<String>,
    State(broadcaster): State<Broadcaster>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade.on_upgrade(move |socket| serve(socket, key, broadcaster))
}

async fn serve(mut socket: WebSocket, key: String, broadcaster: Broadcaster) {
    if key != APP_KEY {
        let error = json!({ "event": "pusher:error", "data": { "code": 4001, "message": "Application does not exist" } });
        let _ = socket.send(Message::Text(error.to_string().into())).await;
        return;
    }

    let n = broadcaster.next.fetch_add(1, Ordering::Relaxed);
    let socket_id = format!("{}.{}", 1000 + n, 7000 + n);
    let (sender, mut outgoing) = mpsc::unbounded_channel();
    broadcaster.sockets.lock().unwrap().insert(
        socket_id.clone(),
        Connection {
            sender,
            channels: HashSet::new(),
        },
    );

    let established = json!({
        "event": "pusher:connection_established",
        "data": json!({ "socket_id": socket_id, "activity_timeout": 30 }).to_string(),
    });
    if socket
        .send(Message::Text(established.to_string().into()))
        .await
        .is_ok()
    {
        loop {
            let reply = tokio::select! {
                frame = outgoing.recv() => frame,
                message = socket.recv() => match message {
                    Some(Ok(Message::Text(text))) => handle(&broadcaster, &socket_id, &text),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => None,
                },
            };
            if let Some(reply) = reply {
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    break;
                }
            }
        }
    }

    broadcaster.sockets.lock().unwrap().remove(&socket_id);
}

/// Handle a client frame; returns the answer, if any.
fn handle(broadcaster: &Broadcaster, socket_id: &str, text: &str) -> Option<String> {
    let frame: Value = serde_json::from_str(text).ok()?;
    let data = &frame["data"];
    let channel = data["channel"].as_str().unwrap_or_default();

    match frame["event"].as_str()? {
        "pusher:ping" => Some(json!({ "event": "pusher:pong", "data": {} }).to_string()),
        "pusher:subscribe" => {
            if channel.starts_with("private-") || channel.starts_with("presence-") {
                let expected = sign(socket_id, channel, data["channel_data"].as_str());
                if data["auth"].as_str() != Some(expected.as_str()) {
                    // What Reverb answers.
                    return Some(
                        json!({ "event": "pusher:error", "data": { "code": 4009, "message": "Connection is unauthorized" } })
                            .to_string(),
                    );
                }
            }
            if let Some(connection) = broadcaster.sockets.lock().unwrap().get_mut(socket_id) {
                connection.channels.insert(channel.to_owned());
            }
            Some(
                json!({ "event": "pusher_internal:subscription_succeeded", "channel": channel, "data": "{}" })
                    .to_string(),
            )
        }
        "pusher:unsubscribe" => {
            if let Some(connection) = broadcaster.sockets.lock().unwrap().get_mut(socket_id) {
                connection.channels.remove(channel);
            }
            None
        }
        _ => None,
    }
}

#[derive(Deserialize)]
pub struct AuthRequest {
    socket_id: String,
    channel_name: String,
}

/// `POST /broadcasting/auth`: only signed-in users may listen to private
/// and presence channels (the demo's channel authorization callback).
pub async fn authorize(session: Session, Form(request): Form<AuthRequest>) -> Response {
    let user: Option<String> = session.get("user").await.ok().flatten();
    let Some(user) = user else {
        return StatusCode::FORBIDDEN.into_response();
    };

    let channel_data = request
        .channel_name
        .starts_with("presence-")
        .then(|| json!({ "user_id": user, "user_info": { "email": user } }).to_string());
    let auth = sign(
        &request.socket_id,
        &request.channel_name,
        channel_data.as_deref(),
    );

    let mut body = json!({ "auth": auth });
    if let Some(data) = channel_data {
        body["channel_data"] = Value::String(data);
    }
    Json(body).into_response()
}
