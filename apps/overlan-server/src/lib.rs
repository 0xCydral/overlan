//! Overlan coordination and relay server.
//!
//! - [`state`]: persistent identity, members and invites.
//! - [`core`]: the sans-I/O protocol state machine.
//! - [`limiter`]: rate limiting.
//! - [`net`]: UDP and TCP-fallback networking around the core.

pub mod core;
pub mod limiter;
pub mod net;
pub mod reports;
pub mod state;

pub use core::{Endpoint, Outgoing, ServerCore};
pub use state::{State, StateStore};
