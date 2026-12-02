//! Prop handling: dotted paths, the merge engine, deferred props and
//! prop state resolution. Independent of HTTP and GPUI.

pub mod deferred;
pub mod merge;
pub mod path;
pub mod resolver;

pub use merge::{MergeContext, merge_response};
pub use resolver::{PropState, prop_state};
