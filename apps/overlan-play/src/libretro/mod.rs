//! A minimal libretro frontend: loads a core, feeds it input and collects its
//! pictures and sound. All `unsafe` code of the player lives in this module,
//! apart from the calls into the built-in linked GBAs (`crate::gba`).

mod core;
mod faults;
mod ffi;
pub(crate) mod host;
pub(crate) mod hw;
mod imports;
pub(crate) mod netpacket;
pub(crate) mod pair;
mod printf;
pub(crate) mod shadow;
mod sockets;

pub(crate) use self::core::Core;
pub(crate) use self::ffi::input as button;
pub(crate) use self::ffi::{GameGeometry, HwRenderCallback, SystemAvInfo, SystemTiming, hw as hw_kind};
