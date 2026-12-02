//! The page object: the JSON document that drives the client.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::metadata::Metadata;
use crate::props::path;

/// An Inertia page object, as returned by the server for an Inertia visit.
///
/// Props stay generic JSON ([`serde_json::Value`]) so the client can merge
/// them without knowing their shape; pages read them typed with
/// [`Page::prop`] or [`Page::props_as`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    /// The page component name, such as `Users/Index`.
    pub component: String,
    /// The props.
    #[serde(default)]
    pub props: Map<String, Value>,
    /// The page URL: path, query string and fragment.
    pub url: String,
    /// The server's asset version.
    #[serde(default, deserialize_with = "version")]
    pub version: Option<String>,
    /// How the client should treat the props.
    #[serde(flatten)]
    pub metadata: Metadata,
    /// Whether `{"$bigint": "..."}` markers carry integers outside the safe range.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preserve_big_integers: bool,
    /// Whether the client should clear its history.
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_history: bool,
    /// Whether the client should encrypt this page in its history.
    #[serde(default, skip_serializing_if = "is_false")]
    pub encrypt_history: bool,
    /// One-time data that isn't kept in the history.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub flash: Map<String, Value>,
    /// Whether the client should keep the URL fragment across a redirect.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preserve_fragment: bool,
}

impl Page {
    /// Parse a page object from a response body.
    pub fn from_json(body: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(body)
    }

    /// A prop by its dotted path (`user.name`, `users.0.id`).
    pub fn get(&self, path: &str) -> Option<&Value> {
        path::get(&self.props, path)
    }

    /// Deserialize a prop by its dotted path. Returns `None` when it is
    /// missing (for example a deferred prop that isn't loaded yet).
    pub fn prop<T: DeserializeOwned>(&self, path: &str) -> Option<Result<T, serde_json::Error>> {
        self.get(path).map(|value| T::deserialize(value))
    }

    /// Deserialize all props into a typed struct.
    pub fn props_as<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(&Value::Object(self.props.clone()))
    }

    /// The `errors` prop, empty when absent.
    pub fn errors(&self) -> crate::forms::Errors {
        self.props
            .get("errors")
            .map(crate::forms::Errors::from_value)
            .unwrap_or_default()
    }

    /// Whether a deferred prop group is still waiting to be loaded.
    pub fn is_deferred_pending(&self, prop: &str) -> bool {
        self.metadata
            .deferred_props
            .values()
            .flatten()
            .any(|deferred| deferred == prop)
            && self.get(prop).is_none()
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

/// The server sends the version as a string, but older adapters send `null`
/// or a number.
fn version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Null => None,
        Value::String(version) => Some(version),
        other => Some(other.to_string()),
    })
}

/// Read a `{"$bigint": "<digits>"}` marker, as sent for integers outside the
/// JavaScript safe range when the page has `preserveBigIntegers`.
///
/// Plain JSON numbers are accepted too, so callers don't need to care which
/// form the server used.
pub fn big_integer(value: &Value) -> Option<i128> {
    match value {
        Value::Object(map) if map.len() == 1 => map.get("$bigint")?.as_str()?.parse().ok(),
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from)),
        _ => None,
    }
}
