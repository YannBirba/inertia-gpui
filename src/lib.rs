//! # inertia-gpui
//!
//! A native client for the [Inertia.js](https://inertiajs.com) v3 protocol,
//! written in Rust, with an adapter for [GPUI](https://www.gpui.rs).
//!
//! The backend (for instance Laravel for Rust with `inertia-laravel-rust`)
//! keeps routing, controllers, authentication, validation and data. It
//! returns page objects; this crate fetches them, merges their props
//! according to the protocol and hands them to native GPUI views.
//!
//! The crate is layered, and only the last layer knows GPUI:
//!
//! | Module | Role |
//! |---|---|
//! | [`protocol`] | Page object, headers, response classification |
//! | [`transport`] | HTTP transport trait, cookies, redirects, uploads |
//! | [`props`] | Merge engine, deferred props, dotted paths |
//! | [`navigation`] | The [`Client`]: visits, history, cancellation |
//! | [`forms`] | Form state and validation errors |
//! | [`realtime`] | Live props: Pusher protocol, Reverb client, subscriptions |
//! | `gpui` (feature `gpui`) | Page registry and view lifecycle |
//!
//! ```no_run
//! # #[cfg(feature = "reqwest")]
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use inertia_gpui::{Client, VisitOptions, VisitOutcome};
//!
//! let client = Client::connect("http://127.0.0.1:3000")?;
//! if let VisitOutcome::Page(update) = client.visit("/users", VisitOptions::get()).await? {
//!     println!("{} with {} props", update.page.component, update.page.props.len());
//! }
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![doc(
    html_logo_url = "https://yannbirba.github.io/inertia-gpui/logo.svg",
    html_favicon_url = "https://yannbirba.github.io/inertia-gpui/logo.svg"
)]

pub mod forms;
pub mod navigation;
pub mod props;
pub mod protocol;
pub mod realtime;
pub mod transport;

#[cfg(feature = "gpui")]
pub mod gpui;

pub use forms::{Errors, Form};
pub use navigation::{
    Client, ClientConfig, ClientError, PageUpdate, VersionPolicy, VisitError, VisitOptions,
    VisitOutcome,
};
pub use protocol::Page;
pub use transport::{FilePart, Method, Transport};
