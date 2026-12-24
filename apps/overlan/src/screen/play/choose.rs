//! The box that asks how to join a friend's game: by watching the host's
//! screen, or with a copy of the game on this PC. Both ways are always
//! shown; the one that cannot be used says why.

use std::path::Path;

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length, Padding};
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{Metrics, SPACE_MD, SPACE_SM};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::cover::{cover, icon_tile};
use overlan_ui::widget::kit::{Tone, chip};
use overlan_ui::widget::modal::boxed;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::say;

use crate::i18n::{Key, Lang};
use crate::play::join::{Choice, CopyKind, Pick, Unavailable};
use crate::play::switch::content::Mismatch;
use crate::screen::shell::wrapped;

/// DLC names a warning lists before it says how many more there are.
const LISTED: usize = 3;

/// Width of the box.
const WIDTH: f32 = 540.0;

/// What the box's buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Msg {
    Pick(Pick),
    /// Add the game to the library (it is missing).
    AddGames,
    Close,
}

/// The box. `art` is the cover of the game, when the library has it.
pub(crate) fn view<'a>(choice: &'a Choice, art: Option<&Path>, lang: Lang) -> Element<'a, Msg> {
    let m = &Metrics::REGULAR;
    let recommended = choice.recommended();
    let head = row![
        cover(art, 52.0, 52.0),
        column![
            wrapped(say::lead(
                m,
                lang.tf(Key::JoinChoiceTitle, &[("game", &choice.title)])
            )),
            wrapped(say::plain(m, lang.t(Key::JoinChoiceText))),
        ],
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let mut content = column![
        head,
        way(
            lang,
            Offer {
                icon: Icon::Monitor,
                title: Key::JoinScreenTitle,
                body: Key::JoinScreenText,
                off: choice.screen.err().map(|why| why_off(lang, why, &choice.title)),
                recommended: recommended == Some(Pick::Screen),
                button: Key::JoinScreenButton,
                pick: Pick::Screen,
                warnings: Vec::new(),
            },
        ),
    ]
    .spacing(SPACE_MD);
    if let Some(copy) = &choice.copy {
        let (title, body) = match copy.kind {
            CopyKind::Emulator => (Key::JoinCopyTitle, Key::JoinCopyText),
            CopyKind::Ryubing => (Key::JoinRyubingTitle, Key::JoinRyubingText),
        };
        content = content.push(way(
            lang,
            Offer {
                icon: Icon::Network,
                title,
                body,
                off: copy
                    .game
                    .as_ref()
                    .err()
                    .map(|why| why_off(lang, *why, &choice.title)),
                recommended: recommended == Some(Pick::Copy),
                button: Key::WaySoloButton,
                pick: Pick::Copy,
                warnings: copy
                    .mismatch
                    .as_ref()
                    .map(|m| warnings(lang, m))
                    .unwrap_or_default(),
            },
        ));
    }
    let no_copy = choice
        .copy
        .as_ref()
        .is_some_and(|copy| copy.game == Err(Unavailable::NoCopy));
    let actions = row![space::horizontal()]
        .push(no_copy.then(|| {
            button(lang.t(Key::FixAddGame))
                .icon(Icon::Folder)
                .on_press(Msg::AddGames)
        }))
        .push(button(lang.t(Key::Cancel)).on_press(Msg::Close))
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    boxed(
        content.push(container(actions).padding(Padding::ZERO.top(SPACE_SM))),
        WIDTH,
    )
}

/// A way to join, as offered in the box.
struct Offer {
    icon: Icon,
    title: Key,
    body: Key,
    /// Why it cannot be used, when it cannot.
    off: Option<String>,
    recommended: bool,
    button: Key,
    pick: Pick,
    warnings: Vec<String>,
}

/// One way to join: icon, name, what it is (or why it is off) and its button.
fn way<'a>(lang: Lang, offer: Offer) -> Element<'a, Msg> {
    let m = &Metrics::REGULAR;
    let on = offer.off.is_none();
    let warn = |line: String| wrapped(say::small(m, line).color(color::WARN));
    let title = row![wrapped(say::strong(m, lang.t(offer.title)).color(if on {
        color::TEXT
    } else {
        color::MUTED
    }))]
    .push(
        offer
            .recommended
            .then(|| chip(m, Tone::Accent, lang.t(Key::Recommended), false)),
    )
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let note = match offer.off {
        None => wrapped(say::small(m, lang.t(offer.body))),
        Some(why) => warn(why),
    };
    let action = button(lang.t(offer.button))
        .variant(if offer.recommended {
            Variant::Primary
        } else {
            Variant::Secondary
        })
        .on_press_maybe(on.then_some(Msg::Pick(offer.pick)));
    let texts = column![title, note]
        .extend(offer.warnings.into_iter().map(warn))
        .push(container(action).padding(Padding::ZERO.top(SPACE_SM)))
        .spacing(2)
        .width(Length::Fill);
    card(
        container(row![icon_tile(offer.icon, 44.0), texts].spacing(14))
            .padding(14)
            .width(Length::Fill),
    )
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
