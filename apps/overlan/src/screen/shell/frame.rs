//! The room each part of the window gets, and the list-plus-inspector
//! frame that a screen fills.
//!
//! A screen lays out two things: the list part ([`head`] and what it
//! needs under it) and the [`inspector`], a raised panel about what is
//! chosen in the list. [`split`] puts them side by side; in a narrow window
//! it shows one at a time. [`Frame`] tells how much room each one has.

use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Color, Element, Length, Padding, Size};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{CONTENT_WIDTH, GUTTER, INSET, Metrics, SPACE_MD, SPACE_SM};
use overlan_ui::widget::button::icon_button;
use overlan_ui::widget::plane::{Material, plane};
use overlan_ui::widget::say;
use overlan_ui::widget::scroll::scroll;
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

/// Space between the sheet and the edges of the window.
pub(super) const MARGIN: f32 = 8.0;
/// The id of the page's scroll area, to bring it back to the top when the
/// page changes.
pub(crate) const PAGE: &str = "page";
/// The id of the inspector's scroll area, back to the top when it shows
/// something else.
pub(crate) const INSPECTOR: &str = "inspector";

/// How the window is divided. Build it with [`Frame::new`]; every view has
/// it in [`Ctx::frame`](crate::screen::Ctx::frame).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    /// Text sizes, rows and gutters for this window.
    pub(crate) m: Metrics,
    /// Width of the sidebar.
    pub(crate) sidebar: f32,
    /// Width of the list part.
    pub(crate) list: f32,
    /// Width of the inspector panel.
    pub(crate) inspector: f32,
    /// One part at a time: the inspector is a page of its own, with a way
    /// back.
    pub(crate) narrow: bool,
    /// Height of the window.
    height: f32,
}

impl Frame {
    /// Windows narrower than this show one part at a time.
    const NARROW_BELOW: f32 = 1120.0;
    /// The least room of the inspector beside the list.
    const INSPECTOR_MIN: f32 = 452.0;
    /// The least room of the list beside a focused inspector.
    const LIST_MIN: f32 = 420.0;

    /// Divides a window whose content area is `window`.
    pub(crate) fn new(window: Size) -> Self {
        let narrow = window.width < Self::NARROW_BELOW;
        let sidebar = if narrow { 224.0 } else { 248.0 };
        let sheet = (window.width - sidebar - MARGIN).max(0.0);
        let beside = (sheet / 2.14).max(Self::INSPECTOR_MIN);
        Self {
            m: Metrics::for_window(window),
            sidebar,
            list: if narrow { sheet } else { sheet - beside },
            inspector: if narrow {
                sheet - INSET * 2.0
            } else {
                beside - INSET
            },
            narrow,
            height: window.height,
        }
    }

    /// The same window with more room for the inspector: a detail opened on
    /// purpose.
    pub(crate) fn focused(self) -> Self {
        if self.narrow {
            return self;
        }
        let sheet = self.list + self.inspector + INSET;
        let list = (sheet * 0.74 / 1.74).max(Self::LIST_MIN);
        Self {
            list,
            inspector: sheet - list - INSET,
            ..self
        }
    }

    /// Width of the sheet.
    pub(crate) fn sheet(&self) -> f32 {
        if self.narrow {
            self.list
        } else {
            self.list + self.inspector + INSET
        }
    }

    /// There is room for the chat under a list of people.
    pub(crate) fn tall(&self) -> bool {
        self.height >= 808.0
    }

    /// There is room for the chat under the inspector, and for who is
    /// online in the sidebar.
    pub(crate) fn very_tall(&self) -> bool {
        self.height >= 968.0
    }

    /// So short that only the essentials fit.
    pub(crate) fn short(&self) -> bool {
        self.height < Metrics::SHORT_BELOW
    }

    /// There is room for explanations next to the facts.
    pub(crate) fn large(&self) -> bool {
        self.height >= Metrics::LARGE_FROM.height
    }

    /// The buttons of the inspector's head show only their icon.
    pub(crate) fn folds_inspector(&self) -> bool {
        self.inspector < 740.0
    }
}

/// Puts the list and the inspector side by side. In a narrow window only
/// one shows: the inspector when it is `open`, the list otherwise. Without
/// an inspector the list has the whole sheet.
pub(crate) fn split<'a, M: 'a>(
    frame: &Frame,
    list: impl Into<Element<'a, M>>,
    inspector: Option<Element<'a, M>>,
    open: bool,
) -> Element<'a, M> {
    let fill = |content: Element<'a, M>, padding: Padding| {
        container(content)
            .padding(padding)
            .width(Length::Fill)
            .height(Length::Fill)
    };
    match inspector {
        Some(inspector) if frame.narrow && open => fill(inspector, Padding::new(INSET)).into(),
        Some(inspector) if !frame.narrow => row![
            fill(list.into(), Padding::ZERO),
            fill(inspector, Padding::new(INSET).left(0.0)).width(frame.inspector + INSET),
        ]
        .into(),
        _ => fill(list.into(), Padding::ZERO).into(),
    }
}

/// The head of the list part: the page's title, a quiet note (a count) and
/// its actions at the right.
pub(crate) fn head<'a, M: 'a>(
    frame: &Frame,
    title: &str,
    note: String,
    actions: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    let m = &frame.m;
    container(
        row![
            say::title(m, title.to_owned()),
            truncate(note)
                .size(m.body)
                .color(color::TEXT_2)
                .width(Length::Fill),
        ]
        .push(row(actions).spacing(SPACE_SM).align_y(Alignment::Center))
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .padding([0.0, m.pad])
    .height(m.head)
    .align_y(Alignment::Center)
    .into()
}

/// What the head of an [`inspector`] shows.
pub(crate) struct Subject<'a, M> {
    /// A face or a cover before the name.
    pub(crate) mark: Option<Element<'a, M>>,
    /// The name of the person, game, invite or setting.
    pub(crate) title: String,
    /// The line under it: short facts with their colors.
    pub(crate) line: Vec<(String, Color)>,
    /// Buttons at the right.
    pub(crate) actions: Vec<Element<'a, M>>,
    /// The way back to the list, with its name. Give it only where the
    /// inspector is a page of its own.
    pub(crate) back: Option<(String, M)>,
}

/// The inspector: a raised panel with a head about its `subject` and a body
/// that scrolls.
pub(crate) fn inspector<'a, M: Clone + 'a>(
    frame: &Frame,
    subject: Subject<'a, M>,
    body: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let m = &frame.m;
    let mut line = row![].spacing(SPACE_SM).align_y(Alignment::Center);
    for (index, (fact, tone)) in subject.line.into_iter().enumerate() {
        if index > 0 {
            line = line.push(
                container(space())
                    .width(3)
                    .height(3)
                    .style(|_theme| overlan_ui::style::container::filled(color::MUTED, 1.5)),
            );
        }
        line = line.push(truncate(fact).size(m.small).line(18.0).color(tone));
    }
    let title = truncate(subject.title)
        .size(m.title)
        .line(28.0)
        .font(overlan_ui::theme::font::BOLD);
    let back = subject.back.map(|(label, message)| {
        container(tip(
            icon_button(Icon::Back).on_press(message),
            label,
            Position::Bottom,
        ))
        .padding(Padding::ZERO.right(2.0))
    });
    let head = container(
        row![]
            .push(back)
            .push(subject.mark)
            .push(column![title, line].width(Length::Fill))
            .push(row(subject.actions).spacing(SPACE_SM).align_y(Alignment::Center))
            .spacing(14)
            .align_y(Alignment::Center),
    )
    .padding(Padding::ZERO.left(m.pad - 2.0).right(m.pad - 6.0))
    .height(m.head + 16.0)
    .align_y(Alignment::Center);
    let body = scroll(
        container(body)
            .padding(Padding::from([2.0, m.pad - 2.0]).bottom(m.pad))
            .width(Length::Fill),
    )
    .id(INSPECTOR)
    .height(Length::Fill);
    plane(Material::Panel, column![head, body].height(Length::Fill)).into()
}

/// A second panel under the inspector, such as the chat.
// The Library and the administration are the first to need it.
#[allow(dead_code)]
pub(crate) fn panel<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    plane(
        Material::Panel,
        container(content).width(Length::Fill).height(Length::Fill),
    )
    .into()
}

/// A page of one centered column that scrolls: the screens that do not have
/// a list and an inspector.
pub(crate) fn centered_page<'a, M: 'a>(blocks: Vec<Element<'a, M>>) -> Element<'a, M> {
    scroll(
        container(
            container(column(blocks).spacing(16))
                .max_width(CONTENT_WIDTH + GUTTER * 2.0)
                .padding(Padding::from([20.0, GUTTER]).bottom(32.0))
                .width(Length::Fill),
        )
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .id(PAGE)
    .height(Length::Fill)
    .into()
}

/// Like [`centered_page`], filling the height instead of scrolling.
pub(crate) fn centered_fill<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(
        container(content)
            .max_width(CONTENT_WIDTH + GUTTER * 2.0)
            .padding(Padding::from([20.0, GUTTER]))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .into()
}

/// A line of text that wraps and takes the whole width.
pub(crate) fn wrapped<'a, M: 'a>(line: text::Text<'a>) -> Element<'a, M> {
    line.wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_window_shows_both_parts_and_a_narrow_one_only_one() {
        let wide = Frame::new(Size::new(1296.0, 859.0));
        assert!(!wide.narrow && wide.tall() && !wide.very_tall());
        assert!((wide.sheet() - 1040.0).abs() < 0.01);
        assert!(wide.inspector >= 440.0 && wide.list > wide.inspector);

        let narrow = Frame::new(Size::new(900.0, 620.0));
        assert!(narrow.narrow && narrow.short() && !narrow.tall());
        assert!((narrow.list - narrow.sheet()).abs() < f32::EPSILON);
    }

    #[test]
    fn focus_gives_the_inspector_the_larger_part() {
        let frame = Frame::new(Size::new(1296.0, 859.0));
        let focused = frame.focused();
        assert!(focused.inspector > focused.list);
        assert!((focused.sheet() - frame.sheet()).abs() < 0.01);
        let narrow = Frame::new(Size::new(900.0, 620.0));
        assert_eq!(narrow.focused(), narrow);
    }
}
