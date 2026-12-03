//! Live props over WebSockets.
//!
//! - [`LiveSubscriptions`] turns a page's `liveProps` into the channels to
//!   listen to, and an incoming event into the (throttled) partial reload
//!   to run,
//! - [`pusher`] and [`PusherSession`] implement the Pusher protocol spoken
//!   by Laravel Reverb, without I/O,
//! - [`Realtime`] runs the connection: WebSocket through a [`Connector`]
//!   ([`TungsteniteConnector`] with the `websocket` feature), channel
//!   authorization through the backend (`/broadcasting/auth`, with the
//!   session's cookies and CSRF token), pings and reconnection.
//!
//! This layer is separate from the HTTP transport. With the `gpui` feature,
//! `InertiaApp::connect_realtime` wires it to the pages.

mod driver;
pub mod pusher;
pub mod session;
pub mod subscriptions;
#[cfg(feature = "websocket")]
mod websocket;

pub use driver::{
    Connector, Realtime, RealtimeConfig, RealtimeError, RealtimeEvent, Socket, WhisperError,
};
pub use pusher::{BroadcastEvent, ChannelAuth, Member};
pub use session::{PresenceChange, PusherSession};
pub use subscriptions::{LiveSubscriptions, Subscription};
#[cfg(feature = "websocket")]
pub use websocket::TungsteniteConnector;
