//! Wire types, framing and encoding for the Overlan protocol (version 1).
//!
//! This crate is pure data: it parses and builds datagrams, handshake
//! payloads, control messages and invite codes. It performs no I/O and holds
//! no cryptographic state. Every parser accepts untrusted input and returns an
//! error instead of panicking.
//!
//! See `docs/PROTOCOL.md` for the specification this crate implements.

pub mod base32;
pub mod control;
pub mod datagram;
pub mod error;
pub mod handshake;
pub mod invite;
pub mod ipv4;
pub mod limits;
pub mod payload;
pub mod report;
pub mod tcp;
pub mod types;

pub use datagram::{Datagram, MessageType};
pub use error::DecodeError;
pub use types::{NodeId, SessionIndex};

/// Protocol version implemented by this crate.
pub const PROTOCOL_VERSION: u16 = 1;

/// Noise prologue that binds handshakes to this protocol.
pub const NOISE_PROLOGUE: &[u8] = b"overlan/1";
