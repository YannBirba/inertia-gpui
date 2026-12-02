//! Form state, independent of any widget.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::errors::Errors;
use crate::navigation::{VisitError, VisitOptions, VisitOutcome};
use crate::props::path;
use crate::transport::{FilePart, Method, Progress};

/// The state of a form: values, files, errors and submission status.
///
/// A view owns its `Form`, edits it from its inputs, then:
///
/// 1. [`Form::start`] builds the visit and marks the form as processing,
/// 2. the view runs the visit (with [`crate::Client::visit`]),
/// 3. [`Form::finish`] records the outcome: errors on failure, values
///    untouched so the user can fix them.
#[derive(Debug, Clone, Default)]
pub struct Form {
    defaults: Map<String, Value>,
    data: Map<String, Value>,
    files: Vec<(String, FilePart)>,
    errors: Errors,
    error_bag: Option<String>,
    processing: bool,
    progress: Option<Progress>,
    was_successful: bool,
    reset_on_success: bool,
}

impl Form {
    /// A form with initial values. Values that don't serialize to a JSON
    /// object are ignored.
    pub fn new(initial: impl Serialize) -> Self {
        let defaults = match serde_json::to_value(initial) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        Self {
            data: defaults.clone(),
            defaults,
            ..Self::default()
        }
    }

    /// Scope this form's validation errors to an error bag.
    pub fn with_error_bag(mut self, bag: impl Into<String>) -> Self {
        self.error_bag = Some(bag.into());
        self
    }

    /// Reset the values to their defaults after a successful submission.
    pub fn reset_on_success(mut self) -> Self {
        self.reset_on_success = true;
        self
    }

    /// The current values.
    pub fn data(&self) -> &Map<String, Value> {
        &self.data
    }

    /// A value by dotted path.
    pub fn get(&self, field: &str) -> Option<&Value> {
        path::get(&self.data, field)
    }

    /// A value as a string (empty when missing or not a string).
    pub fn text(&self, field: &str) -> &str {
        self.get(field).and_then(Value::as_str).unwrap_or_default()
    }

    /// A value, deserialized.
    pub fn value<T: DeserializeOwned>(&self, field: &str) -> Option<T> {
        self.get(field).and_then(|value| T::deserialize(value).ok())
    }

    /// Set a value by dotted path.
    pub fn set(&mut self, field: &str, value: impl Serialize) {
        path::set(
            &mut self.data,
            field,
            serde_json::to_value(value).unwrap_or(Value::Null),
        );
    }

    /// Attach a file under a flattened key (`avatar`, `photos[0]`),
    /// replacing any file with the same key.
    pub fn set_file(&mut self, key: impl Into<String>, file: FilePart) {
        let key = key.into();
        self.files.retain(|(existing, _)| *existing != key);
        self.files.push((key, file));
    }

    /// Remove a file.
    pub fn remove_file(&mut self, key: &str) {
        self.files.retain(|(existing, _)| existing != key);
    }

    /// The attached files.
    pub fn files(&self) -> &[(String, FilePart)] {
        &self.files
    }

    /// Whether the values differ from their defaults, or files are attached.
    pub fn is_dirty(&self) -> bool {
        self.data != self.defaults || !self.files.is_empty()
    }

    /// Restore every value to its default and drop the files.
    pub fn reset(&mut self) {
        self.data = self.defaults.clone();
        self.files.clear();
    }

    /// Restore some values to their defaults.
    pub fn reset_fields(&mut self, fields: &[&str]) {
        for field in fields {
            match path::get(&self.defaults, field).cloned() {
                Some(value) => path::set(&mut self.data, field, value),
                None => {
                    path::remove(&mut self.data, field);
                }
            }
        }
    }

    /// Make the current values the new defaults.
    pub fn set_defaults(&mut self) {
        self.defaults = self.data.clone();
    }

    /// The validation errors.
    pub fn errors(&self) -> &Errors {
        &self.errors
    }

    /// The first error of a field.
    pub fn error(&self, field: &str) -> Option<&str> {
        self.errors.first(field)
    }

    /// Whether there are validation errors.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// Set an error manually (client-side checks).
    pub fn set_error(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.errors.set(field, message);
    }

    /// Clear all errors, or one field's.
    pub fn clear_errors(&mut self, field: Option<&str>) {
        match field {
            Some(field) => self.errors.clear(field),
            None => self.errors = Errors::default(),
        }
    }

    /// Whether a submission is in flight.
    pub fn processing(&self) -> bool {
        self.processing
    }

    /// The upload progress of the in-flight submission, if it sends a body.
    pub fn progress(&self) -> Option<Progress> {
        self.progress
    }

    /// Record upload progress (forwarded from [`VisitOptions::progress`]).
    pub fn set_progress(&mut self, progress: Progress) {
        self.progress = Some(progress);
    }

    /// Whether the last submission succeeded.
    pub fn was_successful(&self) -> bool {
        self.was_successful
    }

    /// Start a submission: returns the visit to run and marks the form as
    /// processing. Files switch the body to `multipart/form-data`.
    pub fn start(&mut self, method: Method) -> VisitOptions {
        self.processing = true;
        self.progress = None;
        self.was_successful = false;

        VisitOptions {
            method,
            data: self.data.clone(),
            files: self.files.clone(),
            error_bag: self.error_bag.clone(),
            ..VisitOptions::default()
        }
    }

    /// Record the outcome of a submission started with [`Form::start`].
    pub fn finish(&mut self, result: &Result<VisitOutcome, VisitError>) {
        self.processing = false;
        self.progress = None;

        match result {
            Ok(VisitOutcome::Page(update)) if update.has_errors() => {
                self.errors = update.errors.clone();
                self.was_successful = false;
            }
            Ok(VisitOutcome::Page(update)) if update.status >= 400 => {
                self.was_successful = false;
            }
            Ok(_) => {
                self.errors = Errors::default();
                self.was_successful = true;
                if self.reset_on_success {
                    self.reset();
                }
            }
            Err(_) => self.was_successful = false,
        }
    }

    /// Record that the submission was cancelled.
    pub fn cancelled(&mut self) {
        self.processing = false;
        self.progress = None;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::navigation::PageUpdate;
    use crate::protocol::Page;

    fn outcome(errors: Value) -> Result<VisitOutcome, VisitError> {
        let page = Page::default();
        Ok(VisitOutcome::Page(Box::new(PageUpdate {
            errors: Errors::from_value(&errors),
            page,
            status: 200,
            component_changed: false,
            preserve_state: true,
            flash: Map::new(),
            deferred: Vec::new(),
            cleared_history: false,
        })))
    }

    #[test]
    fn tracks_values_and_dirtiness() {
        let mut form = Form::new(json!({ "name": "", "address": { "city": "" } }));
        assert!(!form.is_dirty());

        form.set("address.city", "Paris");
        assert_eq!(form.text("address.city"), "Paris");
        assert!(form.is_dirty());

        form.reset_fields(&["address.city"]);
        assert!(!form.is_dirty());
    }

    #[test]
    fn keeps_values_on_validation_errors() {
        let mut form = Form::new(json!({ "email": "" })).reset_on_success();
        form.set("email", "nope");
        let visit = form.start(Method::Post);

        assert!(form.processing());
        assert_eq!(visit.data["email"], "nope");

        form.finish(&outcome(json!({ "email": "Invalid." })));

        assert!(!form.processing());
        assert_eq!(form.error("email"), Some("Invalid."));
        assert_eq!(form.text("email"), "nope");
        assert!(!form.was_successful());
    }

    #[test]
    fn success_clears_errors_and_can_reset() {
        let mut form = Form::new(json!({ "email": "" })).reset_on_success();
        form.set_error("email", "Invalid.");
        form.set("email", "a@b.c");
        form.start(Method::Post);
        form.finish(&outcome(json!({})));

        assert!(form.was_successful());
        assert!(!form.has_errors());
        assert_eq!(form.text("email"), "");
    }

    #[test]
    fn error_bags_are_sent() {
        let mut form = Form::new(json!({})).with_error_bag("login");
        assert_eq!(form.start(Method::Post).error_bag.as_deref(), Some("login"));
    }
}
