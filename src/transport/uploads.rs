//! Request data encoding: JSON bodies, query strings and
//! `multipart/form-data` uploads.
//!
//! Keys are flattened like the JavaScript client's `objectToFormData`:
//! `user[name]`, `tags[0]`, booleans as `1`/`0`, `null` as an empty string.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};
use url::Url;

use super::Body;

/// A file to upload. Selecting files (dialogs, drag and drop) is up to the
/// application; this only carries the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePart {
    /// The file name sent to the server.
    pub file_name: String,
    /// The MIME type.
    pub content_type: String,
    /// The content.
    pub bytes: Vec<u8>,
}

impl FilePart {
    /// A file with an explicit MIME type.
    pub fn new(
        file_name: impl Into<String>,
        content_type: impl Into<String>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            file_name: file_name.into(),
            content_type: content_type.into(),
            bytes,
        }
    }

    /// Read a file from disk, as `application/octet-stream`.
    pub fn read(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let path = path.as_ref();
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());

        Ok(Self::new(
            file_name,
            "application/octet-stream",
            std::fs::read(path)?,
        ))
    }
}

/// A form field value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormValue {
    /// A text field.
    Text(String),
    /// A file.
    File(FilePart),
}

/// Flattened form fields, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormData {
    /// The fields, by flattened key.
    pub fields: Vec<(String, FormValue)>,
}

impl FormData {
    /// Flatten JSON data into fields.
    pub fn from_json(data: &Map<String, Value>) -> Self {
        let mut form = Self::default();
        for (key, value) in data {
            flatten(&mut form.fields, key.clone(), value);
        }
        form
    }

    /// Add a file under a (flattened) key, such as `avatar` or `photos[0]`.
    pub fn file(mut self, key: impl Into<String>, file: FilePart) -> Self {
        self.fields.push((key.into(), FormValue::File(file)));
        self
    }

    /// Whether any field is a file.
    pub fn has_files(&self) -> bool {
        self.fields
            .iter()
            .any(|(_, value)| matches!(value, FormValue::File(_)))
    }

    /// Encode as `multipart/form-data`.
    pub fn to_multipart(&self) -> Body {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let boundary = format!(
            "----inertia-gpui-{nanos:x}-{:x}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );

        let mut bytes = Vec::new();
        for (key, value) in &self.fields {
            bytes.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            match value {
                FormValue::Text(text) => {
                    bytes.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"{}\"\r\n\r\n",
                            escape(key)
                        )
                        .as_bytes(),
                    );
                    bytes.extend_from_slice(text.as_bytes());
                }
                FormValue::File(file) => {
                    bytes.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                            escape(key),
                            escape(&file.file_name),
                            file.content_type.replace(['\r', '\n'], "")
                        )
                        .as_bytes(),
                    );
                    bytes.extend_from_slice(&file.bytes);
                }
            }
            bytes.extend_from_slice(b"\r\n");
        }
        bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

        Body {
            content_type: format!("multipart/form-data; boundary={boundary}"),
            bytes,
        }
    }

    /// Encode as `application/x-www-form-urlencoded` pairs into a URL's
    /// query string (files are skipped).
    pub fn append_to_query(&self, url: &mut Url) {
        let texts: Vec<(&str, &str)> = self
            .fields
            .iter()
            .filter_map(|(key, value)| match value {
                FormValue::Text(text) => Some((key.as_str(), text.as_str())),
                FormValue::File(_) => None,
            })
            .collect();

        if !texts.is_empty() {
            url.query_pairs_mut().extend_pairs(texts);
        }
    }
}

/// Encode JSON data as a request body.
pub fn json_body(data: &Map<String, Value>) -> Body {
    Body {
        content_type: "application/json".into(),
        bytes: serde_json::to_vec(data).unwrap_or_default(),
    }
}

/// Merge GET data into a URL's query string, with `brackets` array format
/// (`tags[]=a&tags[]=b`), like the JavaScript client.
pub fn data_into_query(url: &mut Url, data: &Map<String, Value>) {
    let mut fields = Vec::new();
    for (key, value) in data {
        flatten_query(&mut fields, key.clone(), value);
    }

    // Data replaces existing query parameters of the same name.
    let names: Vec<String> = fields.iter().map(|(key, _)| key.clone()).collect();
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| !names.contains(&key.to_string()))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();

    url.set_query(None);
    if !existing.is_empty() || !fields.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(existing)
            .extend_pairs(fields);
    }
}

fn flatten(fields: &mut Vec<(String, FormValue)>, key: String, value: &Value) {
    match value {
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten(fields, format!("{key}[{index}]"), item);
            }
        }
        Value::Object(map) => {
            for (child, item) in map {
                flatten(fields, format!("{key}[{child}]"), item);
            }
        }
        scalar => fields.push((key, FormValue::Text(scalar_text(scalar)))),
    }
}

fn flatten_query(fields: &mut Vec<(String, String)>, key: String, value: &Value) {
    match value {
        Value::Array(items) => {
            for item in items {
                flatten_query(fields, format!("{key}[]"), item);
            }
        }
        Value::Object(map) => {
            for (child, item) in map {
                flatten_query(fields, format!("{key}[{child}]"), item);
            }
        }
        scalar => fields.push((key, scalar_text(scalar))),
    }
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => "0".into(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn flattens_like_the_javascript_client() {
        let data =
            json!({ "user": { "name": "Ada", "admin": true }, "tags": ["a", "b"], "note": null });
        let form = FormData::from_json(data.as_object().unwrap());

        let keys: Vec<(&str, &FormValue)> =
            form.fields.iter().map(|(k, v)| (k.as_str(), v)).collect();
        assert_eq!(
            keys,
            [
                ("user[name]", &FormValue::Text("Ada".into())),
                ("user[admin]", &FormValue::Text("1".into())),
                ("tags[0]", &FormValue::Text("a".into())),
                ("tags[1]", &FormValue::Text("b".into())),
                ("note", &FormValue::Text(String::new())),
            ]
        );
    }

    #[test]
    fn encodes_multipart_bodies() {
        let form = FormData::from_json(json!({ "name": "Ada" }).as_object().unwrap())
            .file("avatar", FilePart::new("a.png", "image/png", vec![1, 2, 3]));
        let body = form.to_multipart();
        let boundary = body
            .content_type
            .split("boundary=")
            .nth(1)
            .unwrap()
            .to_owned();
        let text = String::from_utf8_lossy(&body.bytes);

        assert!(form.has_files());
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"name\"\r\n\r\nAda\r\n"));
        assert!(
            text.contains("name=\"avatar\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n")
        );
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn get_data_goes_into_the_query_string() {
        let mut url = Url::parse("http://app.test/users?page=1&sort=name").unwrap();
        data_into_query(
            &mut url,
            json!({ "page": 2, "filter": { "role": "admin" }, "ids": [1, 2] })
                .as_object()
                .unwrap(),
        );

        assert_eq!(
            url.as_str(),
            "http://app.test/users?sort=name&page=2&filter%5Brole%5D=admin&ids%5B%5D=1&ids%5B%5D=2"
        );
    }
}
