//! Text for the overlay: Inter (SIL Open Font License, `assets/fonts`),
//! rasterized with fontdue and cached per character and size.

use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-Bold.ttf");

/// Regular or bold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Weight {
    Regular,
    Bold,
}

type Glyph = (Metrics, Vec<u8>);

/// The fonts and the glyphs drawn so far.
pub(crate) struct Fonts {
    regular: Option<Font>,
    bold: Option<Font>,
    cache: HashMap<(char, u32, Weight), Option<Glyph>>,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts")
            .field("glyphs", &self.cache.len())
            .finish_non_exhaustive()
    }
}

impl Fonts {
    pub(crate) fn new() -> Self {
        let load = |bytes: &[u8]| {
            Font::from_bytes(bytes, FontSettings::default())
                .map_err(|error| tracing::warn!(%error, "cannot read the overlay font"))
                .ok()
        };
        Self {
            regular: load(REGULAR),
            bold: load(BOLD),
            cache: HashMap::new(),
        }
    }

    fn font(&self, weight: Weight) -> Option<&Font> {
        match weight {
            Weight::Regular => self.regular.as_ref(),
            Weight::Bold => self.bold.as_ref().or(self.regular.as_ref()),
        }
    }

    fn glyph(&mut self, c: char, px: u32, weight: Weight) -> Option<&Glyph> {
        if !self.cache.contains_key(&(c, px, weight)) {
            #[allow(clippy::cast_precision_loss)] // pixel sizes are small
            let glyph = {
                let font = self.font(weight)?;
                // A character the font lacks (an emoji in a name) is left
                // out rather than drawn as a box.
                (c.is_whitespace() || font.lookup_glyph_index(c) != 0).then(|| font.rasterize(c, px as f32))
            };
            // Keep the cache bounded (sizes change with the window scale).
            if self.cache.len() > 4096 {
                self.cache.clear();
            }
            self.cache.insert((c, px, weight), glyph);
        }
        self.cache.get(&(c, px, weight))?.as_ref()
    }

    /// The width of `text` in pixels.
    pub(crate) fn width(&mut self, text: &str, px: u32, weight: Weight) -> i32 {
        let mut width = 0.0f32;
        for c in text.chars() {
            if let Some((metrics, _)) = self.glyph(c, px, weight) {
                width += metrics.advance_width;
            }
        }
        #[allow(clippy::cast_possible_truncation)] // a line of text
        let width = width.ceil() as i32;
        width
    }

    /// Draws `text` with its baseline at `y`, starting at `x`, blending
    /// `color` over what is in `canvas` (`0x00RRGGBB`, `stride` wide).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        canvas: &mut [u32],
        stride: usize,
        x: i32,
        y: i32,
        text: &str,
        px: u32,
        weight: Weight,
        color: u32,
    ) {
        let height = i32::try_from(canvas.len() / stride.max(1)).unwrap_or(0);
        let stride_i = i32::try_from(stride).unwrap_or(0);
        let mut pen = 0.0f32;
        for c in text.chars() {
            let Some((metrics, coverage)) = self.glyph(c, px, weight) else {
                continue;
            };
            #[allow(clippy::cast_possible_truncation)] // on-screen positions
            let left = x + pen.round() as i32 + metrics.xmin;
            let top = y - metrics.ymin - i32::try_from(metrics.height).unwrap_or(0);
            for row in 0..metrics.height {
                let cy = top + i32::try_from(row).unwrap_or(0);
                if cy < 0 || cy >= height {
                    continue;
                }
                for column in 0..metrics.width {
                    let cx = left + i32::try_from(column).unwrap_or(0);
                    if cx < 0 || cx >= stride_i {
                        continue;
                    }
                    let alpha = coverage[row * metrics.width + column];
                    if alpha == 0 {
                        continue;
                    }
                    #[allow(clippy::cast_sign_loss)] // checked to be inside
                    let at = (cy * stride_i + cx) as usize;
                    canvas[at] = blend(canvas[at], color, alpha);
                }
            }
            pen += metrics.advance_width;
        }
    }
}

/// `over` on top of `under` with coverage `alpha` (0..=255).
pub(crate) fn blend(under: u32, over: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let mix = |shift: u32| {
        let (u, o) = ((under >> shift) & 0xFF, (over >> shift) & 0xFF);
        ((o * a + u * (255 - a) + 127) / 255) << shift
    };
    mix(16) | mix(8) | mix(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blending_goes_from_under_to_over() {
        assert_eq!(blend(0x00_0000, 0xFF_FFFF, 0), 0);
        assert_eq!(blend(0x00_0000, 0xFF_FFFF, 255), 0xFF_FFFF);
        assert_eq!(blend(0x00_0000, 0x00_00FF, 128) & 0xFF, 128);
    }

    #[test]
    fn text_has_width_and_lands_on_the_canvas() {
        let mut fonts = Fonts::new();
        let wide = fonts.width("Jugadores", 16, Weight::Regular);
        assert!(wide > fonts.width("J", 16, Weight::Regular));
        let mut canvas = vec![0u32; 200 * 40];
        fonts.draw(&mut canvas, 200, 4, 30, "Hola", 20, Weight::Bold, 0xFF_FFFF);
        assert!(canvas.iter().any(|&p| p != 0));
    }
}
