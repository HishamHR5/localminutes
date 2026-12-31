//! The summary engine and the prompts (sections 10 and 12). localhost only.

pub mod engine;
pub mod models;
pub mod summary;
pub mod title;

pub use engine::{ChatOptions, Engine, Message, is_not_installed, is_unavailable, stop_all};
pub use lm_core::net::ensure_local_url;
