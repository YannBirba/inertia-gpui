//! The Pusher channels protocol (version 7), as spoken by Laravel Reverb,
//! Soketi and Pusher. Messages only: no I/O.
//!
//! Every frame is a JSON object with an `event` name, an optional
//! `channel`, and `data`, which servers usually send as a JSON-encoded
//! string. [`parse`] decodes it either way.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use crypto_secretbox::aead::{Aead, KeyInit};
use crypto_secretbox::{Key, Nonce, XSalsa20Poly1305};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The protocol version announced when connecting.
pub const PROTOCOL_VERSION: u8 = 7;

/// A message received from the server.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Incoming {
    /// The connection is ready; private channels are authorized for this socket id.
    ConnectionEstablished {
        /// The socket id.
        socket_id: String,
        /// Seconds of silence after which the client should ping.
        activity_timeout: Option<u64>,
    },
    /// A connection-level error.
    Error {
        /// The Pusher error code (see [`ErrorKind::from_code`]).
        code: Option<u16>,
        /// The message.
        message: String,
    },
    /// The server checks the connection is alive.
    Ping,
    /// The answer to our ping.
    Pong,
    /// A subscription was accepted.
    SubscriptionSucceeded {
        /// The channel.
        channel: String,
        /// On presence channels, the members already there.
        members: Vec<Member>,
    },
    /// Someone joined a presence channel.
    MemberAdded {
        /// The channel.
        channel: String,
        /// The new member.
        member: Member,
    },
    /// Someone left a presence channel.
    MemberRemoved {
        /// The channel.
        channel: String,
        /// The member's id.
        id: String,
    },
    /// A subscription was refused.
    SubscriptionError {
        /// The channel.
        channel: String,
        /// The message.
        message: String,
    },
    /// A broadcast event, or any other message on a channel.
    Event(BroadcastEvent),
}

/// An event broadcast on a channel.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BroadcastEvent {
    /// The channel, with its `private-`/`presence-` prefix.
    pub channel: String,
    /// The event name, as broadcast (`OrderUpdated`, `App\Events\OrderUpdated`...).
    pub event: String,
    /// The payload, decrypted on `private-encrypted-` channels.
    pub data: Value,
    /// Who sent a client event (`client-typing`...) on a presence channel,
    /// as the server stamps it. `None` for server broadcasts.
    pub user_id: Option<String>,
}

impl BroadcastEvent {
    /// An event (servers and tests).
    pub fn new(channel: impl Into<String>, event: impl Into<String>, data: Value) -> Self {
        Self {
            channel: channel.into(),
            event: event.into(),
            data,
            user_id: None,
        }
    }

    /// Whether another client sent it ([`crate::realtime::Realtime::whisper`]):
    /// its name starts with `client-`.
    pub fn is_client_event(&self) -> bool {
        self.event.starts_with("client-")
    }
}

/// A member of a presence channel: what the backend's channel
/// authorization callback returned for that user.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    /// The user id (`user_id`), as a string even when the server sends a number.
    pub id: String,
    /// The user info (`user_info`): name, avatar...
    pub info: Value,
}

/// What the client should do after a `pusher:error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// `4000`–`4099`: don't reconnect (wrong app key, over quota...).
    Fatal,
    /// `4100`–`4199`: reconnect after a backoff.
    Backoff,
    /// `4200`–`4299`: reconnect now.
    Reconnect,
    /// Anything else: informational, the connection stays up.
    Other,
}

impl ErrorKind {
    /// Classify a Pusher error code.
    pub fn from_code(code: Option<u16>) -> Self {
        match code {
            Some(4000..=4099) => ErrorKind::Fatal,
            Some(4100..=4199) => ErrorKind::Backoff,
            Some(4200..=4299) => ErrorKind::Reconnect,
            _ => ErrorKind::Other,
        }
    }
}

/// The credentials an authorization endpoint (`/broadcasting/auth`)
/// returns for a private or presence channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAuth {
    /// `app_key:signature`.
    pub auth: String,
    /// The member data of a presence channel, forwarded as-is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_data: Option<String>,
    /// The key of a `private-encrypted-` channel, base64-encoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_secret: Option<String>,
}

impl ChannelAuth {
    /// The decoded key of a `private-encrypted-` channel.
    pub fn secret_key(&self) -> Option<[u8; 32]> {
        let bytes = BASE64.decode(self.shared_secret.as_deref()?).ok()?;
        bytes.try_into().ok()
    }
}

#[derive(Deserialize)]
struct Frame {
    event: String,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    user_id: Value,
}

/// Why a frame couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid Pusher message: {0}")]
pub struct ParseError(String);

/// Decode a text frame.
pub fn parse(text: &str) -> Result<Incoming, ParseError> {
    let frame: Frame = serde_json::from_str(text).map_err(|e| ParseError(e.to_string()))?;
    let data = decode_data(frame.data);
    let channel = frame.channel.unwrap_or_default();

    Ok(match frame.event.as_str() {
        "pusher:connection_established" => Incoming::ConnectionEstablished {
            socket_id: data
                .get("socket_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ParseError("connection_established without a socket id".into()))?
                .to_owned(),
            activity_timeout: data.get("activity_timeout").and_then(Value::as_u64),
        },
        "pusher:error" => Incoming::Error {
            code: data
                .get("code")
                .and_then(Value::as_u64)
                .and_then(|code| u16::try_from(code).ok()),
            message: data
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        "pusher:ping" => Incoming::Ping,
        "pusher:pong" => Incoming::Pong,
        "pusher_internal:subscription_succeeded" => Incoming::SubscriptionSucceeded {
            channel,
            members: presence_members(&data),
        },
        "pusher_internal:member_added" => Incoming::MemberAdded {
            channel,
            member: Member {
                id: user_id(&data["user_id"])
                    .ok_or_else(|| ParseError("member_added without a user id".into()))?,
                info: data.get("user_info").cloned().unwrap_or(Value::Null),
            },
        },
        "pusher_internal:member_removed" => Incoming::MemberRemoved {
            channel,
            id: user_id(&data["user_id"])
                .ok_or_else(|| ParseError("member_removed without a user id".into()))?,
        },
        "pusher:subscription_error" => Incoming::SubscriptionError {
            channel,
            message: match &data {
                Value::String(text) => text.clone(),
                other => other
                    .get("error")
                    .or_else(|| other.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| other.to_string()),
            },
        },
        _ => Incoming::Event(BroadcastEvent {
            channel,
            event: frame.event,
            data,
            user_id: user_id(&frame.user_id),
        }),
    })
}

/// The members listed by a presence channel's `subscription_succeeded`, in
/// the order of `presence.ids`.
fn presence_members(data: &Value) -> Vec<Member> {
    let presence = &data["presence"];
    let hash = presence["hash"].as_object();
    let ids: Vec<String> = match presence["ids"].as_array() {
        Some(ids) => ids.iter().filter_map(user_id).collect(),
        None => hash
            .map(|hash| hash.keys().cloned().collect())
            .unwrap_or_default(),
    };
    ids.into_iter()
        .map(|id| Member {
            info: hash
                .and_then(|hash| hash.get(&id))
                .cloned()
                .unwrap_or(Value::Null),
            id,
        })
        .collect()
}

/// Laravel sends user ids as numbers, other servers as strings.
fn user_id(value: &Value) -> Option<String> {
    match value {
        Value::String(id) => Some(id.clone()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// Decrypt the payload of an event on a `private-encrypted-` channel:
/// `{"ciphertext": ..., "nonce": ...}`, a NaCl secretbox (XSalsa20-Poly1305)
/// under the channel's shared secret, like pusher-js.
pub fn decrypt(data: &Value, key: &[u8; 32]) -> Result<Value, String> {
    let field = |name: &str| {
        data.get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("an encrypted payload needs `{name}`"))
            .and_then(|text| BASE64.decode(text).map_err(|error| error.to_string()))
    };
    let nonce = field("nonce")?;
    if nonce.len() != 24 {
        return Err("the nonce must be 24 bytes".into());
    }
    let plain = XSalsa20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&nonce), field("ciphertext")?.as_slice())
        .map_err(|_| "the payload can't be decrypted with the channel's key".to_owned())?;
    let text = String::from_utf8(plain).map_err(|error| error.to_string())?;
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// Encrypt a payload for a `private-encrypted-` channel (servers and tests).
pub fn encrypt(data: &Value, key: &[u8; 32], nonce: &[u8; 24]) -> Value {
    let sealed = XSalsa20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(nonce), data.to_string().as_bytes())
        .expect("XSalsa20-Poly1305 encrypts any payload");
    json!({ "ciphertext": BASE64.encode(sealed), "nonce": BASE64.encode(nonce) })
}

/// Whether events on a channel are end-to-end encrypted.
pub fn is_encrypted(channel: &str) -> bool {
    channel.starts_with("private-encrypted-")
}

/// `data` is usually a JSON document encoded as a string.
fn decode_data(data: Value) -> Value {
    match data {
        Value::String(text) => serde_json::from_str(&text).unwrap_or(Value::String(text)),
        other => other,
    }
}

/// `pusher:subscribe`, with credentials for private and presence channels.
pub fn subscribe(channel: &str, auth: Option<&ChannelAuth>) -> String {
    let mut data = json!({ "channel": channel });
    if let Some(auth) = auth {
        data["auth"] = Value::String(auth.auth.clone());
        if let Some(channel_data) = &auth.channel_data {
            data["channel_data"] = Value::String(channel_data.clone());
        }
    }
    json!({ "event": "pusher:subscribe", "data": data }).to_string()
}

/// A client event (`client-typing`), sent to the other subscribers of a
/// private or presence channel. `event` must already carry the `client-`
/// prefix.
pub fn client_event(channel: &str, event: &str, data: &Value) -> String {
    json!({ "event": event, "channel": channel, "data": data }).to_string()
}

/// Whether clients may send events on a channel: private and presence
/// channels, not encrypted ones (the Pusher protocol forbids it).
pub fn accepts_client_events(channel: &str) -> bool {
    (channel.starts_with("private-") || channel.starts_with("presence-")) && !is_encrypted(channel)
}

/// `pusher:unsubscribe`.
pub fn unsubscribe(channel: &str) -> String {
    json!({ "event": "pusher:unsubscribe", "data": { "channel": channel } }).to_string()
}

/// `pusher:ping`.
pub fn ping() -> String {
    json!({ "event": "pusher:ping", "data": {} }).to_string()
}

/// `pusher:pong`.
pub fn pong() -> String {
    json!({ "event": "pusher:pong", "data": {} }).to_string()
}

/// Whether a channel needs authorization before subscribing.
pub fn needs_auth(channel: &str) -> bool {
    channel.starts_with("private-") || channel.starts_with("presence-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_string_encoded_data() {
        let message = parse(
            r#"{"event":"pusher:connection_established","data":"{\"socket_id\":\"1.2\",\"activity_timeout\":30}"}"#,
        )
        .unwrap();
        assert_eq!(
            message,
            Incoming::ConnectionEstablished {
                socket_id: "1.2".into(),
                activity_timeout: Some(30)
            }
        );

        let message =
            parse(r#"{"event":"OrderUpdated","channel":"private-orders.1","data":"{\"id\":1}"}"#)
                .unwrap();
        assert_eq!(
            message,
            Incoming::Event(BroadcastEvent::new(
                "private-orders.1",
                "OrderUpdated",
                json!({ "id": 1 })
            ))
        );

        // A client event on a presence channel, stamped with its sender.
        let Incoming::Event(whisper) = parse(
            r#"{"event":"client-typing","channel":"presence-room","data":"{\"typing\":true}","user_id":7}"#,
        )
        .unwrap() else {
            panic!("expected an event");
        };
        assert!(whisper.is_client_event());
        assert_eq!(whisper.user_id.as_deref(), Some("7"));
        assert_eq!(whisper.data, json!({ "typing": true }));
    }

    #[test]
    fn decodes_control_messages() {
        assert_eq!(
            parse(r#"{"event":"pusher:ping","data":{}}"#).unwrap(),
            Incoming::Ping
        );
        assert_eq!(
            parse(r#"{"event":"pusher:error","data":{"code":4001,"message":"App key not in this cluster"}}"#)
                .unwrap(),
            Incoming::Error {
                code: Some(4001),
                message: "App key not in this cluster".into()
            }
        );
        assert_eq!(
            parse(r#"{"event":"pusher:subscription_error","channel":"private-a","data":{"type":"AuthError","error":"denied","status":403}}"#)
                .unwrap(),
            Incoming::SubscriptionError {
                channel: "private-a".into(),
                message: "denied".into()
            }
        );
        assert!(parse("not json").is_err());
    }

    #[test]
    fn decodes_presence_members() {
        let message = parse(r#"{"event":"pusher_internal:subscription_succeeded","channel":"presence-room","data":"{\"presence\":{\"ids\":[\"2\",1],\"hash\":{\"1\":{\"name\":\"Ada\"},\"2\":{\"name\":\"Alan\"}},\"count\":2}}"}"#).unwrap();
        assert_eq!(
            message,
            Incoming::SubscriptionSucceeded {
                channel: "presence-room".into(),
                members: vec![
                    Member {
                        id: "2".into(),
                        info: json!({ "name": "Alan" })
                    },
                    Member {
                        id: "1".into(),
                        info: json!({ "name": "Ada" })
                    },
                ],
            }
        );
        assert_eq!(
            parse(r#"{"event":"pusher_internal:member_added","channel":"presence-room","data":"{\"user_id\":3,\"user_info\":{\"name\":\"Grace\"}}"}"#).unwrap(),
            Incoming::MemberAdded {
                channel: "presence-room".into(),
                member: Member { id: "3".into(), info: json!({ "name": "Grace" }) },
            }
        );
        assert_eq!(
            parse(r#"{"event":"pusher_internal:member_removed","channel":"presence-room","data":"{\"user_id\":\"3\"}"}"#).unwrap(),
            Incoming::MemberRemoved { channel: "presence-room".into(), id: "3".into() }
        );
        // Private channels succeed without members.
        assert_eq!(
            parse(r#"{"event":"pusher_internal:subscription_succeeded","channel":"private-a","data":"{}"}"#).unwrap(),
            Incoming::SubscriptionSucceeded { channel: "private-a".into(), members: vec![] }
        );
    }

    #[test]
    fn decrypts_encrypted_payloads() {
        let key = [7; 32];
        let sealed = encrypt(&json!({ "id": 1 }), &key, &[9; 24]);
        assert_eq!(decrypt(&sealed, &key), Ok(json!({ "id": 1 })));
        assert!(decrypt(&sealed, &[8; 32]).is_err());
        assert!(decrypt(&json!({ "nonce": "AA==" }), &key).is_err());

        let auth = ChannelAuth {
            auth: "key:sig".into(),
            channel_data: None,
            shared_secret: Some(BASE64.encode(key)),
        };
        assert_eq!(auth.secret_key(), Some(key));
        assert!(is_encrypted("private-encrypted-orders.1"));
        assert!(!is_encrypted("private-orders.1"));
    }

    #[test]
    fn encodes_subscriptions() {
        let auth = ChannelAuth {
            auth: "key:sig".into(),
            channel_data: Some(r#"{"user_id":1}"#.into()),
            shared_secret: None,
        };
        let frame: Value = serde_json::from_str(&subscribe("presence-room", Some(&auth))).unwrap();
        assert_eq!(
            frame,
            json!({ "event": "pusher:subscribe", "data": {
                "channel": "presence-room", "auth": "key:sig", "channel_data": "{\"user_id\":1}"
            }})
        );
        assert_eq!(ErrorKind::from_code(Some(4201)), ErrorKind::Reconnect);
        assert!(needs_auth("private-orders.1"));
        assert!(!needs_auth("orders"));
    }
}
