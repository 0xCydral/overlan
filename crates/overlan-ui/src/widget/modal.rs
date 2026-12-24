//! Modal dialog overlay.
//!
//! ```
//! use overlan_ui::widget::modal::{confirm, modal};
//!
//! #[derive(Clone)]
//! enum Message {
//!     Cancel,
//!     Leave,
//! }
//!
//! # fn view<'a>(page: iced::Element<'a, Message>, open: bool) -> iced::Element<'a, Message> {
//! let dialog = open.then(|| {
//!     confirm(
//!         "Leave network?",
//!         "You will be disconnected from every member.",
//!         "Cancel",
//!         "Leave",
//!         true,
//!         Message::Cancel,
//!         Message::Leave,
//!     )
//! });
//! modal(page, dialog, Some(Message::Cancel))
//! # }
//! ```

use iced::widget::text::Wrapping;
use iced::widget::{column, container, mouse_area, opaque, row, space, stack};
use iced::{Alignment, Element, Length};

use crate::style::container as shapes;
use crate::theme::color;
use crate::theme::font;
use crate::theme::metrics::{SPACE_LG, SPACE_XM, TEXT_BASE, TEXT_LARGE};
use crate::widget::button::{Variant, button};
use crate::widget::scroll::scroll;

/// Width of a dialog, in pixels.
pub const DIALOG_WIDTH: f32 = 420.0;

/// A dialog box: title, body and a right-aligned row of actions.
pub fn dialog<'a, Message: 'a>(
    title: &str,
    body: impl Into<Element<'a, Message>>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let actions = row![space::horizontal()]
        .extend(actions)
        .spacing(8)
        .align_y(Alignment::Center);

    container(
        column![
            iced::widget::text(title.to_owned())
                .size(TEXT_LARGE)
                .font(font::BOLD)
                .color(color::TEXT),
            body.into(),
            actions,
        ]
        .spacing(12),
    )
    .padding(SPACE_XM)
    .width(Length::Fixed(DIALOG_WIDTH))
    .style(shapes::dialog)
    .into()
}

/// The box of a larger dialog, `width` wide, around any `content`. It keeps
/// clear of the edges of the window and scrolls when it is taller.
pub fn boxed<'a, Message: 'a>(content: impl Into<Element<'a, Message>>, width: f32) -> Element<'a, Message> {
    container(
        container(scroll(container(content).padding(SPACE_XM)))
            .width(Length::Fixed(width))
            .style(shapes::dialog),
    )
    .padding(SPACE_LG)
    .into()
}

/// A confirmation dialog with a wrapping `text`, a secondary cancel button
/// and a primary (or, when `danger`, red) confirm button.
pub fn confirm<'a, Message: Clone + 'a>(
    title: &str,
    text: &str,
    cancel_label: &str,
    confirm_label: &str,
    danger: bool,
    on_cancel: Message,
    on_confirm: Message,
) -> Element<'a, Message> {
    let variant = if danger { Variant::Danger } else { Variant::Primary };

    dialog(
        title,
        iced::widget::text(text.to_owned())
            .size(TEXT_BASE)
            .line_height(iced::Pixels(20.0))
            .color(color::TEXT_SOFT)
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill),
        vec![
            button(cancel_label).on_press(on_cancel).into(),
            button(confirm_label).variant(variant).on_press(on_confirm).into(),
        ],
    )
}

/// Draws `dialog` over `base`, a little above its middle, behind a flat translucent scrim that
/// also blocks pointer input to `base`. With `None` nothing is drawn over
/// `base`.
///
/// The result is always a [`stack!`] whose first child is `base`, so the
/// widget tree of `base` (scroll offsets, focus, ...) is preserved when the
/// dialog opens and closes.
///
/// `on_blur` is emitted when the scrim (not the dialog) is pressed; pass
/// `None` for a dialog that can only be closed through its own buttons.
pub fn modal<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    dialog: Option<Element<'a, Message>>,
    on_blur: Option<Message>,
) -> Element<'a, Message> {
    let layer: Element<'a, Message> = match dialog {
        None => space().into(),
        Some(dialog) => {
            // Above the middle, where the eyes already are.
            let place = column![
                space().height(Length::FillPortion(28)),
                opaque(dialog),
                space().height(Length::FillPortion(60)),
            ];
            let scrim = container(place)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .style(shapes::scrim);

            let mut area = mouse_area(scrim);
            if let Some(message) = on_blur {
                area = area.on_press(message);
            }
            opaque(area)
        }
    };

    stack![base.into(), layer].into()
}
