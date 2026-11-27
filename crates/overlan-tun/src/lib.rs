//! Platform virtual network devices (Wintun on Windows, kernel TUN on Linux, utun on macOS).

mod config;
mod device;
mod error;
mod memory;

pub use config::{
    DEFAULT_MTU, DEFAULT_NAME, MAX_MTU, MAX_NAME_LEN, MAX_PREFIX_LEN, MIN_MTU, MIN_PREFIX_LEN, TunConfig,
};
pub use device::TunDevice;
pub use error::{ConfigError, TunError};
pub use memory::{DEFAULT_CAPACITY, MemoryTun, MemoryTunHandle};
