//! The color of a cover, to tint the card of its game.

use image::DynamicImage;

/// Parts of the color circle that are counted apart.
const HUES: usize = 24;
/// The brightest channel of a tint: covers from dark to light tint alike.
const BRIGHTNESS: f32 = 0.85;
/// Under this much color in all, a cover is grey.
const COLORLESS: f32 = 0.03;
/// The tint of a cover without a color of its own.
const GREY: [u8; 3] = [138, 143, 152];
/// How many pixels are looked at along each side, about.
const SAMPLES: u32 = 96;

/// The colors of one part of the circle, added up.
#[derive(Clone, Copy, Default)]
struct Share {
    sum: [f32; 3],
    weight: f32,
}

/// The color that stands out most in `art`: the hue with the most color in
/// it, as bright as every other tint.
pub(super) fn of(art: &DynamicImage) -> [u8; 3] {
    let art = art.to_rgba8();
    let step = |length: u32| usize::try_from((length / SAMPLES).max(1)).unwrap_or(1);
    let mut shares = [Share::default(); HUES];
    let mut seen = 0.0_f32;
    for row in art.rows().step_by(step(art.height())) {
        for pixel in row.step_by(step(art.width())) {
            let [r, g, b, a] = pixel.0.map(|channel| f32::from(channel) / 255.0);
            if a < 0.5 {
                continue;
            }
            seen += 1.0;
            let most = r.max(g).max(b);
            let color = most - r.min(g).min(b);
            if color < 0.08 {
                continue;
            }
            // Pale and dark pixels count less than colorful ones; not much
            // less, or a small bright sticker would beat a large soft area.
            let weight = color;
            let share = &mut shares[part_of(r, g, b, most, color)];
            share.weight += weight;
            for (sum, channel) in share.sum.iter_mut().zip([r, g, b]) {
                *sum += channel * weight;
            }
        }
    }
    let total: f32 = shares.iter().map(|share| share.weight).sum();
    if total <= seen * COLORLESS {
        return GREY;
    }
    // A hue on the border of two parts is in both: neighbors count too.
    let around = |index: usize| [(index + HUES - 1) % HUES, index, (index + 1) % HUES];
    let best = (0..HUES)
        .max_by(|&a, &b| {
            let weight = |index| around(index).iter().map(|&i| shares[i].weight).sum::<f32>();
            weight(a).total_cmp(&weight(b))
        })
        .unwrap_or_default();
    let mut sum = [0.0; 3];
    for index in around(best) {
        for (sum, part) in sum.iter_mut().zip(shares[index].sum) {
            *sum += part;
        }
    }
    let top = sum.iter().copied().fold(f32::EPSILON, f32::max);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    sum.map(|channel| (channel / top * BRIGHTNESS * 255.0).round() as u8)
}

/// The part of the color circle a pixel is in.
fn part_of(r: f32, g: f32, b: f32, most: f32, color: f32) -> usize {
    let sixth = if r >= most {
        ((g - b) / color).rem_euclid(6.0)
    } else if g >= most {
        (b - r) / color + 2.0
    } else {
        (r - g) / color + 4.0
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let part = (sixth / 6.0 * HUES as f32) as usize;
    part % HUES
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    fn picture(pixel: impl Fn(u32, u32) -> [u8; 3]) -> DynamicImage {
        RgbImage::from_fn(300, 420, |x, y| Rgb(pixel(x, y))).into()
    }

    #[test]
    fn the_largest_colorful_part_wins_over_white_and_black() {
        let [r, g, b] = of(&picture(|x, y| match (x, y) {
            (_, 0..150) => [250, 250, 250],
            (0..60, _) => [20, 60, 200],
            (_, 150..380) => [150, 30, 40],
            _ => [0, 0, 0],
        }));
        assert_eq!(r, 217, "as bright as every tint");
        assert!(g < 60 && b < 80, "{g} {b}");
    }

    #[test]
    fn a_dark_and_a_light_cover_of_a_color_tint_alike() {
        let dark = of(&picture(|_, _| [90, 45, 18]));
        let light = of(&picture(|_, _| [250, 125, 50]));
        for (a, b) in dark.into_iter().zip(light) {
            assert!(a.abs_diff(b) <= 1, "{dark:?} {light:?}");
        }
    }

    #[test]
    fn a_grey_or_empty_cover_is_grey() {
        assert_eq!(of(&picture(|x, _| [u8::try_from(x / 2).unwrap_or(0); 3])), GREY);
        assert_eq!(of(&DynamicImage::new_rgba8(10, 10)), GREY);
    }

    #[test]
    fn a_small_bright_sticker_does_not_beat_a_large_soft_area() {
        let [r, g, _] = of(&picture(|x, y| match (x, y) {
            (0..80, 0..80) => [250, 210, 0],
            _ => [120, 190, 140],
        }));
        assert!(g > r, "green, not yellow: {r} {g}");
    }
}
