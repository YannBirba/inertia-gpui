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
    /// Whether the server wrapped integers outside JavaScript's safe range
    /// in `{"$bigint": "..."}` markers. [`Page::from_json`] turns them back
    /// into numbers.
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
    ///
    /// With `preserveBigIntegers`, the `{"$bigint": "..."}` markers in the
    /// props and the flash data become plain JSON numbers again (Rust reads
    /// 64-bit integers exactly), so `page.prop::<u64>("order.id")` works
    /// whatever the size of the id.
    pub fn from_json(body: &[u8]) -> Result<Self, serde_json::Error> {
        let mut page: Self = serde_json::from_slice(body)?;
        if page.preserve_big_integers {
            page.revive_big_integers();
        }
        Ok(page)
    }

    /// Turn `{"$bigint": "..."}` markers in the props and the flash data
    /// into numbers. Integers that don't fit in 64 bits keep their marker:
    /// read them with [`big_integer`].
    pub fn revive_big_integers(&mut self) {
        for value in self.props.values_mut().chain(self.flash.values_mut()) {
            revive(value);
        }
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

fn revive(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.len() == 1
                && let Some(Value::String(digits)) = map.get("$bigint")
            {
                let number = digits
                    .parse::<u64>()
                    .map(Value::from)
                    .or_else(|_| digits.parse::<i64>().map(Value::from));
                if let Ok(number) = number {
                    *value = number;
                }
                return;
            }
            map.values_mut().for_each(revive);
        }
        Value::Array(items) => items.iter_mut().for_each(revive),
        _ => {}
    }
}

/// Read an integer of up to 128 bits: a `{"$bigint": "<digits>"}` marker
/// (as kept by [`Page::revive_big_integers`] for integers beyond 64 bits)
/// or a plain JSON number.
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parse(body: Value) -> Page {
        Page::from_json(body.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn big_integer_markers_become_numbers() {
        let page = parse(json!({
            "component": "Orders/Show", "url": "/orders/1", "version": "1",
            "preserveBigIntegers": true,
            "props": {
                "order": { "id": { "$bigint": "9007199254740993" }, "lines": [{ "sku": { "$bigint": "18446744073709551615" } }] },
                "balance": { "$bigint": "-9007199254740993" },
                "huge": { "$bigint": "170141183460469231731687303715884105727" },
                "tagged": { "$bigint": "1", "label": "kept" },
            },
            "flash": { "refund": { "$bigint": "9007199254740995" } },
        }));

        assert_eq!(
            page.prop::<u64>("order.id").unwrap().unwrap(),
            9_007_199_254_740_993
        );
        assert_eq!(
            page.prop::<u64>("order.lines.0.sku").unwrap().unwrap(),
            u64::MAX
        );
        assert_eq!(
            page.prop::<i64>("balance").unwrap().unwrap(),
            -9_007_199_254_740_993
        );
        assert_eq!(page.flash["refund"], json!(9_007_199_254_740_995_u64));
        // Beyond 64 bits: the marker stays, `big_integer` reads it.
        assert_eq!(big_integer(&page.props["huge"]), Some(i128::MAX));
        // Not a marker: an object that happens to have the key.
        assert_eq!(
            page.props["tagged"],
            json!({ "$bigint": "1", "label": "kept" })
        );
    }

    #[test]
    fn markers_are_left_alone_without_the_flag() {
        let page = parse(json!({
            "component": "Orders/Show", "url": "/orders/1", "version": "1",
            "props": { "id": { "$bigint": "9007199254740993" } },
        }));

        assert_eq!(page.props["id"], json!({ "$bigint": "9007199254740993" }));
        assert_eq!(big_integer(&page.props["id"]), Some(9_007_199_254_740_993));
    }
}
