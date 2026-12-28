//! Native Windows rewrite of Network Tunnel.
//!
//! All first-party runtime code is Rust. Windows APIs are wrapped in small
//! modules under [`win`]; the engine talks to them through the
//! [`platform::Platform`] trait so the state machine can be tested with
//! in-memory mocks.

pub mod backend;
pub mod bundle;
pub mod cmdline;
pub mod engine;
pub mod model;
pub mod platform;
pub mod settings;

#[cfg(windows)]
pub mod app;

#[cfg(windows)]
pub mod win;

#[cfg(windows)]
#[path = "../../windows-shortcuts.rs"]
mod windows_shortcuts;
