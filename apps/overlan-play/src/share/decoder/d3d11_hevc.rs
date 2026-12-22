//! HEVC decoding with the graphics card, straight through Direct3D 11: the
//! Media Foundation decoder is a Store add-on most PCs do not have.

use anyhow::{Result, bail};

use super::Surface;
use crate::libretro::host::Frame;

/// The card's HEVC decoder.
#[derive(Debug)]
pub(crate) struct HevcDecoder {}

#[allow(dead_code)] // until the viewer and the encoders' checks use it
impl HevcDecoder {
    /// A decoder on the default graphics card.
    pub(crate) fn new() -> Result<Self> {
        bail!("no HEVC decoder yet")
    }

    /// Whether the default graphics card decodes HEVC (asked once).
    pub(crate) fn supported() -> bool {
        false
    }

    /// The graphics card's name.
    #[allow(clippy::unused_self)]
    pub(crate) fn name(&self) -> &'static str {
        "none"
    }

    /// Decodes one picture (Annex B): one picture out for each picture in.
    #[allow(clippy::unused_self)]
    pub(crate) fn decode(&mut self, _bitstream: &[u8]) -> Result<Surface> {
        bail!("no HEVC decoder yet")
    }

    /// Copies a decoded picture to memory (`0x00RRGGBB`).
    #[allow(clippy::unused_self)]
    pub(crate) fn read(&mut self, _picture: &Surface, _frame: &mut Frame) -> Result<()> {
        bail!("no HEVC decoder yet")
    }
}
