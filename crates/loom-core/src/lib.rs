//! Loom's core: model, store, coordinator, memory, library, usage, git and the hub actor.
//! No UI dependency; `loom-app` and `loomctl` both drive it.

pub mod activity;
pub mod advisor;
pub mod artifacts;
pub mod attach;
pub mod autopilot;
pub mod build_identity;
pub mod builds;
pub mod checkpoint;
pub mod checkin;
pub mod clock;
pub mod comments;
pub mod coordinator;
pub mod devsync;
pub mod diagnostics;
pub mod git;
pub mod pr;
pub mod procs;
pub mod handoff;
pub mod files;
// ----
pub mod questions;
pub mod checks;
pub mod icons;
pub mod ideas;
pub mod improve;
pub mod hub;
pub mod html_review;
pub mod land_queue;
pub mod library;
pub mod logstream;
pub mod memory;
pub mod model;
pub use loom_genui as openui;
pub mod perm_review;
pub mod pills;
pub mod plan;
pub mod principles;
pub mod readiness;
pub mod remote;
pub mod report;
pub mod review;
pub mod routing;
pub mod runnable;
pub mod schedule;
pub mod scope;
pub mod search;
pub mod skills;
pub mod stall;
pub mod steps;
pub mod store;
pub mod thread_fsm;
pub mod tour;
pub mod transient;
pub mod usage;
pub mod words;

/// Unix seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
