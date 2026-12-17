//! Cross-version tests (in `tests/`): members running the last release
//! (v0.13.0, frozen in `v0.13.0/`) and members running this build share one
//! simulated network, around either server, and must play together exactly
//! as well as two members of the same version. Friends update at different
//! times, so mixed versions happen during real games.
//!
//! This crate has no code of its own and is never part of a release.
