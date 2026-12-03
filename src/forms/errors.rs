//! Validation errors, as shared by the server in the `errors` prop.

use indexmap::IndexMap;
use serde_json::Value;

/// Validation messages by field (`email`, `items.1.name`).
///
/// The server sends the first message per field by default, or every
/// message as an array; both are accepted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Errors {
    fields: IndexMap<String, Vec<String>>,
}

impl Errors {
    /// No errors.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read errors from the `errors` prop (or one error bag of it). Nested
    /// objects (other error bags) are skipped.
    pub fn from_value(value: &Value) -> Self {
        let mut errors = Self::default();
        if let Value::Object(fields) = value {
            for (field, messages) in fields {
                let messages: Vec<String> = match messages {
                    Value::String(message) => vec![message.clone()],
                    Value::Array(items) => items
                        .iter()
                        .filter_map(|m| m.as_str().map(str::to_owned))
                        .collect(),
                    _ => continue,
                };
                if !messages.is_empty() {
                    errors.fields.insert(field.clone(), messages);
                }
            }
        }
        errors
    }

    /// Whether there are no errors.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The number of fields with errors.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether a field has errors.
    pub fn has(&self, field: &str) -> bool {
        self.fields.contains_key(field)
    }

    /// The first message for a field.
    pub fn first(&self, field: &str) -> Option<&str> {
        self.fields.get(field)?.first().map(String::as_str)
    }

    /// Every message for a field.
    pub fn get(&self, field: &str) -> &[String] {
        self.fields.get(field).map_or(&[], Vec::as_slice)
    }

    /// Set the messages of a field.
    pub fn set(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.fields.insert(field.into(), vec![message.into()]);
    }

    /// Remove a field's errors.
    pub fn clear(&mut self, field: &str) {
        self.fields.shift_remove(field);
    }

    /// Fields and their messages.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.fields
            .iter()
            .map(|(field, messages)| (field.as_str(), messages.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_single_and_multiple_messages() {
        let errors = Errors::from_value(&json!({
            "email": "The email field is required.",
            "name": ["Too short.", "Invalid."],
            "login": { "email": "bag" },
        }));

        assert_eq!(errors.first("email"), Some("The email field is required."));
        assert_eq!(errors.get("name"), ["Too short.", "Invalid."]);
        assert!(!errors.has("login"));
        assert_eq!(errors.len(), 2);
    }
}
