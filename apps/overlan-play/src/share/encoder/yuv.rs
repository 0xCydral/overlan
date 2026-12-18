//! Pictures (`0x00RRGGBB`) to YUV 4:2:0, as the encoders take them: BT.601
//! with limited range, which is what the viewers' decoder turns back into
//! RGB. Integer arithmetic, row by row: a few times quicker than the
//! per-pixel floating point conversion `OpenH264`'s crate offers for
//! 32-bit pixels, which took ~4 ms for a 720p picture.

use openh264::formats::YUVSource;

/// Converts `pixels` (`width` x `height`, both even) into the luma plane
/// `luma` and hands each 2x2 block's colour to `chroma(block, u, v)`
/// (blocks in reading order).
#[inline]
fn convert(pixels: &[u32], width: usize, luma: &mut [u8], mut chroma: impl FnMut(usize, u8, u8)) {
    let half = width / 2;
    for (row, (source, target)) in pixels
        .chunks_exact(width * 2)
        .zip(luma.chunks_exact_mut(width * 2))
        .enumerate()
    {
        let (top, bottom) = source.split_at(width);
        let (luma_top, luma_bottom) = target.split_at_mut(width);
        let pairs = top.as_chunks::<2>().0.iter().zip(bottom.as_chunks::<2>().0);
        let luma_pairs = luma_top
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(luma_bottom.as_chunks_mut::<2>().0);
        for (x, ((top, bottom), (luma_top, luma_bottom))) in pairs.zip(luma_pairs).enumerate() {
            let block = [top[0], top[1], bottom[0], bottom[1]];
            *luma_top = [y_of(block[0]), y_of(block[1])];
            *luma_bottom = [y_of(block[2]), y_of(block[3])];
            let (r, g, b) = block.iter().fold((2, 2, 2), |(r, g, b), &p| {
                let (pr, pg, pb) = channels(p);
                (r + pr, g + pg, b + pb)
            });
            let (r, g, b) = (r / 4, g / 4, b / 4);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 16..=240
            chroma(
                row * half + x,
                (((-38 * r - 74 * g + 112 * b) >> 8) + 128) as u8,
                (((112 * r - 94 * g - 18 * b) >> 8) + 128) as u8,
            );
        }
    }
}

fn channels(pixel: u32) -> (i32, i32, i32) {
    #[allow(clippy::cast_possible_wrap)] // bytes
    let rgb = (
        (pixel >> 16 & 0xff) as i32,
        (pixel >> 8 & 0xff) as i32,
        (pixel & 0xff) as i32,
    );
    rgb
}

fn y_of(pixel: u32) -> u8 {
    let (r, g, b) = channels(pixel);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 16..=235
    let y = (((66 * r + 129 * g + 25 * b) >> 8) + 16) as u8;
    y
}

/// Writes `pixels` (`width` x `height`, both even) to `out` as NV12: the
/// luma plane, then the colour planes interleaved (what hardware encoders
/// take).
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn nv12(pixels: &[u32], width: usize, height: usize, out: &mut [u8]) {
    let (luma, colour) = out.split_at_mut(width * height);
    convert(pixels, width, luma, |block, u, v| {
        colour[block * 2] = u;
        colour[block * 2 + 1] = v;
    });
}

/// A picture in planar YUV 4:2:0 (what `OpenH264` takes).
#[derive(Debug)]
pub(super) struct I420 {
    size: (usize, usize),
    data: Vec<u8>,
}

impl I420 {
    pub(super) fn new(width: usize, height: usize) -> Self {
        Self {
            size: (width, height),
            data: vec![0; width * height * 3 / 2],
        }
    }

    /// Converts `pixels` (exactly this picture's size).
    pub(super) fn read(&mut self, pixels: &[u32]) {
        let (width, height) = self.size;
        let (luma, colour) = self.data.split_at_mut(width * height);
        let (u_plane, v_plane) = colour.split_at_mut(width * height / 4);
        convert(pixels, width, luma, |block, u, v| {
            u_plane[block] = u;
            v_plane[block] = v;
        });
    }
}

impl YUVSource for I420 {
    fn dimensions(&self) -> (usize, usize) {
        self.size
    }

    fn strides(&self) -> (usize, usize, usize) {
        (self.size.0, self.size.0 / 2, self.size.0 / 2)
    }

    fn y(&self) -> &[u8] {
        &self.data[..self.size.0 * self.size.1]
    }

    fn u(&self) -> &[u8] {
        let luma = self.size.0 * self.size.1;
        &self.data[luma..luma + luma / 4]
    }

    fn v(&self) -> &[u8] {
        let luma = self.size.0 * self.size.1;
        &self.data[luma + luma / 4..]
    }
}

#[cfg(test)]
mod tests {
    use openh264::formats::{ArgbSliceU32, YUVBuffer};

    use super::*;

    fn noise(width: usize, height: usize) -> Vec<u32> {
        let mut seed = 0x1234_5678_u32;
        (0..width * height)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed & 0x00ff_ffff
            })
            .collect()
    }

    #[test]
    fn the_colours_match_openh264s_conversion() {
        let (width, height) = (64, 32);
        let pixels = noise(width, height);
        let mut reference = YUVBuffer::new(width, height);
        reference.read_rgb(ArgbSliceU32::new(&pixels, (width, height)));
        let mut ours = I420::new(width, height);
        ours.read(&pixels);
        for (plane, (a, b)) in [
            (reference.y(), ours.y()),
            (reference.u(), ours.u()),
            (reference.v(), ours.v()),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(a.len(), b.len());
            // Rounding differs by one at most.
            let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(1), "plane {plane}: {worst:?}");
        }
    }

    #[test]
    fn nv12_interleaves_the_colour_planes() {
        let (width, height) = (8, 4);
        let pixels = noise(width, height);
        let mut planar = I420::new(width, height);
        planar.read(&pixels);
        let mut out = vec![0; width * height * 3 / 2];
        nv12(&pixels, width, height, &mut out);
        assert_eq!(out[..32], *planar.y());
        let interleaved: Vec<u8> = planar
            .u()
            .iter()
            .zip(planar.v())
            .flat_map(|(&u, &v)| [u, v])
            .collect();
        assert_eq!(out[32..], interleaved);
    }
}
