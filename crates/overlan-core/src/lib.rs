//! Overlan client network engine.
//!
//! [`Engine`] is a sans-I/O state machine: the host (the background service)
//! owns the UDP socket, the optional TCP connection to the server and the
//! virtual interface, feeds everything it receives into the engine, calls
//! [`Engine::tick`] periodically and executes the [`Output`]s it produces.
//!
//! Connectivity strategy:
//!
//! 1. Connect to the server over UDP; fall back to TCP when UDP is blocked.
//! 2. Establish an end-to-end encrypted session with every online peer
//!    through the server relay, so traffic flows immediately.
//! 3. Exchange candidate endpoints through the server and probe them with
//!    authenticated pings; the first answered candidate becomes the direct
//!    path. A silent direct path falls back to the relay without dropping
//!    the session.

mod api;
mod engine;
pub mod stats;

pub use api::{
    Command, EngineConfig, Event, JoinCredentials, Output, Path, PeerView, ServerTransport, ServerView,
    Transmit,
};
pub use engine::Engine;
