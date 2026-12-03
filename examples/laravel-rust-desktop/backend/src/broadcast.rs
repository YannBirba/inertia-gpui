//! A minimal Pusher-compatible WebSocket server, standing in for Laravel
//! Reverb: `GET /app/{key}` speaks the Pusher protocol (version 7),
//! `POST /broadcasting/auth` signs private and presence channels like
//! Laravel does (HMAC-SHA256 of `socket_id:channel[:channel_data]`).
//!
//! Presence channels list their members and announce arrivals and
//! departures; `private-encrypted-` channels get a shared secret derived
//! like Laravel's Pusher broadcaster (SHA-256 of the channel name and a
//! master key) and their payloads are sealed with it (NaCl secretbox). No
//! client events, no webhooks.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use crypto_secretbox::XSalsa20Poly1305;
use crypto_secretbox::aead::{Aead, AeadCore, OsRng};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tower_sessions::Session;

/// The application key clients connect with (`REVERB_APP_KEY`).
pub const APP_KEY: &str = "demo-key";
const APP_SECRET: &str = "demo-secret";
/// `PUSHER_ENCRYPTION_MASTER_KEY`: the root of encrypted channels' secrets.
const ENCRYPTION_MASTER_KEY: &[u8] = b"demo-encryption-master-key-32byt";

/// The connected sockets and their channels.
#[derive(Clone, Default)]
pub struct Broadcaster {
    sockets: Arc<Mutex<HashMap<String, Connection>>>,
    next: Arc<AtomicU64>,
}

struct Connection {
    sender: mpsc::UnboundedSender<String>,
    channels: HashSet<String>,
    /// On presence channels: this socket's member (`user_id`, `user_info`).
    members: HashMap<String, (Value, Value)>,
}

impl Broadcaster {
    /// Send an event to every socket subscribed to `channel`. On
    /// `private-encrypted-` channels the payload is sealed with the
    /// channel's secret, like Laravel's broadcaster does.
    pub fn broadcast(&self, channel: &str, event: &str, data: Value) {
        let data = if channel.starts_with("private-encrypted-") {
            let cipher = <XSalsa20Poly1305 as crypto_secretbox::KeyInit>::new(
                &shared_secret(channel).into(),
            );
            let nonce = XSalsa20Poly1305::generate_nonce(&mut OsRng);
            let sealed = cipher
                .encrypt(&nonce, data.to_string().as_bytes())
                .expect("any payload encrypts");
            json!({ "ciphertext": BASE64.encode(sealed), "nonce": BASE64.encode(nonce) })
        } else {
            data
        };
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

/// An encrypted channel's secret: SHA-256 of the channel name and the
/// master key, like `pusher-php-server`.
fn shared_secret(channel: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(channel.as_bytes());
    hash.update(ENCRYPTION_MASTER_KEY);
    hash.finalize().into()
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
            members: HashMap::new(),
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
            if let Some(reply) = reply
                && socket.send(Message::Text(reply.into())).await.is_err()
            {
                break;
            }
        }
    }

    let channels: Vec<String> = broadcaster
        .sockets
        .lock()
        .unwrap()
        .get(&socket_id)
        .map(|connection| connection.channels.iter().cloned().collect())
        .unwrap_or_default();
    for channel in channels {
        leave(&broadcaster, &socket_id, &channel);
    }
    broadcaster.sockets.lock().unwrap().remove(&socket_id);
}

/// Unsubscribe a socket; on a presence channel, tell the others when the
/// user has no other socket there.
fn leave(broadcaster: &Broadcaster, socket_id: &str, channel: &str) {
    let mut sockets = broadcaster.sockets.lock().unwrap();
    let Some(connection) = sockets.get_mut(socket_id) else {
        return;
    };
    connection.channels.remove(channel);
    let Some((user_id, _)) = connection.members.remove(channel) else {
        return;
    };
    let still_here = sockets.values().any(|other| {
        other
            .members
            .get(channel)
            .is_some_and(|(id, _)| *id == user_id)
    });
    if !still_here {
        let frame = json!({
            "event": "pusher_internal:member_removed",
            "channel": channel,
            "data": json!({ "user_id": user_id }).to_string(),
        })
        .to_string();
        for other in sockets.values() {
            if other.channels.contains(channel) {
                let _ = other.sender.send(frame.clone());
            }
        }
    }
}

/// Subscribe a socket to a presence channel: its member joins, the others
/// hear about it, and the subscriber gets everyone's list.
fn join_presence(
    broadcaster: &Broadcaster,
    socket_id: &str,
    channel: &str,
    channel_data: &str,
) -> Option<String> {
    let member: Value = serde_json::from_str(channel_data).ok()?;
    let user_id = member["user_id"].clone();
    let user_info = member.get("user_info").cloned().unwrap_or(Value::Null);

    let mut sockets = broadcaster.sockets.lock().unwrap();
    let already_here = sockets.values().any(|other| {
        other
            .members
            .get(channel)
            .is_some_and(|(id, _)| *id == user_id)
    });
    if !already_here {
        let frame = json!({
            "event": "pusher_internal:member_added",
            "channel": channel,
            "data": json!({ "user_id": user_id, "user_info": user_info }).to_string(),
        })
        .to_string();
        for other in sockets.values() {
            if other.channels.contains(channel) {
                let _ = other.sender.send(frame.clone());
            }
        }
    }
    let connection = sockets.get_mut(socket_id)?;
    connection.channels.insert(channel.to_owned());
    connection
        .members
        .insert(channel.to_owned(), (user_id, user_info));

    let mut ids = Vec::new();
    let mut hash = serde_json::Map::new();
    for other in sockets.values() {
        if let Some((id, info)) = other.members.get(channel) {
            let key = match id {
                Value::String(id) => id.clone(),
                other => other.to_string(),
            };
            if !hash.contains_key(&key) {
                ids.push(id.clone());
                hash.insert(key, info.clone());
            }
        }
    }
    let presence = json!({ "presence": { "ids": ids, "hash": hash, "count": hash.len() } });
    Some(
        json!({ "event": "pusher_internal:subscription_succeeded", "channel": channel, "data": presence.to_string() })
            .to_string(),
    )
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
            if channel.starts_with("presence-") {
                return join_presence(
                    broadcaster,
                    socket_id,
                    channel,
                    data["channel_data"].as_str().unwrap_or_default(),
                );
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
            leave(broadcaster, socket_id, channel);
            None
        }
        // Client events (Echo's whisper): relayed to the channel's other
        // subscribers, on private and presence channels only, like Reverb.
        event if event.starts_with("client-") => {
            // Client events carry the channel at the top level.
            let channel = frame["channel"].as_str().unwrap_or_default();
            relay_client_event(broadcaster, socket_id, channel, event, data);
            None
        }
        _ => None,
    }
}

fn relay_client_event(
    broadcaster: &Broadcaster,
    socket_id: &str,
    channel: &str,
    event: &str,
    data: &Value,
) {
    let accepted = (channel.starts_with("private-") || channel.starts_with("presence-"))
        && !channel.starts_with("private-encrypted-");
    let sockets = broadcaster.sockets.lock().unwrap();
    let Some(sender) = sockets.get(socket_id) else {
        return;
    };
    if !accepted || !sender.channels.contains(channel) {
        return;
    }
    let mut frame = json!({ "event": event, "channel": channel, "data": data });
    // On presence channels the server stamps who sent it.
    if let Some((user_id, _)) = sender.members.get(channel) {
        frame["user_id"] = user_id.clone();
    }
    let frame = frame.to_string();
    for (id, connection) in sockets.iter() {
        if id != socket_id && connection.channels.contains(channel) {
            let _ = connection.sender.send(frame.clone());
        }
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
    if request.channel_name.starts_with("private-encrypted-") {
        body["shared_secret"] = Value::String(BASE64.encode(shared_secret(&request.channel_name)));
    }
    Json(body).into_response()
}
