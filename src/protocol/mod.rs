//! The Inertia v3 protocol: headers, page object and response rules.
//!
//! Nothing in this module knows about HTTP clients or GPUI.

pub mod headers;
pub mod metadata;
pub mod page;
pub mod response;

pub use metadata::{
    ChannelType, LiveChannel, LiveListener, LiveState, Metadata, OnceState, ScrollState,
};
pub use page::{Page, big_integer};
pub use response::{Classified, classify};
