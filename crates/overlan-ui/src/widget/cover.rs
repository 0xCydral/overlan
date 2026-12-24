//! Game covers, as objects with a size of their own.

use std::path::Path;

use iced::widget::{container, image};
use iced::{Border, Color, ContentFit, Element, Length};

use crate::icon::Icon;
use crate::style::light::wash;
use crate::theme::color;
use crate::theme::metrics::{RADIUS_CARD, RADIUS_SMALL};
use crate::widget::plane::{Material, plane};

/// The cover in the file at `art`, as large as fits `width` x `height`
/// without cropping it; a tile with a controller when there is none.
pub fn cover<'a, Message: 'a>(art: Option<&Path>, width: f32, height: f32) -> Element<'a, Message> {
    let radius = (height / 12.0).clamp(4.0, RADIUS_SMALL + 2.0);
    let inside: Element<'a, Message> = if let Some(art) = art {
        image(art)
            .content_fit(ContentFit::Contain)
            .border_radius(radius)
            .width(width)
            .height(height)
            .into()
    } else {
        let side = width.min(height);
        plane(
            Material::Block,
            container(Icon::Gamepad.glyph((side * 0.5).clamp(12.0, 16.0), color::MUTED))
                .center(Length::Fixed(side)),
        )
        .radius(radius + 1.0)
        .into()
    };
    container(inside)
        .center_x(Length::Fixed(width))
        .center_y(Length::Fixed(height))
        .into()
}

/// Like [`cover`], in the bottom left corner of its room, for covers that
/// stand in a grid.
pub fn standing<'a, Message: 'a>(art: Option<&Path>, width: f32, height: f32) -> Element<'a, Message> {
    let Some(art) = art else {
        return cover(None, width, height);
    };
    container(
        image(art)
            .content_fit(ContentFit::Contain)
            .border_radius(RADIUS_SMALL),
    )
    .align_left(Length::Fixed(width))
    .align_bottom(Length::Fixed(height))
    .into()
}

/// Lets the color of a cover, `tint`, shine on the card `content` lies on:
/// strongest at its left end, gone before the right one.
pub fn washed<'a, Message: 'a>(
    tint: Option<Color>,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let tint = tint.unwrap_or(Color::TRANSPARENT);
    container(content)
        .style(move |_theme| container::Style {
            background: Some(wash(tint)),
            border: Border {
                radius: RADIUS_CARD.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// A square tile with an icon, for an empty state or a kind of thing.
pub fn icon_tile<'a, Message: 'a>(icon: Icon, size: f32) -> Element<'a, Message> {
    icon_tile_in(icon, size, color::TEXT_SOFT)
}

/// An [`icon_tile`] with its icon in `tone`.
pub fn icon_tile_in<'a, Message: 'a>(icon: Icon, size: f32, tone: Color) -> Element<'a, Message> {
    plane(
        Material::Block,
        container(icon.glyph((size * 0.42).round(), tone)).center(Length::Fixed(size)),
    )
    .radius(size / 4.0)
    .into()
}

/// A square tile with one or two letters: a network, a console.
pub fn letter_tile<'a, Message: 'a>(letters: impl Into<String>, size: f32) -> Element<'a, Message> {
    plane(
        Material::Block,
        container(
            iced::widget::text(letters.into())
                .size((size * 0.36).round())
                .font(crate::theme::font::BOLD)
                .line_height(1.0)
                .color(color::TEXT),
        )
        .center(Length::Fixed(size)),
    )
    .radius(size / 4.0)
    .into()
}

/// A square tile with the short name of a console, up to four letters.
pub fn badge_tile<'a, Message: 'a>(name: impl Into<String>, size: f32) -> Element<'a, Message> {
    plane(
        Material::Block,
        container(
            iced::widget::text(name.into())
                .size(if size > 40.0 { 13.0 } else { 10.0 })
                .font(crate::theme::font::BOLD)
                .line_height(1.0)
                .wrapping(iced::widget::text::Wrapping::None)
                .color(color::TEXT_SOFT),
        )
        .center(Length::Fixed(size)),
    )
    .radius(size / 4.0)
    .into()
}
