//! Loom's core: model, store, coordinator, memory, library, usage, git and the hub actor.
//! No UI dependency; `loom-app` and `loomctl` both drive it.

pub mod activity;
pub mod checkpoint;
pub mod comments;
pub mod coordinator;
pub mod git;
pub mod hub;
pub mod library;
pub mod memory;
pub mod model;
pub mod report;
pub mod schedule;
pub mod store;
pub mod thread_fsm;
pub mod usage;

/// Unix seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
