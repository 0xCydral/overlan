//! Segmented control, for example `Espanol | English`.

use iced::widget::{button, container, row};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::style::light::{CONTACT, lit};
use crate::theme::metrics::{CONTROL_HEIGHT, RADIUS_SMALL, TEXT_BASE};
use crate::theme::{color, font};
use crate::widget::plane::well;

const FRAME: f32 = 2.0;

/// A segmented control: a row of mutually exclusive options.
///
/// `current` is compared with each option's value; pressing an option emits
/// `on_select(value)`.
///
/// ```
/// use overlan_ui::widget::segmented::segmented;
///
/// #[derive(Clone, PartialEq)]
/// enum Language {
///     Spanish,
///     English,
/// }
///
/// #[derive(Clone)]
/// enum Message {
///     Language(Language),
/// }
///
/// fn view(current: &Language) -> iced::Element<'_, Message> {
///     segmented(
///         [("Espa\u{f1}ol", Language::Spanish), ("English", Language::English)],
///         current,
///         Message::Language,
///     )
/// }
/// ```
pub fn segmented<'a, Message, Value, Label>(
    options: impl IntoIterator<Item = (Label, Value)>,
    current: &Value,
    on_select: impl Fn(Value) -> Message,
) -> Element<'a, Message>
where
    Message: Clone + 'a,
    Value: Clone + PartialEq,
    Label: Into<String>,
{
    segment_group(options.into_iter().map(|(label, value)| {
        let selected = value == *current;
        let label = iced::widget::text(label.into())
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(if selected { color::TEXT } else { color::TEXT_2 })
            .wrapping(iced::widget::text::Wrapping::None);
        segment(label, selected, 12.0, on_select(value))
    }))
}

/// Puts `segments` side by side in a hollow, as high as a control.
pub(crate) fn segment_group<'a, Message: 'a>(
    segments: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    well(container(row(segments)).padding(FRAME).height(CONTROL_HEIGHT)).into()
}

/// One segment; the `selected` one stands out of the hollow.
pub(crate) fn segment<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    selected: bool,
    padding: f32,
    on_press: Message,
) -> Element<'a, Message> {
    let height = CONTROL_HEIGHT - 2.0 * FRAME;
    button(container(content).height(Length::Fill).align_y(Alignment::Center))
        .height(height)
        .padding(Padding::from([0.0, padding]))
        .on_press(on_press)
        .style(move |_theme, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: if selected {
                    Some(lit(
                        color::SEGMENT_TOP,
                        color::SEGMENT_LOW,
                        color::SEGMENT_EDGE,
                        1.0,
                        height,
                    ))
                } else {
                    hovered.then(|| color::white(0.04).into())
                },
                text_color: color::TEXT,
                border: Border {
                    radius: RADIUS_SMALL.into(),
                    ..Border::default()
                },
                shadow: if selected {
                    CONTACT
                } else {
                    iced::Shadow::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}
