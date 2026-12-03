//! The GPUI adapter (feature `gpui`).
//!
//! - [`PageRegistry`] maps component names to [`InertiaPage`] views,
//! - [`InertiaApp`] is the root view: it runs visits off the UI thread,
//!   mounts or updates the page view and publishes [`InertiaEvent`]s,
//! - [`Navigator`] lets pages navigate and submit forms,
//! - [`Poll`] reloads a page periodically.
//!
//! The adapter only connects the Inertia lifecycle to GPUI: windows, menus,
//! focus, keyboard, drag and drop and animations stay plain GPUI.

pub mod adapter;
pub mod lifecycle;
pub mod registry;

pub use adapter::{InertiaApp, InertiaEvent, Navigator, Status};
pub use lifecycle::Poll;
pub use registry::{InertiaPage, MountedPage, PageRegistry, RegistryError};
