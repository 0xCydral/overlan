//! Segmented control, for example `Espanol | English`.

use iced::widget::{button, container, row};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::theme::color;
use crate::theme::metrics::{BORDER_WIDTH, CONTROL_HEIGHT, RADIUS, TEXT_BASE};

const FRAME: f32 = 2.0;

/// A segmented control: a row of mutually exclusive options.
///
/// `selected` is compared with each option's value; pressing an option emits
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
    selected: &Value,
    on_select: impl Fn(Value) -> Message,
) -> Element<'a, Message>
where
    Message: Clone + 'a,
    Value: Clone + PartialEq,
    Label: Into<String>,
{
    let segment_height = CONTROL_HEIGHT - 2.0 * FRAME;

    let segments = options.into_iter().map(|(label, value)| {
        let is_selected = value == *selected;
        let label = container(iced::widget::text(label.into()).size(TEXT_BASE))
            .height(Length::Fill)
            .align_y(Alignment::Center);

        button(label)
            .height(segment_height)
            .padding(Padding::from([0.0, 14.0]))
            .on_press(on_select(value))
            .style(move |_theme, status| segment(is_selected, status))
            .into()
    });

    container(row(segments).spacing(0))
        .padding(FRAME)
        .height(CONTROL_HEIGHT)
        .style(|_theme| container::Style {
            background: Some(Background::Color(color::RAISED)),
            border: Border {
                color: color::BORDER_STRONG,
                width: BORDER_WIDTH,
                radius: RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn segment(is_selected: bool, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let (background, text_color) = if is_selected {
        (Some(color::ACTIVE), color::TEXT)
    } else if hovered {
        (None, color::TEXT)
    } else {
        (None, color::MUTED)
    };

    button::Style {
        background: background.map(Background::Color),
        text_color,
        border: Border {
            radius: (RADIUS - 1.0).into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}
