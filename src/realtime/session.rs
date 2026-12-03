//! The state of one Pusher connection, without I/O.
//!
//! [`PusherSession`] keeps the channels the page wants, tracks which ones
//! are subscribed on the current socket, and turns incoming frames and
//! channel changes into [`Action`]s: frames to send, channels to
//! authorize, events to deliver. The driver ([`super::Realtime`]) does the
//! I/O, which keeps this part deterministic and unit-tested.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::Value;

use super::pusher::{self, BroadcastEvent, ChannelAuth, ErrorKind, Incoming, Member};

/// A change of a presence channel's members, named like Laravel Echo's
/// `here`, `joining` and `leaving` callbacks.
#[derive(Debug, Clone, PartialEq)]
pub enum PresenceChange {
    /// Subscribed: everyone on the channel, this user included.
    Here(Vec<Member>),
    /// Someone joined.
    Joining(Member),
    /// Someone left.
    Leaving(Member),
}

/// Something the driver has to do.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Action {
    /// Send a text frame.
    Send(String),
    /// Ask the backend for credentials (`/broadcasting/auth`), then call
    /// [`PusherSession::authorized`].
    Authorize {
        /// The socket the credentials are for.
        socket_id: String,
        /// The channel.
        channel: String,
    },
    /// The connection is ready.
    Connected {
        /// The socket id.
        socket_id: String,
    },
    /// The server confirmed a subscription.
    Subscribed {
        /// The channel.
        channel: String,
    },
    /// A broadcast event on a subscribed channel (decrypted on
    /// `private-encrypted-` channels).
    Event(BroadcastEvent),
    /// The members of a presence channel changed.
    Presence {
        /// The channel.
        channel: String,
        /// What changed.
        change: PresenceChange,
    },
    /// A channel couldn't be subscribed to.
    SubscriptionFailed {
        /// The channel.
        channel: String,
        /// Why.
        error: String,
    },
    /// Close the socket and reconnect, after a backoff or not.
    Reconnect {
        /// Whether to wait before reconnecting.
        backoff: bool,
        /// Why.
        reason: String,
    },
    /// Close the socket for good: the server refused the application.
    Fatal(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelState {
    /// Waiting for the connection.
    Idle,
    /// Credentials requested.
    Authorizing,
    /// `pusher:subscribe` sent.
    Subscribing,
    /// Confirmed by the server.
    Subscribed,
    /// Refused; not retried on this socket.
    Failed,
}

/// The protocol state of a connection.
#[derive(Debug, Default)]
pub struct PusherSession {
    socket_id: Option<String>,
    activity_timeout: Option<u64>,
    channels: IndexMap<String, ChannelState>,
    /// Members of the subscribed presence channels, by id.
    members: HashMap<String, IndexMap<String, Value>>,
    /// Keys of the authorized `private-encrypted-` channels.
    secrets: HashMap<String, [u8; 32]>,
}

impl PusherSession {
    /// A session with no socket yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The socket id, once connected.
    pub fn socket_id(&self) -> Option<&str> {
        self.socket_id.as_deref()
    }

    /// The activity timeout the server asked for, in seconds.
    pub fn activity_timeout(&self) -> Option<u64> {
        self.activity_timeout
    }

    /// Whether a channel is subscribed on the current socket.
    pub fn is_subscribed(&self, channel: &str) -> bool {
        self.channels.get(channel) == Some(&ChannelState::Subscribed)
    }

    /// Send a client event to the other subscribers of a private or
    /// presence channel (Echo's `whisper`): `typing` goes out as
    /// `client-typing`. Nothing is sent while the channel isn't subscribed,
    /// like pusher-js.
    pub fn whisper(&self, channel: &str, event: &str, data: &serde_json::Value) -> Vec<Action> {
        if !pusher::accepts_client_events(channel) || !self.is_subscribed(channel) {
            tracing::debug!(
                channel,
                event,
                "whisper dropped: the channel isn't subscribed"
            );
            return Vec::new();
        }
        let event = if event.starts_with("client-") {
            event.to_owned()
        } else {
            format!("client-{event}")
        };
        vec![Action::Send(pusher::client_event(channel, &event, data))]
    }

    /// The members of a subscribed presence channel.
    pub fn members(&self, channel: &str) -> Vec<Member> {
        self.members
            .get(channel)
            .map(|members| {
                members
                    .iter()
                    .map(|(id, info)| Member {
                        id: id.clone(),
                        info: info.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The channels the page wants.
    pub fn channels(&self) -> impl Iterator<Item = &str> {
        self.channels.keys().map(String::as_str)
    }

    /// Replace the channels: subscribe to new ones, unsubscribe from the
    /// ones no longer wanted.
    pub fn set_channels<I, S>(&mut self, channels: I) -> Vec<Action>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let wanted: Vec<String> = channels.into_iter().map(Into::into).collect();
        let mut actions = Vec::new();

        let removed: Vec<String> = self
            .channels
            .keys()
            .filter(|channel| !wanted.contains(channel))
            .cloned()
            .collect();
        for channel in removed {
            let state = self.channels.shift_remove(&channel);
            self.members.remove(&channel);
            self.secrets.remove(&channel);
            if self.socket_id.is_some()
                && matches!(
                    state,
                    Some(ChannelState::Subscribing | ChannelState::Subscribed)
                )
            {
                actions.push(Action::Send(pusher::unsubscribe(&channel)));
            }
        }

        for channel in wanted {
            if !self.channels.contains_key(&channel) {
                self.channels.insert(channel.clone(), ChannelState::Idle);
                actions.extend(self.start(&channel));
            }
        }

        actions
    }

    /// Handle a text frame.
    pub fn receive(&mut self, text: &str) -> Vec<Action> {
        let message = match pusher::parse(text) {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!(%error, "ignoring an unreadable realtime frame");
                return Vec::new();
            }
        };

        match message {
            Incoming::ConnectionEstablished {
                socket_id,
                activity_timeout,
            } => {
                self.socket_id = Some(socket_id.clone());
                self.activity_timeout = activity_timeout;
                self.forget_socket();
                let mut actions = vec![Action::Connected { socket_id }];
                let channels: Vec<String> = self.channels.keys().cloned().collect();
                for channel in channels {
                    actions.extend(self.start(&channel));
                }
                actions
            }
            Incoming::Ping => vec![Action::Send(pusher::pong())],
            Incoming::Pong => Vec::new(),
            Incoming::SubscriptionSucceeded { channel, members } => {
                let Some(state) = self.channels.get_mut(&channel) else {
                    return Vec::new();
                };
                *state = ChannelState::Subscribed;
                let mut actions = vec![Action::Subscribed {
                    channel: channel.clone(),
                }];
                if channel.starts_with("presence-") {
                    self.members.insert(
                        channel.clone(),
                        members
                            .iter()
                            .map(|member| (member.id.clone(), member.info.clone()))
                            .collect(),
                    );
                    actions.push(Action::Presence {
                        channel,
                        change: PresenceChange::Here(members),
                    });
                }
                actions
            }
            Incoming::MemberAdded { channel, member } => match self.members.get_mut(&channel) {
                Some(members) => {
                    members.insert(member.id.clone(), member.info.clone());
                    vec![Action::Presence {
                        channel,
                        change: PresenceChange::Joining(member),
                    }]
                }
                None => Vec::new(),
            },
            Incoming::MemberRemoved { channel, id } => {
                match self
                    .members
                    .get_mut(&channel)
                    .and_then(|members| members.shift_remove(&id))
                {
                    Some(info) => vec![Action::Presence {
                        channel,
                        change: PresenceChange::Leaving(Member { id, info }),
                    }],
                    None => Vec::new(),
                }
            }
            Incoming::SubscriptionError { channel, message } => self.fail(&channel, message),
            // Reverb reports a refused subscription as error 4009 without
            // naming the channel, and keeps the connection open.
            Incoming::Error {
                code: Some(4009),
                message,
            } if self
                .channels
                .values()
                .any(|state| *state == ChannelState::Subscribing) =>
            {
                let pending: Vec<String> = self
                    .channels
                    .iter()
                    .filter(|(_, state)| **state == ChannelState::Subscribing)
                    .map(|(channel, _)| channel.clone())
                    .collect();
                pending
                    .iter()
                    .flat_map(|channel| self.fail(channel, message.clone()))
                    .collect()
            }
            Incoming::Error { code, message } => match ErrorKind::from_code(code) {
                ErrorKind::Fatal => vec![Action::Fatal(message)],
                ErrorKind::Backoff => vec![Action::Reconnect {
                    backoff: true,
                    reason: message,
                }],
                ErrorKind::Reconnect => vec![Action::Reconnect {
                    backoff: false,
                    reason: message,
                }],
                ErrorKind::Other => {
                    tracing::warn!(?code, message, "realtime server error");
                    Vec::new()
                }
            },
            Incoming::Event(mut event) => {
                if !self.channels.contains_key(&event.channel)
                    || event.event.starts_with("pusher_internal:")
                {
                    return Vec::new();
                }
                if pusher::is_encrypted(&event.channel) {
                    let Some(key) = self.secrets.get(&event.channel) else {
                        return Vec::new();
                    };
                    match pusher::decrypt(&event.data, key) {
                        Ok(data) => event.data = data,
                        Err(error) => {
                            tracing::warn!(
                                channel = event.channel,
                                event = event.event,
                                error,
                                "dropping an encrypted event"
                            );
                            return Vec::new();
                        }
                    }
                }
                vec![Action::Event(event)]
            }
        }
    }

    /// Hand over the credentials of a channel, or the reason they were
    /// refused. Ignored if the socket or the channels changed meanwhile.
    pub fn authorized(
        &mut self,
        socket_id: &str,
        channel: &str,
        auth: Result<ChannelAuth, String>,
    ) -> Vec<Action> {
        if self.socket_id.as_deref() != Some(socket_id)
            || self.channels.get(channel) != Some(&ChannelState::Authorizing)
        {
            return Vec::new();
        }
        match auth {
            Ok(auth) => {
                if pusher::is_encrypted(channel) {
                    let Some(key) = auth.secret_key() else {
                        return self.fail(
                            channel,
                            "the authorization of an encrypted channel has no valid shared secret"
                                .into(),
                        );
                    };
                    self.secrets.insert(channel.to_owned(), key);
                }
                self.channels
                    .insert(channel.to_owned(), ChannelState::Subscribing);
                vec![Action::Send(pusher::subscribe(channel, Some(&auth)))]
            }
            Err(error) => self.fail(channel, error),
        }
    }

    /// The socket closed: every channel is subscribed again on the next one.
    pub fn disconnected(&mut self) {
        self.socket_id = None;
        self.forget_socket();
    }

    /// Credentials and members belong to a socket.
    fn forget_socket(&mut self) {
        for state in self.channels.values_mut() {
            *state = ChannelState::Idle;
        }
        self.members.clear();
        self.secrets.clear();
    }

    fn start(&mut self, channel: &str) -> Vec<Action> {
        let Some(socket_id) = self.socket_id.clone() else {
            return Vec::new();
        };
        if pusher::needs_auth(channel) {
            self.channels
                .insert(channel.to_owned(), ChannelState::Authorizing);
            vec![Action::Authorize {
                socket_id,
                channel: channel.to_owned(),
            }]
        } else {
            self.channels
                .insert(channel.to_owned(), ChannelState::Subscribing);
            vec![Action::Send(pusher::subscribe(channel, None))]
        }
    }

    fn fail(&mut self, channel: &str, error: String) -> Vec<Action> {
        match self.channels.get_mut(channel) {
            Some(state) => {
                *state = ChannelState::Failed;
                vec![Action::SubscriptionFailed {
                    channel: channel.to_owned(),
                    error,
                }]
            }
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const CONNECTED: &str = r#"{"event":"pusher:connection_established","data":"{\"socket_id\":\"1.1\",\"activity_timeout\":30}"}"#;

    fn sends(actions: &[Action]) -> Vec<serde_json::Value> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Send(text) => Some(serde_json::from_str(text).unwrap()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn subscribes_once_connected() {
        let mut session = PusherSession::new();
        assert!(
            session
                .set_channels(["news", "private-orders.1"])
                .is_empty()
        );

        let actions = session.receive(CONNECTED);
        assert_eq!(
            actions[0],
            Action::Connected {
                socket_id: "1.1".into()
            }
        );
        assert_eq!(
            sends(&actions),
            [json!({ "event": "pusher:subscribe", "data": { "channel": "news" } })]
        );
        assert_eq!(
            actions[2],
            Action::Authorize {
                socket_id: "1.1".into(),
                channel: "private-orders.1".into()
            }
        );

        let actions = session.authorized(
            "1.1",
            "private-orders.1",
            Ok(ChannelAuth {
                auth: "key:sig".into(),
                channel_data: None,
                shared_secret: None,
            }),
        );
        assert_eq!(
            sends(&actions),
            [
                json!({ "event": "pusher:subscribe", "data": { "channel": "private-orders.1", "auth": "key:sig" } })
            ]
        );

        session.receive(
            r#"{"event":"pusher_internal:subscription_succeeded","channel":"private-orders.1","data":"{}"}"#,
        );
        assert!(session.is_subscribed("private-orders.1"));
    }

    #[test]
    fn delivers_events_of_wanted_channels_only() {
        let mut session = PusherSession::new();
        session.set_channels(["news"]);
        session.receive(CONNECTED);

        let actions = session.receive(r#"{"event":"Posted","channel":"news","data":"{\"id\":3}"}"#);
        assert_eq!(
            actions,
            [Action::Event(BroadcastEvent::new(
                "news",
                "Posted",
                json!({ "id": 3 })
            ))]
        );
        assert!(
            session
                .receive(r#"{"event":"Posted","channel":"other","data":"{}"}"#)
                .is_empty()
        );
        assert_eq!(
            sends(&session.receive(r#"{"event":"pusher:ping","data":{}}"#)),
            [json!({ "event": "pusher:pong", "data": {} })]
        );
    }

    #[test]
    fn follows_channel_changes() {
        let mut session = PusherSession::new();
        session.set_channels(["a"]);
        session.receive(CONNECTED);

        let actions = session.set_channels(["b"]);
        assert_eq!(
            sends(&actions),
            [
                json!({ "event": "pusher:unsubscribe", "data": { "channel": "a" } }),
                json!({ "event": "pusher:subscribe", "data": { "channel": "b" } }),
            ]
        );
        // Keeping a channel doesn't subscribe again.
        assert!(session.set_channels(["b"]).is_empty());
    }

    #[test]
    fn late_or_refused_credentials() {
        let mut session = PusherSession::new();
        session.set_channels(["private-a"]);
        session.receive(CONNECTED);

        // Credentials for an old socket are dropped.
        let auth = ChannelAuth {
            auth: "k:s".into(),
            channel_data: None,
            shared_secret: None,
        };
        assert!(
            session
                .authorized("0.9", "private-a", Ok(auth.clone()))
                .is_empty()
        );

        assert_eq!(
            session.authorized("1.1", "private-a", Err("403".into())),
            [Action::SubscriptionFailed {
                channel: "private-a".into(),
                error: "403".into()
            }]
        );
        // Not retried on the same socket...
        assert!(session.authorized("1.1", "private-a", Ok(auth)).is_empty());

        // ...but on the next one.
        session.disconnected();
        let actions = session.receive(CONNECTED);
        assert!(actions.contains(&Action::Authorize {
            socket_id: "1.1".into(),
            channel: "private-a".into()
        }));
    }

    #[test]
    fn errors_drive_reconnection() {
        let mut session = PusherSession::new();
        assert_eq!(
            session.receive(r#"{"event":"pusher:error","data":{"code":4001,"message":"no app"}}"#),
            [Action::Fatal("no app".into())]
        );
        assert_eq!(
            session.receive(r#"{"event":"pusher:error","data":{"code":4201,"message":"pong"}}"#),
            [Action::Reconnect {
                backoff: false,
                reason: "pong".into()
            }]
        );

        // Reverb's refused subscription.
        session.set_channels(["private-a"]);
        session.receive(CONNECTED);
        session.authorized(
            "1.1",
            "private-a",
            Ok(ChannelAuth {
                auth: "k:bad".into(),
                channel_data: None,
                shared_secret: None,
            }),
        );
        assert_eq!(
            session.receive(r#"{"event":"pusher:error","data":{"code":4009,"message":"Connection is unauthorized"}}"#),
            [Action::SubscriptionFailed {
                channel: "private-a".into(),
                error: "Connection is unauthorized".into()
            }]
        );
    }

    fn connected_session(channels: &[&str]) -> PusherSession {
        let mut session = PusherSession::new();
        session.set_channels(channels.iter().copied());
        session.receive(
            r#"{"event":"pusher:connection_established","data":"{\"socket_id\":\"1.1\"}"}"#,
        );
        session
    }

    #[test]
    fn whispers_go_on_subscribed_private_and_presence_channels_only() {
        let mut session = connected_session(&["private-chat", "news"]);
        let data = json!({ "name": "Ada" });

        // Not subscribed yet: dropped.
        assert!(session.whisper("private-chat", "typing", &data).is_empty());

        session.authorized(
            "1.1",
            "private-chat",
            Ok(ChannelAuth {
                auth: "k:s".into(),
                channel_data: None,
                shared_secret: None,
            }),
        );
        session.receive(
            r#"{"event":"pusher_internal:subscription_succeeded","channel":"private-chat","data":"{}"}"#,
        );
        assert_eq!(
            sends(&session.whisper("private-chat", "typing", &data)),
            [
                json!({ "event": "client-typing", "channel": "private-chat", "data": { "name": "Ada" } })
            ]
        );
        // Already prefixed: kept as is.
        assert_eq!(
            sends(&session.whisper("private-chat", "client-typing", &data))[0]["event"],
            "client-typing"
        );

        // Public channels never accept them.
        session.receive(
            r#"{"event":"pusher_internal:subscription_succeeded","channel":"news","data":"{}"}"#,
        );
        assert!(session.whisper("news", "typing", &data).is_empty());
    }

    #[test]
    fn presence_channels_track_their_members() {
        let mut session = connected_session(&["presence-room"]);
        session.authorized(
            "1.1",
            "presence-room",
            Ok(ChannelAuth {
                auth: "k:s".into(),
                channel_data: Some(r#"{"user_id":1}"#.into()),
                shared_secret: None,
            }),
        );

        let actions = session.receive(r#"{"event":"pusher_internal:subscription_succeeded","channel":"presence-room","data":"{\"presence\":{\"ids\":[1],\"hash\":{\"1\":{\"name\":\"Ada\"}},\"count\":1}}"}"#);
        let ada = Member {
            id: "1".into(),
            info: serde_json::json!({ "name": "Ada" }),
        };
        assert_eq!(
            actions[1],
            Action::Presence {
                channel: "presence-room".into(),
                change: PresenceChange::Here(vec![ada.clone()])
            }
        );

        let actions = session.receive(r#"{"event":"pusher_internal:member_added","channel":"presence-room","data":"{\"user_id\":2,\"user_info\":{\"name\":\"Alan\"}}"}"#);
        let alan = Member {
            id: "2".into(),
            info: serde_json::json!({ "name": "Alan" }),
        };
        assert_eq!(
            actions,
            [Action::Presence {
                channel: "presence-room".into(),
                change: PresenceChange::Joining(alan.clone())
            }]
        );
        assert_eq!(
            session.members("presence-room"),
            [ada.clone(), alan.clone()]
        );

        // Leaving carries the member's info, remembered from when they joined.
        let actions = session.receive(r#"{"event":"pusher_internal:member_removed","channel":"presence-room","data":"{\"user_id\":\"2\"}"}"#);
        assert_eq!(
            actions,
            [Action::Presence {
                channel: "presence-room".into(),
                change: PresenceChange::Leaving(alan)
            }]
        );
        assert_eq!(session.members("presence-room"), [ada]);

        // Members belong to the socket.
        session.disconnected();
        assert!(session.members("presence-room").is_empty());
    }

    #[test]
    fn encrypted_channels_deliver_decrypted_events() {
        use base64::Engine;

        let key = [5; 32];
        let mut session =
            connected_session(&["private-encrypted-orders.1", "private-encrypted-other"]);
        session.authorized(
            "1.1",
            "private-encrypted-orders.1",
            Ok(ChannelAuth {
                auth: "k:s".into(),
                channel_data: None,
                shared_secret: Some(base64::engine::general_purpose::STANDARD.encode(key)),
            }),
        );
        // Without a shared secret, the channel is refused.
        let refused = session.authorized(
            "1.1",
            "private-encrypted-other",
            Ok(ChannelAuth {
                auth: "k:s".into(),
                channel_data: None,
                shared_secret: None,
            }),
        );
        assert!(matches!(refused[0], Action::SubscriptionFailed { .. }));

        let frame = |data: serde_json::Value| {
            serde_json::json!({ "event": "OrderUpdated", "channel": "private-encrypted-orders.1", "data": data.to_string() }).to_string()
        };
        let sealed = pusher::encrypt(&serde_json::json!({ "status": "shipped" }), &key, &[1; 24]);
        let actions = session.receive(&frame(sealed));
        assert_eq!(
            actions,
            [Action::Event(BroadcastEvent::new(
                "private-encrypted-orders.1",
                "OrderUpdated",
                serde_json::json!({ "status": "shipped" })
            ))]
        );

        // Another key: dropped.
        let forged = pusher::encrypt(&serde_json::json!({ "status": "lost" }), &[6; 32], &[1; 24]);
        assert!(session.receive(&frame(forged)).is_empty());
    }
}
