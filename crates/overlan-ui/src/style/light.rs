//! The one light of the design: it falls from above.
//!
//! A plane is a soft vertical gradient, a 1px ring and a brighter line along
//! its top edge. [`Look`] describes one and [`paint`] draws it; widgets of
//! stock iced, whose style is a single quad, get the same light from
//! [`lit`], a gradient whose first rows are the bright edge.

use iced::advanced::Renderer as _;
use iced::advanced::renderer::Quad;
use iced::gradient::Linear;
use iced::{Background, Border, Color, Radians, Rectangle, Shadow, Vector};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, RADIUS, RADIUS_CARD, RADIUS_DIALOG, RADIUS_SHEET, RADIUS_SMALL};

/// The angle of a gradient that runs from the top down.
const DOWN: Radians = Radians(std::f32::consts::PI);
/// The angle of the tint of a cover: from the left, falling a little.
const SLANT: Radians = Radians(100.0 * std::f32::consts::PI / 180.0);
/// Strength of the tint of a cover where it starts.
const TINT: f32 = 0.1;
/// The part of a plane the tint of a cover reaches.
const TINT_REACH: f32 = 0.72;
/// The angle of a gradient that runs from left to right.
const ACROSS: Radians = Radians(std::f32::consts::FRAC_PI_2);

/// What a plane is made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Material {
    /// The sheet that holds a page, on the window's ground.
    Sheet,
    /// The inspector: a panel raised over the sheet.
    Panel,
    /// A group of things on the sheet or on a panel.
    Card,
    /// A hollow in a plane: fields, drawings, a segmented control.
    Well,
    /// A small solid block that stands on a card: a tile, a node.
    Block,
    /// A solid pill standing on a drawing.
    Pill,
    /// The bar along the bottom of the sheet.
    Bar,
    /// A menu, a dialog or the search.
    Popover,
    /// A tooltip or a toast.
    Bubble,
    /// A strip tinted with a color: notices.
    Tinted(Color),
}

/// How a plane is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The fill at the top.
    pub top: Color,
    /// The fill at the bottom.
    pub bottom: Color,
    /// The distance over which `top` becomes `bottom`; the whole height when
    /// `None`.
    pub fade: Option<f32>,
    /// The ring around it.
    pub ring: Color,
    /// The light on its top edge.
    pub edge: Color,
    /// Corner radius.
    pub radius: f32,
    /// The color of a cover, faintly over the fill from the left.
    pub tint: Option<Color>,
    /// What it casts on the plane below. Only for opaque fills.
    pub shadow: Shadow,
    /// It is a hollow: shaded under its top edge instead of lit.
    pub hollow: bool,
}

const fn cast(alpha: f32, down: f32, blur: f32) -> Shadow {
    Shadow {
        color: color::black(alpha),
        offset: Vector::new(0.0, down),
        blur_radius: blur,
    }
}

/// The shadow of something small resting on a plane.
pub const CONTACT: Shadow = cast(0.35, 1.0, 3.0);

impl Material {
    /// How this material is drawn.
    #[must_use]
    pub const fn look(self) -> Look {
        let base = Look {
            top: color::white(0.045),
            bottom: color::white(0.028),
            fade: None,
            ring: color::RING,
            edge: color::EDGE,
            radius: RADIUS_CARD,
            tint: None,
            shadow: cast(0.0, 0.0, 0.0),
            hollow: false,
        };
        match self {
            Self::Sheet => Look {
                top: color::SHEET_TOP,
                bottom: color::PANEL,
                fade: Some(240.0),
                radius: RADIUS_SHEET,
                shadow: cast(0.45, 4.0, 14.0),
                ..base
            },
            Self::Panel => Look {
                top: color::PANEL_TOP,
                bottom: color::PANEL_LOW,
                fade: Some(220.0),
                shadow: cast(0.4, 6.0, 18.0),
                ..base
            },
            Self::Card => base,
            Self::Well => Look {
                top: color::black(0.26),
                bottom: color::black(0.26),
                ring: color::white(0.06),
                radius: RADIUS,
                hollow: true,
                ..base
            },
            Self::Block => Look {
                top: color::BLOCK_TOP,
                bottom: color::BLOCK_LOW,
                shadow: CONTACT,
                ..base
            },
            Self::Pill => Look {
                top: color::BLOCK_TOP,
                bottom: color::BLOCK_LOW,
                radius: 14.0,
                shadow: CONTACT,
                ..base
            },
            Self::Bar => Look {
                top: color::BAR_TOP,
                bottom: color::RAISED,
                shadow: cast(0.4, 6.0, 18.0),
                ..base
            },
            Self::Popover => Look {
                top: color::POPOVER_TOP,
                bottom: color::POPOVER_LOW,
                radius: RADIUS_DIALOG,
                shadow: cast(0.6, 14.0, 36.0),
                ..base
            },
            Self::Bubble => Look {
                top: color::BUBBLE_TOP,
                bottom: color::BUBBLE_LOW,
                radius: RADIUS,
                shadow: cast(0.5, 8.0, 24.0),
                ..base
            },
            Self::Tinted(tone) => Look {
                top: color::with_alpha(tone, 0.10),
                bottom: color::with_alpha(tone, 0.07),
                ..base
            },
        }
    }
}

/// The look of a chosen row, tab or segment.
#[must_use]
pub const fn chosen(radius: f32) -> Look {
    Look {
        top: color::white(0.085),
        bottom: color::white(0.055),
        ring: color::white(0.04),
        edge: color::EDGE,
        radius,
        ..Material::Card.look()
    }
}

/// The look of a keycap.
#[must_use]
pub const fn key() -> Look {
    Look {
        radius: RADIUS_SMALL - 1.0,
        edge: color::white(0.1),
        ..Material::Block.look()
    }
}

/// A gradient from `top` to `bottom`, over the first `fade` of `height`.
#[must_use]
pub fn fall(top: Color, bottom: Color, fade: Option<f32>, height: f32) -> Background {
    if top == bottom {
        return Background::Color(top);
    }
    let reach = fade.map_or(1.0, |fade| (fade / height.max(1.0)).clamp(0.01, 1.0));
    Linear::new(DOWN)
        .add_stop(0.0, top)
        .add_stop(reach, bottom)
        .into()
}

/// Like [`fall`] over the whole `height`, with `edge` in the first `rows`
/// pixels: the light on the edge of a control that is one stock quad. Give
/// two rows to a control with a border, which covers the first.
#[must_use]
pub fn lit(top: Color, bottom: Color, edge: Color, rows: f32, height: f32) -> Background {
    let row = rows / height.max(4.0);
    Linear::new(DOWN)
        .add_stop(0.0, edge)
        .add_stop(row * 0.98, edge)
        .add_stop(row, top)
        .add_stop(1.0, bottom)
        .into()
}

/// A gradient from `from` to `to`, left to right.
#[must_use]
pub fn across(from: Color, to: Color) -> Background {
    Linear::new(ACROSS).add_stop(0.0, from).add_stop(1.0, to).into()
}

/// The tint of a cover: faint at the left, gone before the right end.
fn wash(tint: Color) -> Background {
    Linear::new(SLANT)
        .add_stop(0.0, color::with_alpha(tint, TINT))
        .add_stop(TINT_REACH, color::with_alpha(tint, 0.0))
        .into()
}

/// A line of `tone` that fades out over `fade` at both ends of `width`.
#[must_use]
pub fn hairline(tone: Color, fade: f32, width: f32) -> Background {
    let clear = color::with_alpha(tone, 0.0);
    let reach = (fade / width.max(1.0)).clamp(0.0, 0.5);
    Linear::new(ACROSS)
        .add_stop(0.0, clear)
        .add_stop(reach, tone)
        .add_stop(1.0 - reach, tone)
        .add_stop(1.0, clear)
        .into()
}

/// Draws one flat quad.
pub(crate) fn fill(
    renderer: &mut iced::Renderer,
    bounds: Rectangle,
    radius: f32,
    background: impl Into<Background>,
) {
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..Quad::default()
        },
        background,
    );
}

/// Draws a plane of `look` in `bounds`: its shadow and fill, the ring, then
/// the light (or the shade) of its top edge.
pub fn paint(renderer: &mut iced::Renderer, bounds: Rectangle, look: &Look) {
    if bounds.width < 1.0 || bounds.height < 1.0 {
        return;
    }
    let radius = look.radius.min(bounds.width / 2.0).min(bounds.height / 2.0);
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            shadow: look.shadow,
            ..Quad::default()
        },
        fall(look.top, look.bottom, look.fade, bounds.height),
    );
    if let Some(tint) = look.tint {
        fill(renderer, bounds, radius, wash(tint));
    }
    if look.ring.a > 0.0 {
        // The ring is a quad of its own: a translucent border of a filled
        // quad would replace the fill under it instead of lying on it.
        renderer.fill_quad(
            Quad {
                bounds,
                border: Border {
                    color: look.ring,
                    width: BORDER_WIDTH,
                    radius: radius.into(),
                },
                ..Quad::default()
            },
            Color::TRANSPARENT,
        );
    }
    let inner = Rectangle {
        x: bounds.x + radius * 0.5,
        width: bounds.width - radius,
        height: 1.0,
        ..bounds
    };
    if look.hollow {
        fill(
            renderer,
            Rectangle {
                y: bounds.y + 1.0,
                height: 3.0_f32.min(bounds.height),
                ..inner
            },
            0.0,
            fall(color::black(0.28), color::black(0.0), None, 3.0),
        );
        fill(
            renderer,
            Rectangle {
                y: bounds.y + bounds.height,
                ..inner
            },
            0.0,
            hairline(color::white(0.03), radius, inner.width),
        );
    } else if look.edge.a > 0.0 {
        fill(renderer, inner, 0.0, hairline(look.edge, radius, inner.width));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_opaque_planes_cast_a_shadow() {
        for material in [
            Material::Sheet,
            Material::Panel,
            Material::Card,
            Material::Well,
            Material::Block,
            Material::Pill,
            Material::Bar,
            Material::Popover,
            Material::Bubble,
            Material::Tinted(color::WARN),
        ] {
            let look = material.look();
            if look.top.a < 1.0 {
                assert!(look.shadow.color.a <= 0.0, "{material:?}");
            }
        }
    }

    #[test]
    fn a_flat_fill_needs_no_gradient() {
        assert_eq!(
            fall(color::PANEL, color::PANEL, None, 10.0),
            Background::Color(color::PANEL)
        );
    }
}
