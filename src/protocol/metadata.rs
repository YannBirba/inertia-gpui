//! The prop metadata carried by a page object.
//!
//! Mirrors `Metadata` in `inertia-laravel-rust` (`src/page.rs`). Every field is
//! optional on the wire, and unknown fields are ignored, so the client keeps
//! working against servers that add metadata.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How the client should treat the props of a page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    /// The top-level keys of the shared props.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_props: Vec<String>,
    /// The props to append to their client-side value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merge_props: Vec<String>,
    /// The props to prepend to their client-side value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prepend_props: Vec<String>,
    /// The props to deep merge with their client-side value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deep_merge_props: Vec<String>,
    /// The `prop.key` paths used to match items while merging.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub match_props_on: Vec<String>,
    /// The deferred props, by the group they're loaded in.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub deferred_props: IndexMap<String, Vec<String>>,
    /// The deferred props that failed to resolve and were rescued.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rescued_props: Vec<String>,
    /// The pagination state of infinite scroll props.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub scroll_props: IndexMap<String, ScrollState>,
    /// The props the client should remember across visits.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub once_props: IndexMap<String, OnceState>,
    /// The broadcast events that refresh live props, by prop path.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub live_props: IndexMap<String, LiveState>,
}

/// The pagination state of an infinite scroll prop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollState {
    /// The query string parameter holding the page.
    pub page_name: String,
    /// The previous page identifier, if any.
    #[serde(default)]
    pub previous_page: Option<Value>,
    /// The next page identifier, if any.
    #[serde(default)]
    pub next_page: Option<Value>,
    /// The current page identifier.
    #[serde(default)]
    pub current_page: Option<Value>,
    /// Whether the client should discard the pages it has loaded.
    #[serde(default)]
    pub reset: bool,
}

/// A prop the client should remember across visits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnceState {
    /// The path of the prop.
    pub prop: String,
    /// When the client should forget the prop, in milliseconds since the epoch.
    #[serde(default)]
    pub expires_at: Option<u64>,
}

/// The broadcast events that refresh a live prop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveState {
    /// The listeners, at most one per channel.
    #[serde(default)]
    pub listeners: Vec<LiveListener>,
    /// The minimum time between refreshes, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<u64>,
}

/// The broadcast events on a channel that refresh a live prop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveListener {
    /// The channel the events are broadcast on.
    pub channel: LiveChannel,
    /// The names the events are broadcast as.
    #[serde(default)]
    pub events: Vec<String>,
}

/// A broadcast channel, named without its `private-`/`presence-` prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChannel {
    /// The channel name, without a prefix.
    pub name: String,
    /// Who may subscribe to the channel.
    #[serde(rename = "type")]
    pub kind: ChannelType,
}

impl LiveChannel {
    /// The channel name as a Pusher-compatible server (Reverb) expects it.
    pub fn wire_name(&self) -> String {
        match self.kind {
            ChannelType::Public => self.name.clone(),
            ChannelType::Private => format!("private-{}", self.name),
            ChannelType::Presence => format!("presence-{}", self.name),
            ChannelType::EncryptedPrivate => format!("private-encrypted-{}", self.name),
        }
    }
}

/// The type of a [`LiveChannel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelType {
    /// Anyone may subscribe.
    Public,
    /// Only authorized users may subscribe.
    Private,
    /// Authorized users, who see who else is subscribed.
    Presence,
    /// Authorized users, with end-to-end encrypted messages.
    EncryptedPrivate,
}
