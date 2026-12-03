//! The realtime connection: a WebSocket to a Pusher-compatible server
//! (Laravel Reverb, Soketi, Pusher), channel authorization through the
//! backend, and reconnection.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use futures_timer::Delay;
use url::Url;

use super::pusher::{self, BroadcastEvent, ChannelAuth};
use super::session::{Action, PresenceChange, PusherSession};
use super::subscriptions::LiveSubscriptions;
use crate::navigation::Client;
use crate::protocol::Page;
use crate::transport::{Body, Method};

/// Realtime connection settings.
#[derive(Debug, Clone)]
pub struct RealtimeConfig {
    /// The WebSocket endpoint, application key included
    /// (`wss://ws.example.com/app/{key}?protocol=7`).
    pub url: Url,
    /// The backend's channel authorization endpoint, relative to its base URL.
    pub auth_endpoint: String,
    /// The first reconnection delay; it doubles up to `reconnect_max`.
    pub reconnect_min: Duration,
    /// The longest reconnection delay.
    pub reconnect_max: Duration,
    /// Silence after which the client pings, until the server says otherwise.
    pub activity_timeout: Duration,
    /// How long to wait for the answer to a ping before reconnecting.
    pub pong_timeout: Duration,
}

impl RealtimeConfig {
    /// Settings for a WebSocket endpoint URL.
    pub fn new(url: Url) -> Self {
        Self {
            url,
            auth_endpoint: "/broadcasting/auth".into(),
            reconnect_min: Duration::from_secs(1),
            reconnect_max: Duration::from_secs(30),
            activity_timeout: Duration::from_secs(120),
            pong_timeout: Duration::from_secs(30),
        }
    }

    /// Settings for a Reverb (or any Pusher-compatible) server:
    /// `server` is `ws://host:port` or `wss://host`, `app_key` is
    /// `REVERB_APP_KEY`.
    pub fn reverb(server: &str, app_key: &str) -> Result<Self, url::ParseError> {
        let mut url = Url::parse(server)?;
        url.path_segments_mut()
            .map_err(|_| url::ParseError::RelativeUrlWithCannotBeABaseBase)?
            .pop_if_empty()
            .extend(["app", app_key]);
        url.query_pairs_mut()
            .append_pair("protocol", &pusher::PROTOCOL_VERSION.to_string())
            .append_pair("client", "inertia-gpui")
            .append_pair("version", env!("CARGO_PKG_VERSION"))
            .append_pair("flash", "false");
        Ok(Self::new(url))
    }

    /// Use another authorization endpoint.
    pub fn auth_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.auth_endpoint = endpoint.into();
        self
    }

    fn backoff(&self, attempt: u32) -> Duration {
        self.reconnect_min
            .saturating_mul(2u32.saturating_pow(attempt.min(16)))
            .min(self.reconnect_max)
    }
}

/// Why a WebSocket couldn't be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RealtimeError {
    /// The server couldn't be reached or refused the handshake.
    #[error("could not connect: {0}")]
    Connect(String),
}

/// An open WebSocket, as text frames. Dropping `outgoing` closes it; the
/// end of `incoming` means it closed.
#[derive(Debug)]
pub struct Socket {
    /// Frames to send.
    pub outgoing: UnboundedSender<String>,
    /// Frames received.
    pub incoming: UnboundedReceiver<String>,
}

/// Opens WebSockets. [`super::TungsteniteConnector`] is the default
/// (feature `websocket`); tests script their own.
pub trait Connector: Send + Sync + 'static {
    /// Open a WebSocket.
    fn connect(&self, url: &Url) -> BoxFuture<'static, Result<Socket, RealtimeError>>;
}

/// What happens on the realtime connection.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RealtimeEvent {
    /// Connected (again): channels are being subscribed.
    Connected {
        /// The socket id.
        socket_id: String,
    },
    /// The connection dropped; the driver reconnects.
    Disconnected {
        /// Why.
        reason: String,
    },
    /// A channel is subscribed: its events will arrive.
    Subscribed {
        /// The channel.
        channel: String,
    },
    /// A broadcast event on one of the page's channels (decrypted on
    /// `private-encrypted-` channels).
    Broadcast(BroadcastEvent),
    /// The members of a presence channel changed: everyone on subscribing
    /// ([`PresenceChange::Here`]), then each arrival and departure.
    Presence {
        /// The channel.
        channel: String,
        /// What changed.
        change: PresenceChange,
    },
    /// A channel was refused (authorization failed...).
    SubscriptionFailed {
        /// The channel.
        channel: String,
        /// Why.
        error: String,
    },
    /// The server refused the application (wrong key...): the driver stopped.
    Closed {
        /// Why.
        reason: String,
    },
}

enum Command {
    Channels(Vec<String>),
    Whisper {
        channel: String,
        event: String,
        data: serde_json::Value,
    },
}

/// Why a client event can't be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WhisperError {
    /// Client events only go on private and presence channels, never on
    /// public or encrypted ones (the Pusher protocol's rule).
    #[error("client events can't be sent on `{0}`: only private and presence channels accept them")]
    ChannelRefusesClientEvents(String),
    /// The connection's driver stopped.
    #[error("the realtime connection stopped")]
    Stopped,
}

/// A handle on the realtime connection. Cheap to clone; the driver stops
/// once every handle is dropped.
#[derive(Debug, Clone)]
pub struct Realtime {
    commands: UnboundedSender<Command>,
    channels: Arc<Mutex<Channels>>,
}

/// The channels asked for: the followed ones (live props) and the joined ones.
#[derive(Debug, Default)]
struct Channels {
    followed: Vec<String>,
    joined: Vec<String>,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Command::Channels(channels) => f.debug_tuple("Channels").field(channels).finish(),
            Command::Whisper { channel, event, .. } => f
                .debug_struct("Whisper")
                .field("channel", channel)
                .field("event", event)
                .finish_non_exhaustive(),
        }
    }
}

impl Realtime {
    /// Create a connection. Returns the handle, the events, and the driver
    /// future, to spawn on any executor (it uses no runtime of its own;
    /// the connector does the I/O). Nothing connects until the driver runs.
    ///
    /// Private and presence channels are authorized by `client`, with the
    /// session's cookies and CSRF token, like Laravel Echo does.
    pub fn new(
        config: RealtimeConfig,
        client: Client,
        connector: impl Connector,
    ) -> (
        Self,
        UnboundedReceiver<RealtimeEvent>,
        impl Future<Output = ()> + Send + 'static,
    ) {
        let (commands, receiver) = mpsc::unbounded();
        let (events, events_receiver) = mpsc::unbounded();
        let driver = drive(config, client, connector, receiver, events);
        let realtime = Self {
            commands,
            channels: Arc::default(),
        };
        (realtime, events_receiver, driver)
    }

    /// Listen to these channels (wire names: `private-orders.1`), replacing
    /// the ones set before. Channels added with [`Realtime::join`] stay.
    pub fn set_channels<I, S>(&self, channels: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.update(|state| state.followed = channels.into_iter().map(Into::into).collect());
    }

    /// Also listen to a channel, whatever the page: a presence channel
    /// (`presence-chat`) to know who's online, a channel the app handles
    /// itself... Until [`Realtime::leave`].
    pub fn join(&self, channel: impl Into<String>) {
        let channel = channel.into();
        self.update(|state| {
            if !state.joined.contains(&channel) {
                state.joined.push(channel);
            }
        });
    }

    /// Stop listening to a channel added with [`Realtime::join`].
    pub fn leave(&self, channel: &str) {
        self.update(|state| state.joined.retain(|joined| joined != channel));
    }

    fn update(&self, change: impl FnOnce(&mut Channels)) {
        let mut state = self
            .channels
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        change(&mut state);
        let mut channels = state.followed.clone();
        for channel in &state.joined {
            if !channels.contains(channel) {
                channels.push(channel.clone());
            }
        }
        // Sent under the lock, so concurrent updates arrive in order.
        let _ = self.commands.unbounded_send(Command::Channels(channels));
    }

    /// Send a client event to the other subscribers of a private or presence
    /// channel, like Echo's `whisper`: `whisper("presence-chat", "typing",
    /// json!({"name": "Ada"}))` sends `client-typing`. Others receive it as a
    /// [`RealtimeEvent::Broadcast`] ([`super::BroadcastEvent::is_client_event`]).
    ///
    /// It's dropped while the channel isn't subscribed yet, like pusher-js.
    /// The server must accept client events (Reverb: `accept_client_events_from`).
    pub fn whisper(
        &self,
        channel: impl Into<String>,
        event: impl Into<String>,
        data: serde_json::Value,
    ) -> Result<(), WhisperError> {
        let channel = channel.into();
        if !pusher::accepts_client_events(&channel) {
            return Err(WhisperError::ChannelRefusesClientEvents(channel));
        }
        self.commands
            .unbounded_send(Command::Whisper {
                channel,
                event: event.into(),
                data,
            })
            .map_err(|_| WhisperError::Stopped)
    }

    /// Listen to the channels of a page's live props (none if it has none).
    pub fn follow(&self, page: &Page) {
        self.follow_plan(&LiveSubscriptions::for_page(page));
    }

    /// Listen to the channels of a subscription plan.
    pub fn follow_plan(&self, plan: &LiveSubscriptions) {
        self.set_channels(plan.subscriptions().map(|sub| sub.channel.clone()));
    }

    /// Whether the driver is still running.
    pub fn is_running(&self) -> bool {
        !self.commands.is_closed()
    }
}

enum Outcome {
    Stop,
    Fatal(String),
    Reconnect { backoff: bool, reason: String },
}

type AuthResult = (String, String, Result<ChannelAuth, String>);

async fn drive(
    config: RealtimeConfig,
    client: Client,
    connector: impl Connector,
    mut commands: UnboundedReceiver<Command>,
    events: UnboundedSender<RealtimeEvent>,
) {
    let mut session = PusherSession::new();
    let mut attempt = 0u32;

    loop {
        // Connect, following channel changes meanwhile.
        let mut connect = connector.connect(&config.url).fuse();
        let socket = loop {
            futures::select! {
                result = connect => break result,
                command = commands.next() => match command {
                    Some(Command::Channels(channels)) => { session.set_channels(channels); }
                    // Not connected: dropped, like pusher-js.
                    Some(Command::Whisper { .. }) => {}
                    None => return,
                },
            }
        };

        let outcome = match socket {
            Ok(socket) => {
                run_socket(
                    &config,
                    &client,
                    &mut session,
                    socket,
                    &mut commands,
                    &events,
                    &mut attempt,
                )
                .await
            }
            Err(error) => Outcome::Reconnect {
                backoff: true,
                reason: error.to_string(),
            },
        };
        session.disconnected();

        match outcome {
            Outcome::Stop => return,
            Outcome::Fatal(reason) => {
                tracing::error!(reason, "the realtime server refused the connection");
                let _ = events.unbounded_send(RealtimeEvent::Closed { reason });
                return;
            }
            Outcome::Reconnect { backoff, reason } => {
                tracing::info!(reason, "realtime connection lost");
                if events
                    .unbounded_send(RealtimeEvent::Disconnected { reason })
                    .is_err()
                {
                    return;
                }
                if backoff {
                    let mut delay = Delay::new(config.backoff(attempt)).fuse();
                    attempt = attempt.saturating_add(1);
                    loop {
                        futures::select! {
                            () = delay => break,
                            command = commands.next() => match command {
                                Some(Command::Channels(channels)) => { session.set_channels(channels); }
                                Some(Command::Whisper { .. }) => {}
                                None => return,
                            },
                        }
                    }
                }
            }
        }
    }
}

async fn run_socket(
    config: &RealtimeConfig,
    client: &Client,
    session: &mut PusherSession,
    socket: Socket,
    commands: &mut UnboundedReceiver<Command>,
    events: &UnboundedSender<RealtimeEvent>,
    attempt: &mut u32,
) -> Outcome {
    let Socket {
        outgoing,
        mut incoming,
    } = socket;
    let mut auths: FuturesUnordered<BoxFuture<'static, AuthResult>> = FuturesUnordered::new();
    let mut activity = config.activity_timeout;
    let mut timer = Delay::new(activity).fuse();
    let mut awaiting_pong = false;

    loop {
        let actions = futures::select! {
            frame = incoming.next() => match frame {
                Some(text) => {
                    awaiting_pong = false;
                    timer = Delay::new(activity).fuse();
                    session.receive(&text)
                }
                None => return Outcome::Reconnect { backoff: true, reason: "the socket closed".into() },
            },
            command = commands.next() => match command {
                Some(Command::Channels(channels)) => session.set_channels(channels),
                Some(Command::Whisper { channel, event, data }) => session.whisper(&channel, &event, &data),
                None => return Outcome::Stop,
            },
            (socket_id, channel, auth) = auths.select_next_some() => {
                session.authorized(&socket_id, &channel, auth)
            }
            () = timer => {
                if awaiting_pong {
                    return Outcome::Reconnect { backoff: false, reason: "no answer to ping".into() };
                }
                awaiting_pong = true;
                timer = Delay::new(config.pong_timeout).fuse();
                vec![Action::Send(pusher::ping())]
            }
        };

        for action in actions {
            match action {
                Action::Send(text) => {
                    if outgoing.unbounded_send(text).is_err() {
                        return Outcome::Reconnect {
                            backoff: true,
                            reason: "the socket closed".into(),
                        };
                    }
                }
                Action::Authorize { socket_id, channel } => {
                    auths
                        .push(authorize(client, &config.auth_endpoint, socket_id, channel).boxed());
                }
                Action::Connected { socket_id } => {
                    *attempt = 0;
                    if let Some(seconds) = session.activity_timeout() {
                        activity = Duration::from_secs(seconds.max(1)).min(config.activity_timeout);
                        timer = Delay::new(activity).fuse();
                    }
                    if events
                        .unbounded_send(RealtimeEvent::Connected { socket_id })
                        .is_err()
                    {
                        return Outcome::Stop;
                    }
                }
                Action::Subscribed { channel } => {
                    if events
                        .unbounded_send(RealtimeEvent::Subscribed { channel })
                        .is_err()
                    {
                        return Outcome::Stop;
                    }
                }
                Action::Event(event) => {
                    if events
                        .unbounded_send(RealtimeEvent::Broadcast(event))
                        .is_err()
                    {
                        return Outcome::Stop;
                    }
                }
                Action::Presence { channel, change } => {
                    if events
                        .unbounded_send(RealtimeEvent::Presence { channel, change })
                        .is_err()
                    {
                        return Outcome::Stop;
                    }
                }
                Action::SubscriptionFailed { channel, error } => {
                    tracing::warn!(channel, error, "realtime subscription refused");
                    if events
                        .unbounded_send(RealtimeEvent::SubscriptionFailed { channel, error })
                        .is_err()
                    {
                        return Outcome::Stop;
                    }
                }
                Action::Reconnect { backoff, reason } => {
                    return Outcome::Reconnect { backoff, reason };
                }
                Action::Fatal(reason) => return Outcome::Fatal(reason),
            }
        }
    }
}

/// Ask the backend for a channel's credentials, like Laravel Echo:
/// a form-encoded `POST` with the socket id and the channel name.
fn authorize(
    client: &Client,
    endpoint: &str,
    socket_id: String,
    channel: String,
) -> impl Future<Output = AuthResult> + Send + use<> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("socket_id", &socket_id)
        .append_pair("channel_name", &channel)
        .finish();
    let request = client.request(
        Method::Post,
        endpoint,
        Some(Body {
            content_type: "application/x-www-form-urlencoded".into(),
            bytes: body.into_bytes(),
        }),
        Vec::new(),
    );

    async move {
        let result = match request.await {
            Ok(response) if response.status == 200 => {
                serde_json::from_slice::<ChannelAuth>(&response.body)
                    .map_err(|error| format!("invalid authorization response: {error}"))
            }
            Ok(response) => Err(format!("authorization refused (HTTP {})", response.status)),
            Err(error) => Err(error.to_string()),
        };
        (socket_id, channel, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_reverb_urls() {
        let config = RealtimeConfig::reverb("ws://127.0.0.1:8080", "app-key").unwrap();
        assert_eq!(
            config.url.as_str(),
            format!(
                "ws://127.0.0.1:8080/app/app-key?protocol=7&client=inertia-gpui&version={}&flash=false",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn backs_off_exponentially() {
        let config = RealtimeConfig::reverb("wss://ws.example.com", "k").unwrap();
        assert_eq!(config.backoff(0), Duration::from_secs(1));
        assert_eq!(config.backoff(3), Duration::from_secs(8));
        assert_eq!(config.backoff(30), Duration::from_secs(30));
    }
}
