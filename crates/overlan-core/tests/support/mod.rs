//! The simulator (see `sim`) running this build of the engine and server.

#![allow(dead_code, unused_imports)] // each test binary uses a part of the harness

mod sim;

pub(crate) use sim::*;

sim_engine_impl!(overlan_core, overlan_crypto, overlan_proto, resumed);
sim_server_impl!(overlan_server, overlan_crypto, overlan_proto);

/// A network of current engines around the current server.
pub(crate) type Net = sim::Net<overlan_core::Engine, overlan_server::ServerCore>;
