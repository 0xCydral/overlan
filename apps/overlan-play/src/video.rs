//! Draws the game picture into the window: scaled to fit with the right
//! aspect ratio, sharp pixels, and the Overlan background around it.

use std::num::NonZeroU32;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use winit::window::Window;

use crate::libretro::host::Frame;
use crate::overlay::Layer;

/// Overlan's window background (`#111317`), around the picture.
const BACKGROUND: u32 = 0x0011_1317;

/// Presents pictures in a window.
pub(crate) struct Presenter {
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    columns: Vec<usize>,
}

impl std::fmt::Debug for Presenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Presenter").finish_non_exhaustive()
    }
}

impl Presenter {
    pub(crate) fn new(window: &Arc<Window>) -> Result<Self> {
        let context = softbuffer::Context::new(window.clone()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let surface =
            softbuffer::Surface::new(&context, window.clone()).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self {
            surface,
            columns: Vec::new(),
        })
    }

    /// Draws `frame` shown at `aspect` (width / height), with the overlay's
    /// panels on top.
    pub(crate) fn draw(&mut self, window: &Window, frame: &Frame, aspect: f32, layer: &Layer) -> Result<()> {
        let size = window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(()); // minimized
        };
        self.surface
            .resize(width, height)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut buffer = self.surface.buffer_mut().map_err(|e| anyhow::anyhow!("{e}"))?;
        let (out_w, out_h) = (width.get() as usize, height.get() as usize);
        buffer.fill(BACKGROUND);

        let (src_w, src_h) = (frame.width as usize, frame.height as usize);
        if src_w > 0 && src_h > 0 && frame.pixels.len() >= src_w * src_h {
            let rect = fit(out_w, out_h, aspect);
            self.columns.clear();
            self.columns.extend((0..rect.w).map(|x| x * src_w / rect.w));
            for y in 0..rect.h {
                let src_row = &frame.pixels[(y * src_h / rect.h) * src_w..][..src_w];
                let out_row = &mut buffer[(rect.y + y) * out_w + rect.x..][..rect.w];
                for (out, &column) in out_row.iter_mut().zip(&self.columns) {
                    *out = src_row[column];
                }
            }
        }
        if layer.width as usize == out_w && layer.height as usize == out_h {
            for rect in &layer.rects {
                let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                    usize::try_from(rect.x),
                    usize::try_from(rect.y),
                    usize::try_from(rect.w),
                    usize::try_from(rect.h),
                ) else {
                    continue;
                };
                for row in y..(y + h).min(out_h) {
                    let at = row * out_w + x;
                    let end = (at + w).min(row * out_w + out_w);
                    buffer[at..end].copy_from_slice(&layer.pixels[at..end]);
                }
            }
        }
        window.pre_present_notify();
        buffer
            .present()
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("cannot show the picture")
    }
}

/// Where the picture goes inside the window.
#[derive(Debug, PartialEq, Eq)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

/// The largest rectangle with `aspect` that fits, centered.
fn fit(out_w: usize, out_h: usize, aspect: f32) -> Rect {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let (w, h) = {
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            f64::from(aspect)
        } else {
            4.0 / 3.0
        };
        let by_height = (out_h as f64 * aspect).round() as usize;
        if by_height <= out_w {
            (by_height.max(1), out_h)
        } else {
            (out_w, ((out_w as f64 / aspect).round() as usize).clamp(1, out_h))
        }
    };
    Rect {
        x: (out_w - w) / 2,
        y: (out_h - h) / 2,
        w,
        h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_window_gets_side_bars() {
        assert_eq!(
            fit(1920, 1080, 4.0 / 3.0),
            Rect {
                x: 240,
                y: 0,
                w: 1440,
                h: 1080
            }
        );
    }

    #[test]
    fn a_tall_window_gets_top_and_bottom_bars() {
        assert_eq!(
            fit(480, 800, 1.5),
            Rect {
                x: 0,
                y: 240,
                w: 480,
                h: 320
            }
        );
    }
}
