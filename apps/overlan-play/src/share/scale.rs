//! Smaller pictures, for the lighter stream and for slow connections.
//!
//! A weak PC cannot decode 1080p in time, and the host rarely has room for
//! two encoders at that size: the lighter stream's pictures fit 1280x720.
//! Every pixel of the source counts by the area it covers, so thin lines and
//! text keep an even weight.

use crate::libretro::host::Frame;

/// The lighter stream's pictures fit this.
pub(crate) const LIGHT: (u32, u32) = (1280, 720);
/// Those for a connection that carries very little fit this.
pub(crate) const SMALL: (u32, u32) = (960, 540);

/// The size a `width` x `height` picture has when it has to fit `most`: its
/// own when it does (less an odd row or column, as every encoder cuts it),
/// else the largest of the same shape that does, in even numbers.
pub(crate) fn fitted(width: u32, height: u32, most: (u32, u32)) -> (u32, u32) {
    let (width, height) = (width & !1, height & !1);
    if width <= most.0 && height <= most.1 {
        return (width, height);
    }
    let (w, h) = (u64::from(width), u64::from(height));
    let (most_w, most_h) = (u64::from(most.0), u64::from(most.1));
    // The side that is over by more decides.
    let (w, h) = if w * most_h >= h * most_w {
        (most_w, (h * most_w + w / 2) / w)
    } else {
        ((w * most_h + h / 2) / h, most_h)
    };
    let even = |side: u64| u32::try_from(side & !1).unwrap_or(2).max(2);
    (even(w), even(h))
}

/// Scales `frame` down into `out` to fit `most`; `false` when it goes as it
/// is (it fits, or its pixels are not all there).
pub(crate) fn fit(frame: &Frame, most: (u32, u32), out: &mut Frame) -> bool {
    let (width, height) = fitted(frame.width, frame.height, most);
    let source = (frame.width as usize, frame.height as usize);
    if (width, height) == (frame.width & !1, frame.height & !1) || frame.pixels.len() < source.0 * source.1 {
        return false;
    }
    out.width = width;
    out.height = height;
    // Halved first while it is at least twice as big, so that what is left
    // is a step between one and two, where a pixel covers three at most.
    let mut halved = Vec::new();
    let mut size = source;
    let (width, height) = (width as usize, height as usize);
    while size.0 >= width * 2 && size.1 >= height * 2 {
        let from = if halved.is_empty() { &frame.pixels } else { &halved };
        let smaller = halve(from, size);
        halved = smaller;
        size = (size.0 / 2, size.1 / 2);
    }
    if size == (width, height) {
        out.pixels = halved;
        return true;
    }
    let from = if halved.is_empty() { &frame.pixels } else { &halved };
    shrink(from, size, (width, height), &mut out.pixels);
    true
}

/// The two halves of a pixel's channels, each with room above it to add up
/// weighted values: red and blue, and green.
const RED_BLUE: u32 = 0x00ff_00ff;
const GREEN: u32 = 0x0000_ff00;

/// Averages every two by two pixels into one.
fn halve(from: &[u32], size: (usize, usize)) -> Vec<u32> {
    let mut out = Vec::with_capacity((size.0 / 2) * (size.1 / 2));
    for rows in from.chunks_exact(size.0 * 2).take(size.1 / 2) {
        let (top, bottom) = rows.split_at(size.0);
        out.extend(
            top.as_chunks::<2>()
                .0
                .iter()
                .zip(bottom.as_chunks::<2>().0)
                .map(|(&[a, b], &[c, d])| {
                    let sum = |mask: u32| (a & mask) + (b & mask) + (c & mask) + (d & mask);
                    ((sum(RED_BLUE) + 0x0002_0002) >> 2) & RED_BLUE | ((sum(GREEN) + 0x200) >> 2) & GREEN
                }),
        );
    }
    out
}

/// The pixels one output pixel covers: the first, and the weight (of 256) of
/// it and the two after it.
#[derive(Clone, Copy)]
struct Cover {
    first: usize,
    weights: [u32; 3],
}

/// What each of `to` output pixels covers of `from` ones (at most two each).
fn covers(from: usize, to: usize) -> Vec<Cover> {
    (0..to)
        .map(|at| {
            // In steps of 1/to of a source pixel, so everything is whole.
            let (start, end) = (at * from, (at + 1) * from);
            // Three in a row are always read: the last ones move back.
            let first = (start / to).min(from.saturating_sub(3));
            let part = |pixel: usize| {
                let covered = end.min((pixel + 1) * to).saturating_sub(start.max(pixel * to));
                (covered * 256 + from / 2) / from
            };
            let (left, right) = (part(first), part(first + 2));
            // The middle takes what rounding left, so a flat area stays flat.
            #[allow(clippy::cast_possible_truncation)] // at most 256
            let weights = [left, 256 - left - right, right].map(|w| w as u32);
            Cover { first, weights }
        })
        .collect()
}

/// Scales down by a step between one and two both ways.
fn shrink(from: &[u32], size: (usize, usize), to: (usize, usize), out: &mut Vec<u32>) {
    out.resize(to.0 * to.1, 0);
    if size.0 < 3 || size.1 < 3 {
        return;
    }
    if size.0 * 2 == to.0 * 3 && size.1 * 2 == to.1 * 3 {
        return three_to_two(from, size.0, out);
    }
    let columns = covers(size.0, to.0);
    // One row, already scaled the other way.
    let mut row = vec![0u32; size.0];
    for (cover, made) in covers(size.1, to.1).iter().zip(out.chunks_exact_mut(to.0)) {
        let line = |n: usize| &from[(cover.first + n) * size.0..][..size.0];
        for (((mixed, &x), &y), &z) in row.iter_mut().zip(line(0)).zip(line(1)).zip(line(2)) {
            *mixed = mix([x, y, z], cover.weights);
        }
        for (pixel, column) in made.iter_mut().zip(&columns) {
            if let Some(&[x, y, z]) = row.get(column.first..column.first + 3) {
                *pixel = mix([x, y, z], column.weights);
            }
        }
    }
}

/// 1080p to 720p: every three pixels become two, both ways. The same sums as
/// [`shrink`] with weights known beforehand, which the compiler turns into
/// vector code three times as quick.
fn three_to_two(from: &[u32], width: usize, out: &mut [u32]) {
    // The outer pixel counts whole, the middle one half.
    let two = |outer: u32, middle: u32| mix([outer, middle, 0], [171, 85, 0]);
    let mut row = vec![0u32; width];
    let to = width / 3 * 2;
    for (lines, made) in from.chunks_exact(width * 3).zip(out.chunks_exact_mut(to * 2)) {
        let (top, rest) = lines.split_at(width);
        let (middle, bottom) = rest.split_at(width);
        for (outer, made) in [top, bottom].into_iter().zip(made.chunks_exact_mut(to)) {
            for ((mixed, &x), &y) in row.iter_mut().zip(outer).zip(middle) {
                *mixed = two(x, y);
            }
            for (pair, &[x, y, z]) in made.as_chunks_mut::<2>().0.iter_mut().zip(row.as_chunks::<3>().0) {
                *pair = [two(x, y), two(z, y)];
            }
        }
    }
}

/// Three pixels in one by `weights`, which add up to 256.
#[inline(always)]
#[allow(clippy::inline_always)] // vector code needs the weights in sight
#[allow(clippy::many_single_char_names)] // three pixels, three weights
fn mix([x, y, z]: [u32; 3], [a, b, c]: [u32; 3]) -> u32 {
    let green = |pixel: u32| (pixel & GREEN) >> 8;
    let red_blue = (x & RED_BLUE) * a + (y & RED_BLUE) * b + (z & RED_BLUE) * c + 0x0080_0080;
    let green = green(x) * a + green(y) * b + green(z) * c + 0x80;
    ((red_blue >> 8) & RED_BLUE) | (green & GREEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::field_reassign_with_default)] // elsewhere it has more fields
    fn frame(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u32) -> Frame {
        let mut frame = Frame::default();
        frame.width = width;
        frame.height = height;
        frame.pixels = (0..width * height).map(|i| pixel(i % width, i / width)).collect();
        frame
    }

    #[test]
    fn big_pictures_fit_720p_in_their_own_shape_and_small_ones_stay() {
        for ((width, height), want) in [
            ((1920, 1080), (1280, 720)),
            ((2560, 1440), (1280, 720)),
            ((3840, 2160), (1280, 720)),
            ((1440, 1080), (960, 720)),
            ((2560, 1080), (1280, 540)),
            ((720, 1280), (404, 720)),
            ((1366, 768), (1280, 720)),
            ((1280, 720), (1280, 720)),
            ((1281, 721), (1280, 720)),
            ((640, 480), (640, 480)),
            ((161, 145), (160, 144)),
        ] {
            assert_eq!(fitted(width, height, LIGHT), want, "{width}x{height}");
        }
        let mut out = Frame::default();
        assert!(!fit(&frame(640, 480, |_, _| 1), LIGHT, &mut out));
        // Fewer pixels than it says: left for the encoder to refuse.
        let mut short = frame(1920, 1080, |_, _| 1);
        short.pixels.pop();
        assert!(!fit(&short, LIGHT, &mut out));
        // Shapes no screen has do not trip it.
        for (width, height) in [(60_000, 2), (2, 60_000), (1, 5000)] {
            let odd = frame(width, height, |_, _| 7);
            if fit(&odd, LIGHT, &mut out) {
                assert_eq!(out.pixels.len(), (out.width * out.height) as usize);
            }
        }
    }

    #[test]
    fn a_flat_picture_stays_flat_whatever_the_step() {
        for (width, height) in [(1920, 1080), (1366, 768), (2560, 1440), (3000, 1700)] {
            let mut out = Frame::default();
            assert!(fit(&frame(width, height, |_, _| 0x00ff_80fe), LIGHT, &mut out));
            assert!(out.pixels.iter().all(|&p| p == 0x00ff_80fe), "{width}x{height}");
            assert_eq!(out.pixels.len(), (out.width * out.height) as usize);
        }
    }

    #[test]
    fn half_the_size_is_the_exact_average() {
        let mut out = Frame::default();
        let checked = frame(2560, 1440, |x, y| if (x + y) % 2 == 0 { 0x0064_c800 } else { 0 });
        assert!(fit(&checked, LIGHT, &mut out));
        assert!(out.pixels.iter().all(|&p| p == 0x0032_6400));
    }

    #[test]
    fn every_source_line_weighs_the_same_at_1080p() {
        // One bright column in each of the three places a step of 1.5 has.
        for bright in 0..3 {
            let mut out = Frame::default();
            let lines = frame(1920, 1080, |x, _| if x % 3 == bright { 0x00c0_c0c0 } else { 0 });
            assert!(fit(&lines, LIGHT, &mut out));
            let pair = (out.pixels[600] & 255) + (out.pixels[601] & 255);
            assert!((126..=130).contains(&pair), "column {bright}: {pair}");
        }
    }

    /// `rustc -O --test` on this file alone, or `cargo test --release`.
    #[test]
    #[ignore = "a measurement"]
    fn scaling_1080p_cost() {
        let source = frame(1920, 1080, |x, y| {
            x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)
        });
        let mut out = Frame::default();
        let mut times: Vec<f64> = (0..200)
            .map(|_| {
                let begun = std::time::Instant::now();
                assert!(fit(std::hint::black_box(&source), LIGHT, &mut out));
                std::hint::black_box(&out);
                begun.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        eprintln!(
            "1080p to 720p: median {:.2} ms, worst {:.2} ms",
            times[100], times[199]
        );
    }
}
