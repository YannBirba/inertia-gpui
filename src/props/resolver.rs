//! Where a prop stands on the current page.

use crate::protocol::Page;

/// The state of a prop, for views that render placeholders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropState {
    /// The prop has a value.
    Loaded,
    /// The prop is deferred and its group hasn't loaded yet.
    Pending,
    /// The prop is deferred and failed to resolve on the server.
    Rescued,
    /// The page has no such prop.
    Missing,
}

/// The state of a prop, by dotted path.
pub fn prop_state(page: &Page, prop: &str) -> PropState {
    if page
        .metadata
        .rescued_props
        .iter()
        .any(|rescued| rescued == prop)
    {
        PropState::Rescued
    } else if page.get(prop).is_some() {
        PropState::Loaded
    } else if page.is_deferred_pending(prop) {
        PropState::Pending
    } else {
        PropState::Missing
    }
}
