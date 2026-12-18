//! stub
use super::backend::Kind;
use super::native::HardwareEncoder;
use super::slots::Step;
use anyhow::{Result, bail};
pub(super) struct Nvenc;
impl Nvenc {
    pub(super) fn new(_size: (u32, u32), _bps: u32) -> Result<Self> {
        bail!("not written yet")
    }
}
impl HardwareEncoder for Nvenc {
    fn kind(&self) -> Kind {
        Kind::Nvenc
    }
    fn name(&self) -> &str {
        "stub"
    }
    fn size(&self) -> (u32, u32) {
        (0, 0)
    }
    fn has_ltr(&self) -> bool {
        false
    }
    fn set_bitrate(&mut self, _bps: u32) -> bool {
        false
    }
    fn encode_with(&mut self, _p: &[u32], _k: bool, _s: Step) -> Result<(Vec<u8>, bool)> {
        bail!("stub")
    }
}
