//! The box that asks how to join a friend's game: by watching the host's
//! screen, or with a copy of the game on this PC. Both ways are always
//! shown; the one that cannot be used says why.

use iced::widget::text::Wrapping;
use iced::widget::{column, container, row, space, text};
use iced::{Alignment, Element, Length};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::metrics::{TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::kit::{Tone, icon_box, pill};

use crate::i18n::{Key, Lang};
use crate::play::join::{Choice, CopyKind, Pick, Unavailable};
use crate::play::switch::content::Mismatch;

/// DLC names a warning lists before it says how many more there are.
const LISTED: usize = 3;

/// Width of the box.
const WIDTH: f32 = 480.0;

/// What the box's buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Msg {
    Pick(Pick),
    /// Add the game to the library (it is missing).
    AddGames,
    Close,
}

/// The box.
pub(crate) fn view(choice: &Choice, lang: Lang) -> Element<'_, Msg> {
    let recommended = choice.recommended();
    let screen = card(
        lang,
        Icon::Monitor,
        Key::JoinScreenTitle,
        Key::JoinScreenText,
        choice.screen,
        &choice.title,
        recommended == Some(Pick::Screen),
        Key::JoinScreenButton,
        Msg::Pick(Pick::Screen),
        Vec::new(),
    );
    let mut ways = column![screen].spacing(10);
    if let Some(copy) = &choice.copy {
        let (icon, title, text) = match copy.kind {
            CopyKind::Emulator => (Icon::Network, Key::JoinCopyTitle, Key::JoinCopyText),
            CopyKind::Ryubing => (Icon::Network, Key::JoinRyubingTitle, Key::JoinRyubingText),
        };
        ways = ways.push(card(
            lang,
            icon,
            title,
            text,
            copy.game.as_ref().map(|_| ()).map_err(|why| *why),
            &choice.title,
            recommended == Some(Pick::Copy),
            Key::WaySoloButton,
            Msg::Pick(Pick::Copy),
            copy.mismatch
                .as_ref()
                .map(|m| warnings(lang, m))
                .unwrap_or_default(),
        ));
    }
    let mut actions = row![space::horizontal()].spacing(8).align_y(Alignment::Center);
    if choice
        .copy
        .as_ref()
        .is_some_and(|copy| copy.game == Err(Unavailable::NoCopy))
    {
        actions = actions.push(
            button(lang.t(Key::FixAddGame))
                .icon(Icon::Folder)
                .on_press(Msg::AddGames),
        );
    }
    actions = actions.push(button(lang.t(Key::Cancel)).on_press(Msg::Close));
    container(
        column![
            text(lang.tf(Key::JoinChoiceTitle, &[("game", &choice.title)]))
                .size(TEXT_BASE + 2.0)
                .font(font::SEMIBOLD)
                .color(color::TEXT)
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
            text(lang.t(Key::JoinChoiceText))
                .size(TEXT_BASE)
                .color(color::TEXT_2)
                .wrapping(Wrapping::WordOrGlyph),
            ways,
            actions,
        ]
        .spacing(14),
    )
    .padding(20)
    .width(WIDTH)
    .style(shapes::dialog)
    .into()
}

/// One way to join: icon, name, what it is (or why it is off) and its button.
#[allow(clippy::too_many_arguments)]
fn card<'a>(
    lang: Lang,
    icon: Icon,
    title: Key,
    body: Key,
    available: Result<(), Unavailable>,
    game: &str,
    recommended: bool,
    button_label: Key,
    pressed: Msg,
    warnings: Vec<String>,
) -> Element<'a, Msg> {
    let enabled = available.is_ok();
    let ink = if enabled { color::TEXT } else { color::MUTED };
    let mut name = row![
        text(lang.t(title))
            .size(TEXT_BASE)
            .font(font::SEMIBOLD)
            .color(ink)
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if recommended {
        name = name.push(pill(Tone::Accent, lang.t(Key::Recommended), false));
    }
    let note: Element<'a, Msg> = match available {
        Ok(()) => text(lang.t(body))
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
            .line_height(1.5)
            .wrapping(Wrapping::WordOrGlyph)
            .into(),
        Err(why) => text(why_off(lang, why, game))
            .size(TEXT_SMALL)
            .color(color::WARN)
            .line_height(1.5)
            .wrapping(Wrapping::WordOrGlyph)
            .into(),
    };
    let action = button(lang.t(button_label))
        .variant(if recommended {
            Variant::Primary
        } else {
            Variant::Secondary
        })
        .on_press_maybe(enabled.then_some(pressed));
    container(
        row![
            icon_box(icon, 40.0),
            column![name, note]
                .extend(warnings.into_iter().map(|line| {
                    text(line)
                        .size(TEXT_SMALL)
                        .color(color::WARN)
                        .line_height(1.5)
                        .wrapping(Wrapping::WordOrGlyph)
                        .into()
                }))
                .push(container(action).padding([6.0, 0.0]))
                .spacing(4)
                .width(Length::Fill),
        ]
        .spacing(14)
        .align_y(Alignment::Start),
    )
    .padding([14.0, 16.0])
    .width(Length::Fill)
    .style(|_theme| iced::widget::container::Style {
        background: Some(color::SURFACE.into()),
        border: iced::Border {
            color: color::BORDER,
            width: 1.0,
            radius: 12.0.into(),
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// Why a way is off, in a few words.
fn why_off(lang: Lang, why: Unavailable, game: &str) -> String {
    match why {
        Unavailable::NoCopy => lang.tf(Key::JoinNoCopy, &[("game", game)]),
        Unavailable::FriendOld => lang.t(Key::JoinFriendOld).to_owned(),
        Unavailable::EachPc => lang.t(Key::JoinEachPc).to_owned(),
        Unavailable::Unpack => lang.tf(Key::ProblemUnpackTitle, &[("game", game)]),
    }
}

/// What to tell about a copy that differs from the host's.
fn warnings(lang: Lang, mismatch: &Mismatch) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some((theirs, mine)) = &mismatch.versions {
        lines.push(lang.tf(Key::JoinVersionDiffers, &[("theirs", theirs), ("mine", mine)]));
    }
    if !mismatch.missing.is_empty() {
        lines.push(lang.tf(Key::JoinDlcMissing, &[("list", &listed(lang, &mismatch.missing))]));
    }
    if !mismatch.extra.is_empty() {
        lines.push(lang.tf(Key::JoinDlcExtra, &[("list", &listed(lang, &mismatch.extra))]));
    }
    lines
}

/// The first few names, and how many more there are.
fn listed(lang: Lang, names: &[String]) -> String {
    let shown = names[..names.len().min(LISTED)].join(", ");
    match names.len().checked_sub(LISTED) {
        Some(more) if more > 0 => lang.tf(Key::ListAndMore, &[("list", &shown), ("n", &more.to_string())]),
        _ => shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_dlc_lists_say_how_many_more() {
        let names: Vec<String> = ["A", "B", "C", "D", "E"].map(String::from).to_vec();
        assert_eq!(listed(Lang::En, &names[..2]), "A, B");
        assert_eq!(listed(Lang::En, &names[..3]), "A, B, C");
        assert_eq!(listed(Lang::Es, &names), "A, B, C y 2 m\u{e1}s");
        let mismatch = Mismatch {
            versions: Some(("3.0.3".into(), "2.4.0".into())),
            missing: names[..1].to_vec(),
            extra: Vec::new(),
        };
        let lines = warnings(Lang::Es, &mismatch);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains("(2.4.0)") && lines[0].contains("(3.0.3)"),
            "{lines:?}"
        );
    }
}
