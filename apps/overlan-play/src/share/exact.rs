//! Independent RGB pictures for flat colours, pixel art and sharp edges.
//! One palette per frame, then runs within scanlines. No earlier frame,
//! chroma conversion, scaling or even-size crop is involved.

use std::time::{Duration, Instant};

use crate::libretro::host::Frame;

const COLORS: usize = 31;
const COPY_ROW: u8 = 31;
const EARLIER_ROW: u8 = 63;
pub(super) const MAX_BYTES: usize = 8192;
pub(super) const PROBE_LIMIT: Duration = Duration::from_micros(1250);

fn dimensions(width: u32, height: u32) -> Option<usize> {
    if !(1..=1920).contains(&width) || !(1..=1080).contains(&height) || width * height > 1280 * 720 {
        return None;
    }
    Some((width * height) as usize)
}

/// Reserve half the per-tick allowance for parity (at most one copy)
/// and 7% for datagram headers. Never count on a lower frame rate.
pub(super) fn budget(bits_per_second: u32) -> usize {
    (bits_per_second as usize / (60 * 8 * 2) * 93 / 100).min(MAX_BYTES)
}

/// A failed probe never produces a partial picture. Bound both the work
/// (pixels, palette, runs) and time spent before falling back to H.264.
/// The wall-clock probe budget is supplied by the caller: production passes
/// [`PROBE_LIMIT`], deterministic tests pass `Duration::MAX` or zero.
pub(super) fn encode_within(frame: &Frame, limit: usize, probe: Duration) -> Option<Vec<u8>> {
    if probe.is_zero() {
        return None;
    }
    let start = Instant::now();
    let limit = limit.min(MAX_BYTES);
    if frame.pixels.len() != dimensions(frame.width, frame.height)? {
        return None;
    }
    if too_colourful(frame) {
        return None;
    }
    let mut palette = Vec::with_capacity(COLORS);
    let mut runs = Vec::with_capacity(limit);
    let mut previous = &[][..];
    // Repeated text and tiles often reuse a scanline after intervening
    // rows. Compare actual pixels, never rely on a hash collision.
    let rows = frame.pixels.chunks_exact(frame.width as usize);
    let mut recent = [None; 16];
    let mut next = 0;
    let mut copies = 0u8;
    for (y, row) in rows.enumerate() {
        if 1 + palette.len() * 3 + runs.len() > limit || (y % 16 == 0 && start.elapsed() > probe) {
            return None;
        }
        if row == previous {
            if copies == 0 || copies == u8::MAX {
                runs.extend([COPY_ROW, 1]);
                copies = 1;
            } else {
                copies += 1;
                *runs.last_mut()? = copies;
            }
            continue;
        }
        previous = row;
        copies = 0;
        if let Some(&(earlier, _)) = recent.iter().flatten().find(|(_, pixels)| *pixels == row) {
            runs.push(EARLIER_ROW);
            runs.extend(u16::try_from(y - earlier).ok()?.to_le_bytes());
            continue;
        }
        recent[next] = Some((y, row));
        next = (next + 1) % recent.len();
        let mut x = 0;
        while x < row.len() {
            let rgb = row[x] & 0x00ff_ffff;
            let index = match palette.iter().position(|&color| color == rgb) {
                Some(index) => index,
                None if palette.len() < COLORS => {
                    palette.push(rgb);
                    palette.len() - 1
                }
                None => return None,
            };
            let begin = x;
            x += 1;
            while x < row.len() && row[x] & 0x00ff_ffff == rgb {
                x += 1;
            }
            // Five bits for colour, three for lengths 1..7 or an escape.
            let n = x - begin;
            runs.push(u8::try_from(index | ((n - 1).min(7) << 5)).ok()?);
            if n >= 8 {
                runs.extend(u16::try_from(n).ok()?.to_le_bytes());
            }
            if 1 + palette.len() * 3 + runs.len() > limit {
                return None;
            }
        }
    }
    let size = 1 + palette.len() * 3 + runs.len();
    if size > limit || start.elapsed() > probe {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    out.push(u8::try_from(palette.len()).ok()?);
    for rgb in palette {
        out.extend_from_slice(&rgb.to_le_bytes()[..3]);
    }
    out.extend_from_slice(&runs);
    Some(out)
}

/// A sparse look across the whole picture (every 8th row, every 7th pixel):
/// a shaded 3D scene shows more colours than one palette holds within a few
/// dozen samples. Rejecting it here costs microseconds, where the full probe
/// could spend its whole time budget on flat rows before the first busy one.
fn too_colourful(frame: &Frame) -> bool {
    let mut seen = [0u32; COLORS];
    let mut count = 0;
    for row in frame.pixels.chunks_exact(frame.width as usize).step_by(8) {
        for &pixel in row.iter().step_by(7) {
            let rgb = pixel & 0x00ff_ffff;
            if seen[..count].contains(&rgb) {
                continue;
            }
            if count == COLORS {
                return true;
            }
            seen[count] = rgb;
            count += 1;
        }
    }
    false
}

/// Decode into the viewer's spare display buffer. Discard it on failure.
pub(super) fn decode(bytes: &[u8], width: u16, height: u16, target: &mut Frame) -> bool {
    let Some(total) = dimensions(width.into(), height.into()) else {
        return false;
    };
    let Some((&count, mut data)) = bytes.split_first() else {
        return false;
    };
    let count = usize::from(count);
    if bytes.len() > MAX_BYTES || !(1..=COLORS).contains(&count) {
        return false;
    }
    let mut palette = [0; COLORS];
    for color in &mut palette[..count] {
        let [b, g, r, rest @ ..] = data else { return false };
        *color = u32::from_le_bytes([*b, *g, *r, 0]);
        data = rest;
    }
    let stride = usize::from(width);
    let pixels = &mut target.pixels;
    pixels.clear();
    pixels.reserve(total);
    while let Some((&code, rest)) = data.split_first() {
        data = rest;
        if code == EARLIER_ROW {
            let [lo, hi, rest @ ..] = data else { return false };
            let distance = usize::from(u16::from_le_bytes([*lo, *hi])) * stride;
            let end = pixels.len();
            if distance == 0 || distance > end || !end.is_multiple_of(stride) || end >= total {
                return false;
            }
            let from = end - distance;
            pixels.extend_from_within(from..from + stride);
            data = rest;
            continue;
        }
        if code == COPY_ROW {
            let Some((&rows, rest)) = data.split_first() else {
                return false;
            };
            let end = pixels.len();
            if rows == 0
                || end < stride
                || !end.is_multiple_of(stride)
                || end + usize::from(rows) * stride > total
            {
                return false;
            }
            for _ in 0..rows {
                pixels.extend_from_within(end - stride..end);
            }
            data = rest;
            continue;
        }
        let index = usize::from(code & 31);
        let mut n = usize::from(code >> 5) + 1;
        if n == 8 {
            let [a, b, rest @ ..] = data else { return false };
            n = usize::from(u16::from_le_bytes([*a, *b]));
            if n < 8 {
                return false;
            }
            data = rest;
        }
        if index >= count || pixels.len() >= total || n > stride - pixels.len() % stride {
            return false;
        }
        pixels.resize(pixels.len() + n, palette[index]);
    }
    if pixels.len() != total {
        return false;
    }
    target.width = width.into();
    target.height = height.into();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::needless_update)] // the integration tests' Frame has more fields
    fn frame(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u32) -> Frame {
        Frame {
            width,
            height,
            pixels: (0..width * height).map(|i| pixel(i % width, i / width)).collect(),
            ..Frame::default()
        }
    }

    #[test]
    fn a_shaded_scene_is_turned_down_before_the_probe() {
        // Flat rows on top, a smooth gradient below: the full probe would
        // copy the flat rows first.
        let scene = frame(320, 240, |x, y| if y < 120 { 0 } else { (x * 3) << 8 | y });
        assert!(too_colourful(&scene));
        assert_eq!(encode_within(&scene, MAX_BYTES, Duration::MAX), None);
    }

    #[test]
    fn pixel_art_passes_the_look_and_round_trips() -> Result<(), &'static str> {
        let art = frame(256, 224, |x, y| {
            [0x0000_0000, 0x00ff_ffff, 0x00d8_2800, 0x0000_58f8][((x / 16 + y / 16) % 4) as usize]
        });
        assert!(!too_colourful(&art));
        let bytes = encode_within(&art, MAX_BYTES, Duration::MAX).ok_or("four colours fit")?;
        let mut shown = Frame::default();
        assert!(decode(&bytes, 256, 224, &mut shown));
        assert_eq!(shown.pixels, art.pixels);
        Ok(())
    }
}
