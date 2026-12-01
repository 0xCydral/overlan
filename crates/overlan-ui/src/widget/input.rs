//! Text inputs.

use iced::advanced::text::highlighter::PlainText;
use iced::widget::{TextEditor, TextInput, text_editor, text_input};
use iced::{Length, Padding, Pixels};

use crate::style::input as style;
use crate::theme::metrics::TEXT_BASE;

/// Line height that, with the vertical padding below, gives a 30px control.
const LINE_HEIGHT: f32 = 18.0;

/// Height of a multiline input, in pixels.
pub const AREA_HEIGHT: f32 = 88.0;

/// A single-line text input: 30px high, raised background, 1px strong
/// border, accent border while focused.
///
/// Add `.on_input(..)` to make it editable (without it the input is
/// disabled), plus any other [`TextInput`] option.
pub fn field<'a, Message: Clone + 'a>(placeholder: &str, value: &str) -> TextInput<'a, Message> {
    text_input(placeholder, value)
        .size(TEXT_BASE)
        .line_height(Pixels(LINE_HEIGHT))
        .padding(Padding::from([6.0, 11.0]))
        .style(style::input)
}

/// A multiline text editor with the same look as [`field`].
///
/// The caller owns the [`text_editor::Content`] in its state and forwards
/// [`text_editor::Action`]s to it:
///
/// ```
/// use iced::widget::text_editor::{Action, Content};
/// use overlan_ui::widget::input;
///
/// #[derive(Clone)]
/// enum Message {
///     Edit(Action),
/// }
///
/// fn view(content: &Content) -> iced::Element<'_, Message> {
///     input::area(content, "Describe the problem").on_action(Message::Edit).into()
/// }
/// ```
pub fn area<'a, Message: Clone + 'a>(
    content: &'a text_editor::Content,
    placeholder: &str,
) -> TextEditor<'a, PlainText, Message> {
    text_editor(content)
        .placeholder(placeholder.to_owned())
        .size(TEXT_BASE)
        .padding(Padding::from([8.0, 10.0]))
        .height(Length::Fixed(AREA_HEIGHT))
        .style(style::editor)
}
