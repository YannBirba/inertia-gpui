//! The state of one Pusher connection, without I/O.
//!
//! [`PusherSession`] keeps the channels the page wants, tracks which ones
//! are subscribed on the current socket, and turns incoming frames and
//! channel changes into [`Action`]s: frames to send, channels to
//! authorize, events to deliver. The driver ([`super::Realtime`]) does the
//! I/O, which keeps this part deterministic and unit-tested.

use indexmap::IndexMap;

use super::pusher::{self, BroadcastEvent, ChannelAuth, ErrorKind, Incoming};

/// Something the driver has to do.
#[derive(Debug, Clone, PartialEq)]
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
    /// A broadcast event on a subscribed channel.
    Event(BroadcastEvent),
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
                for state in self.channels.values_mut() {
                    *state = ChannelState::Idle;
                }
                let mut actions = vec![Action::Connected { socket_id }];
                let channels: Vec<String> = self.channels.keys().cloned().collect();
                for channel in channels {
                    actions.extend(self.start(&channel));
                }
                actions
            }
            Incoming::Ping => vec![Action::Send(pusher::pong())],
            Incoming::Pong => Vec::new(),
            Incoming::SubscriptionSucceeded { channel } => match self.channels.get_mut(&channel) {
                Some(state) => {
                    *state = ChannelState::Subscribed;
                    vec![Action::Subscribed { channel }]
                }
                None => Vec::new(),
            },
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
            Incoming::Event(event) => {
                if self.channels.contains_key(&event.channel)
                    && !event.event.starts_with("pusher_internal:")
                {
                    vec![Action::Event(event)]
                } else {
                    Vec::new()
                }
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
        for state in self.channels.values_mut() {
            *state = ChannelState::Idle;
        }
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
            [Action::Event(BroadcastEvent {
                channel: "news".into(),
                event: "Posted".into(),
                data: json!({ "id": 3 }),
            })]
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
}
