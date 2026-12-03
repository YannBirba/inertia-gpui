//! The Pusher channels protocol (version 7), as spoken by Laravel Reverb,
//! Soketi and Pusher. Messages only: no I/O.
//!
//! Every frame is a JSON object with an `event` name, an optional
//! `channel`, and `data`, which servers usually send as a JSON-encoded
//! string. [`parse`] decodes it either way.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The protocol version announced when connecting.
pub const PROTOCOL_VERSION: u8 = 7;

/// A message received from the server.
#[derive(Debug, Clone, PartialEq)]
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
pub struct BroadcastEvent {
    /// The channel, with its `private-`/`presence-` prefix.
    pub channel: String,
    /// The event name, as broadcast (`OrderUpdated`, `App\Events\OrderUpdated`...).
    pub event: String,
    /// The payload. On `private-encrypted-` channels it stays encrypted.
    pub data: Value,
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
}

#[derive(Deserialize)]
struct Frame {
    event: String,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    data: Value,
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
        "pusher_internal:subscription_succeeded" => Incoming::SubscriptionSucceeded { channel },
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
        }),
    })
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
            Incoming::Event(BroadcastEvent {
                channel: "private-orders.1".into(),
                event: "OrderUpdated".into(),
                data: json!({ "id": 1 }),
            })
        );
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
    fn encodes_subscriptions() {
        let auth = ChannelAuth {
            auth: "key:sig".into(),
            channel_data: Some(r#"{"user_id":1}"#.into()),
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
