//! Overlan client network engine.
//!
//! [`Engine`] is a sans-I/O state machine: the host (the background service)
//! owns the UDP socket, the optional TCP connection to the server and the
//! virtual interface, feeds everything it receives into the engine, calls
//! [`Engine::tick`] periodically and executes the [`Output`]s it produces.
//!
//! Connectivity strategy:
//!
//! 1. Connect to the server over UDP; fall back to TCP when UDP is blocked,
//!    and keep trying UDP in the background to move back to it without
//!    dropping the connection.
//! 2. Establish an end-to-end encrypted session with every online peer
//!    through the server relay, so traffic flows immediately.
//! 3. Exchange candidate endpoints through the server and probe them with
//!    authenticated pings; the first answered candidate becomes the direct
//!    path. A silent direct path falls back to the relay without dropping
//!    the session.
//! 4. Find out whether this device's NAT gives each destination its own public
//!    port ("hard" NAT). Between a hard and an easy NAT, the hard side opens
//!    many sockets toward the peer while the easy side knocks on many ports
//!    of the hard side's address; one match opens a direct path.
//! 5. Measure every usable path all the time (direct, relay, and a shortcut
//!    through another member that has direct paths to both ends), send
//!    traffic on the fastest, and duplicate game packets on a second path
//!    when that lowers latency or covers loss. See `routing`.

mod api;
mod engine;
mod pmtu;
pub mod priority;
pub mod report;
mod routing;
pub mod stats;

pub use api::{
    Command, DirectStatus, EngineConfig, Event, JoinCredentials, MAIN_SOCKET, Output, Path, PathNote,
    PathPreference, PathRole, PathView, PeerView, Preferences, RouteReason, RouteView, ServerTransport,
    ServerView, SocketId, Transmit, TransportPreference,
};
pub use engine::Engine;
