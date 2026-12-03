//! Visits, navigation state and history.

pub mod history;
pub mod router;
pub mod visit;

pub use history::{History, HistoryEntry};
pub use router::{Client, ClientConfig, ClientError, VersionPolicy};
pub use visit::{
    OptimisticFn, PageUpdate, ScrollMergeIntent, VisitError, VisitOptions, VisitOutcome,
};
