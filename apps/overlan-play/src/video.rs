//! Draws the game picture into the window: scaled to fit with the right
//! aspect ratio, sharp pixels, and the Overlan background around it.
//!
//! Emulated consoles (small pixel pictures) are scaled with nearest
//! neighbour so their pixels stay crisp. Shared HD pictures (a Switch game
//! or another program's window) are scaled smoothly: nearest neighbour would
//! drop rows and columns irregularly whenever the window is not exactly
//! their size, which makes fine text and thin lines shimmer.

use std::num::NonZeroU32;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use winit::window::Window;

use crate::libretro::host::Frame;
use crate::overlay::Layer;

/// Overlan's window background (`#111317`), around the picture.
const BACKGROUND: u32 = 0x0011_1317;

/// Pictures at least this wide and tall are smoothed when scaled, by both
/// presenters. The largest classic console picture is 800 pixels wide at
/// most (N64, GameCube, PS2); a Switch share is 1280x720 or bigger.
pub(crate) fn smooth<T: Into<i64>>(src_w: T, src_h: T) -> bool {
    src_w.into() >= 960 && src_h.into() >= 540
}

/// Presents pictures in a window.
pub(crate) struct Presenter {
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    columns: Vec<Column>,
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

        if frame.width > 0 && frame.height > 0 {
            let rect = fit(out_w, out_h, aspect);
            blit(frame, &rect, out_w, &mut buffer, &mut self.columns);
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

/// How one output column (or row) maps to the source pixels: between
/// indexes `i0` and `i1`, `weight` / 256 of the way to `i1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Column {
    i0: usize,
    i1: usize,
    weight: u32,
}

/// Maps output index `out` of `dst` to a source of `src` pixels, aligned at
/// pixel centers. `weight` is 0..=256.
#[allow(
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn sample(dst: usize, src: usize, out: usize) -> Column {
    if src <= 1 {
        return Column {
            i0: 0,
            i1: 0,
            weight: 0,
        };
    }
    // Source coordinate in 16.16 fixed point: (out + 0.5) * src / dst - 0.5.
    let pos = ((2 * out as i64 + 1) * src as i64 * 65_536) / (2 * dst as i64) - 32_768;
    let pos = pos.clamp(0, (src as i64 - 1) * 65_536) as u64;
    let i0 = (pos >> 16) as usize;
    let i1 = (i0 + 1).min(src - 1);
    // 8-bit fraction is plenty and lets two colour channels share a multiply.
    let weight = ((pos & 0xFFFF) + 128) >> 8;
    Column {
        i0,
        i1,
        weight: weight as u32,
    }
}

/// Mixes `a` and `b` (`0x00RRGGBB`): `weight` / 256 of `b` plus the rest
/// of `a`. R and B share one multiply (each in its own 16-bit lane), as
/// does G alone; the lanes are wide enough that nothing carries across.
#[inline]
fn mix(a: u32, b: u32, weight: u32) -> u32 {
    let inv = 256 - weight;
    let rb = (a & 0x00FF_00FF) * inv + (b & 0x00FF_00FF) * weight + 0x0080_0080;
    let g = (a & 0x0000_FF00) * inv + (b & 0x0000_FF00) * weight + 0x0000_8000;
    ((rb >> 8) & 0x00FF_00FF) | ((g >> 8) & 0x0000_FF00)
}

/// Draws `frame` into `rect` of a buffer `out_w` pixels wide.
fn blit(frame: &Frame, rect: &Rect, out_w: usize, buffer: &mut [u32], columns: &mut Vec<Column>) {
    let (src_w, src_h) = (frame.width as usize, frame.height as usize);
    if src_w == 0 || src_h == 0 || rect.w == 0 || rect.h == 0 || frame.pixels.len() < src_w * src_h {
        return;
    }
    let smooth = smooth(frame.width, frame.height) && (rect.w != src_w || rect.h != src_h);
    columns.clear();
    if smooth {
        columns.extend((0..rect.w).map(|x| sample(rect.w, src_w, x)));
    } else {
        columns.extend((0..rect.w).map(|x| Column {
            i0: x * src_w / rect.w,
            i1: x * src_w / rect.w,
            weight: 0,
        }));
    }
    for y in 0..rect.h {
        let out_row = &mut buffer[(rect.y + y) * out_w + rect.x..][..rect.w];
        if smooth {
            let top = sample(rect.h, src_h, y);
            let row0 = &frame.pixels[top.i0 * src_w..][..src_w];
            if top.weight == 0 || top.i0 == top.i1 {
                for (out, col) in out_row.iter_mut().zip(columns.iter()) {
                    *out = mix(row0[col.i0], row0[col.i1], col.weight);
                }
            } else {
                let row1 = &frame.pixels[top.i1 * src_w..][..src_w];
                for (out, col) in out_row.iter_mut().zip(columns.iter()) {
                    let a = mix(row0[col.i0], row0[col.i1], col.weight);
                    let b = mix(row1[col.i0], row1[col.i1], col.weight);
                    *out = mix(a, b, top.weight);
                }
            }
        } else {
            let src_row = &frame.pixels[(y * src_h / rect.h) * src_w..][..src_w];
            for (out, col) in out_row.iter_mut().zip(columns.iter()) {
                *out = src_row[col.i0];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u32) -> Frame {
        Frame {
            width,
            height,
            pixels: (0..width * height).map(|i| pixel(i % width, i / width)).collect(),
        }
    }

    fn blitted(frame: &Frame, rect: &Rect, out_w: usize, out_h: usize) -> Vec<u32> {
        let mut buffer = vec![BACKGROUND; out_w * out_h];
        blit(frame, rect, out_w, &mut buffer, &mut Vec::new());
        buffer
    }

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

    #[test]
    fn an_exact_fit_copies_the_picture_unchanged() {
        let picture = frame(1280, 720, |x, y| ((x * 7) << 16) | ((y * 3) << 8) | (x ^ y));
        let rect = Rect {
            x: 0,
            y: 0,
            w: 1280,
            h: 720,
        };
        let out = blitted(&picture, &rect, 1280, 720);
        assert_eq!(out, picture.pixels);
    }

    #[test]
    fn small_pixel_art_keeps_sharp_pixels() {
        // Two pixels (1x2) stretched to 4x8: each source pixel stays a flat
        // block, with no blending in between.
        let picture = frame(2, 1, |x, _| if x == 0 { 0x00FF_0000 } else { 0x0000_00FF });
        let rect = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 8,
        };
        let out = blitted(&picture, &rect, 4, 8);
        for (i, &pixel) in out.iter().enumerate() {
            let expected = if i % 4 < 2 { 0x00FF_0000 } else { 0x0000_00FF };
            assert_eq!(pixel, expected, "pixel {i}");
        }
    }

    #[test]
    fn hd_pictures_blend_where_they_are_scaled() {
        // Left half red, right half blue, 1280x720, shown at 1281 pixels
        // wide: the middle output pixel lands between the two colours.
        let picture = frame(1280, 720, |x, _| if x < 640 { 0x00FF_0000 } else { 0x0000_00FF });
        let rect = Rect {
            x: 0,
            y: 0,
            w: 1281,
            h: 720,
        };
        let out = blitted(&picture, &rect, 1281, 720);
        let middle = out[640];
        assert_eq!((middle >> 16) & 0xFF, 0x80, "red channel of {middle:#08x}");
        assert_eq!(middle & 0xFF, 0x80, "blue channel of {middle:#08x}");
        assert_eq!(middle & 0xFF00, 0, "green channel of {middle:#08x}");
        // The outer pixels are still the pure source colours.
        assert_eq!(out[0], 0x00FF_0000);
        assert_eq!(out[1280], 0x0000_00FF);
    }

    #[test]
    fn smoothing_starts_at_switch_sizes() {
        assert!(!smooth(800, 600));
        assert!(!smooth(640, 480));
        assert!(smooth(1280, 720));
        assert!(smooth(1920, 1080));
    }
}
