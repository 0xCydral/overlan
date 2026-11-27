//! Placeholder backend for platforms without virtual interface support.

// The trait methods are `async` in every backend; here none of them can run.
#![allow(clippy::unused_async, clippy::unused_async_trait_impl)]

use std::io;

use crate::config::TunConfig;
use crate::device::TunDevice;
use crate::error::TunError;

/// A device that cannot exist: [`open`](crate::open) always fails on this
/// platform, so no value of this type is ever created.
#[derive(Debug)]
pub enum UnsupportedTun {}

impl TunDevice for UnsupportedTun {
    async fn recv<'a>(&'a self, _buf: &'a mut [u8]) -> io::Result<usize> {
        match *self {}
    }

    async fn send<'a>(&'a self, _packet: &'a [u8]) -> io::Result<()> {
        match *self {}
    }

    fn mtu(&self) -> u16 {
        match *self {}
    }

    fn name(&self) -> &str {
        match *self {}
    }

    fn index(&self) -> Option<u32> {
        match *self {}
    }
}

pub(crate) fn open(config: &TunConfig) -> Result<UnsupportedTun, TunError> {
    config.validate()?;
    Err(TunError::Unsupported)
}
