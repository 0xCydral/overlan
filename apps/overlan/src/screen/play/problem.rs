//! A problem explained in plain words, with the one button that fixes it.
//!
//! Whatever stops a game (a missing emulator, BIOS or keys, a failed start,
//! a friend's room that refuses) is told as its cause in the user's
//! language, never as the emulator's own text: that text, when there is
//! one, waits behind "Details". The same box sums up what a drop of files
//! came to when something was left out.

use iced::widget::text::Wrapping;
use iced::widget::{button as plain_button, column, container, row, scrollable, space, text};
use iced::{Alignment, Element, Length};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Variant, button};

use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::play::launch::Way;
use crate::play::library::Game;

/// Width of the box.
const WIDTH: f32 = 460.0;
/// Lines listed before "and N more".
const MAX_LINES: usize = 8;

/// What fixes a problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fix {
    /// Download the console's emulator.
    Install(Console),
    /// Ask for the console's BIOS.
    PickBios(Console),
    /// Put the Switch keys and firmware in place.
    SetUpSwitch,
    /// Choose games to add to the library.
    AddGames,
    /// Start the game again, the same way.
    Retry(Box<Game>, Way),
    /// Look for a newer Overlan.
    CheckUpdates,
}

impl Fix {
    /// The button's label.
    pub(crate) const fn label(&self) -> Key {
        match self {
            Self::Install(_) => Key::FixInstall,
            Self::PickBios(_) => Key::FixImportBios,
            Self::SetUpSwitch => Key::SwitchSetUp,
            Self::AddGames => Key::FixAddGame,
            Self::Retry(..) => Key::FixRetry,
            Self::CheckUpdates => Key::FixCheckUpdates,
        }
    }
}

/// How the box looks: a problem, or a summary of work done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Problem,
    Done,
}

/// A problem (or a summary) to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) look: Look,
    pub(crate) title: String,
    pub(crate) body: String,
    /// A heading and a list of items with why (files left out of a drop).
    pub(crate) list: Option<(String, Vec<(String, String)>)>,
    /// The technical text behind the problem.
    pub(crate) details: Option<String>,
    pub(crate) fix: Option<Fix>,
    /// The details are shown.
    pub(crate) open: bool,
}

impl Problem {
    pub(crate) fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            look: Look::Problem,
            title: title.into(),
            body: body.into(),
            list: None,
            details: None,
            fix: None,
            open: false,
        }
    }

    #[must_use]
    pub(crate) fn fix(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }

    #[must_use]
    pub(crate) fn details(mut self, details: impl Into<String>) -> Self {
        let details = details.into();
        self.details = (!details.trim().is_empty()).then_some(details);
        self
    }

    #[must_use]
    pub(crate) const fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    #[must_use]
    pub(crate) fn list(mut self, heading: impl Into<String>, items: Vec<(String, String)>) -> Self {
        self.list = (!items.is_empty()).then(|| (heading.into(), items));
        self
    }
}

/// What the box's buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Msg {
    Close,
    Fix,
    Details,
}

/// The box.
#[allow(clippy::too_many_lines)]
pub(crate) fn view(problem: &Problem, lang: Lang) -> Element<'_, Msg> {
    let (icon, tone) = match problem.look {
        Look::Problem => (Icon::Alert, color::WARN),
        Look::Done => (Icon::CheckCircle, color::SUCCESS),
    };
    let mut content = column![
        row![
            icon.view(18.0, tone),
            text(problem.title.as_str())
                .size(TEXT_BASE + 2.0)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(12);
    if !problem.body.is_empty() {
        content = content.push(
            text(problem.body.as_str())
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .line_height(1.5)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
        );
    }
    if let Some((heading, items)) = &problem.list {
        let mut list = column![
            text(heading.as_str())
                .size(TEXT_SMALL)
                .font(font::SEMIBOLD)
                .color(color::TEXT_2)
        ]
        .spacing(6);
        for (name, why) in items.iter().take(MAX_LINES) {
            list = list.push(
                text(format!("{name} \u{2014} {why}"))
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(Length::Fill),
            );
        }
        if items.len() > MAX_LINES {
            let more = (items.len() - MAX_LINES).to_string();
            list = list.push(
                text(lang.tf(Key::ImportAndMore, &[("games", "\u{2026}"), ("n", &more)]))
                    .size(TEXT_SMALL)
                    .color(color::MUTED),
            );
        }
        content = content.push(
            container(list)
                .padding([10.0, 12.0])
                .width(Length::Fill)
                .style(|_theme| shapes::filled(color::RAISED, 8.0)),
        );
    }
    if let Some(details) = &problem.details {
        let chevron = if problem.open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let toggle = plain_button(
            row![
                chevron.view(13.0, color::TEXT_2),
                text(lang.t(Key::ProblemDetails))
                    .size(TEXT_SMALL)
                    .color(color::TEXT_2)
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .style(|_theme, _status| iced::widget::button::Style::default())
        .on_press(Msg::Details);
        content = content.push(toggle);
        if problem.open {
            content = content.push(
                container(
                    scrollable(
                        text(details.as_str())
                            .size(TEXT_SMALL - 1.0)
                            .font(font::MONO)
                            .color(color::TEXT_2)
                            .wrapping(Wrapping::WordOrGlyph)
                            .width(Length::Fill),
                    )
                    .height(Length::Shrink),
                )
                .max_height(160)
                .padding([8.0, 10.0])
                .width(Length::Fill)
                .style(|_theme| shapes::filled(color::RAISED, 8.0)),
            );
        }
    }
    let mut actions = row![space::horizontal()].spacing(8).align_y(Alignment::Center);
    match &problem.fix {
        Some(fix) => {
            actions = actions.push(button(lang.t(Key::ProblemOk)).on_press(Msg::Close));
            actions = actions.push(
                button(lang.t(fix.label()))
                    .variant(Variant::Primary)
                    .on_press(Msg::Fix),
            );
        }
        None => {
            actions = actions.push(
                button(lang.t(Key::ProblemOk))
                    .variant(Variant::Primary)
                    .on_press(Msg::Close),
            );
        }
    }
    content = content.push(actions);
    container(content)
        .padding(20)
        .width(WIDTH)
        .style(shapes::dialog)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_details_and_lists_are_left_out() {
        let problem = Problem::new("t", "b").details("  \n").list("h", Vec::new());
        assert_eq!(problem.details, None);
        assert_eq!(problem.list, None);
        let problem = Problem::new("t", "b").details("boom").fix(Fix::SetUpSwitch);
        assert_eq!(problem.details.as_deref(), Some("boom"));
        assert_eq!(problem.fix.as_ref().map(Fix::label), Some(Key::SwitchSetUp));
    }
}
