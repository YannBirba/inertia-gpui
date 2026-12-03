//! Live props: which broadcast events refresh which props.
//!
//! This module turns the page's `liveProps` metadata into a subscription
//! plan and decides which partial reload an incoming event triggers. It
//! deliberately has no WebSocket client: connecting to Reverb (Pusher
//! protocol), authorizing private channels and receiving events is a
//! separate layer, planned after the MVP. Feed received events to
//! [`LiveSubscriptions::on_event`] and run the reloads it returns.

pub mod subscriptions;

pub use subscriptions::{LiveSubscriptions, Subscription};
