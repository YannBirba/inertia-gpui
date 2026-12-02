//! Form primitives: values, submission state and validation errors.
//!
//! Validation stays on the server. A failed submission redirects back and
//! the errors arrive in the `errors` prop; these types carry them to the
//! form that submitted, without imposing any GPUI widget.

pub mod errors;
pub mod form;

pub use errors::Errors;
pub use form::Form;
