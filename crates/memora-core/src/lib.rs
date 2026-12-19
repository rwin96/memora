//! Memora core: desktop-independent domain logic.
//!
//! This crate must never depend on GTK, D-Bus or any desktop environment;
//! platform integrations live in the app crate.

pub mod content;
pub mod flavor;
pub mod highlight;
pub mod normalize;
pub mod secrets;
pub mod settings;
pub mod store;
pub mod text;

pub use content::{ContentKind, content_hash};
pub use flavor::Flavor;
pub use normalize::search_key;
pub use settings::{Settings, Theme};
pub use store::{
    Clip, ClipId, ClipSummary, Counts, Deleted, EditOutcome, Filter, ImageMeta, InsertOutcome,
    NewImage, Query, Store, StoreError,
};
