//! Versions, and the projects Overlan is built on.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length};
use overlan_ui::brand::logo;
use overlan_ui::icon::Icon;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_XM};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::property::{fact, facts};
use overlan_ui::widget::rich::rich_card;
use overlan_ui::widget::say;

use super::parts::{Detail, Line, Page, group};
use super::{APP_VERSION, Item, Msg};
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;

/// The projects inside Overlan: name, what it does here and its license.
fn credits(lang: Lang) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut list = vec![
        ("Overlan Play", lang.t(Key::CreditsPlayLine), "GPL-3.0"),
        ("mGBA", lang.t(Key::CreditsMgba), "MPL-2.0"),
    ];
    list.extend(Console::ALL.map(|console| {
        let core = console.core();
        (core.name, console.name(), core.license)
    }));
    list.extend([
        ("Manrope, Geist Mono", lang.t(Key::CreditsFonts), "OFL-1.1"),
        ("Lucide", lang.t(Key::CreditsIcons), "ISC"),
        ("ArtCNN", lang.t(Key::CreditsArtCnn), "MIT"),
        ("AMD FidelityFX FSR 1.0", lang.t(Key::CreditsFsr), "MIT"),
        ("libretro-thumbnails", lang.t(Key::CreditsCovers), ""),
    ]);
    list
}

pub(super) fn groups<'a>(page: &Page<'a, '_>) -> Vec<Element<'a, Msg>> {
    let (lang, m) = (page.lang(), page.m());
    let service = page.snapshot.service_version.as_str();
    let versions = vec![
        Line::new(Item::App, lang.t(Key::AboutApp))
            .control(say::strong(m, APP_VERSION))
            .slim(),
        Line::new(Item::Service, lang.t(Key::AboutService))
            .note(m, lang.t(Key::AboutServiceHelp))
            .control(say::strong(m, service))
            .keep(),
    ];
    let credits = credits(lang)
        .into_iter()
        .enumerate()
        .map(|(index, (name, what, license))| {
            Line::new(Item::Credit(index), name)
                .note(m, what)
                .control(say::plain(m, license).color(color::MUTED))
                .slim()
        })
        .collect();
    vec![
        group(page, None, None, versions),
        group(page, Some(Key::CreditsTitle), None, credits),
    ]
}

pub(super) fn detail<'a>(page: &Page<'a, '_>, item: Item) -> Detail<'a> {
    let (lang, m) = (page.lang(), page.m());
    match item {
        Item::Service => Detail::new(
            Icon::Server,
            lang.t(Key::AboutService),
            page.snapshot.service_version.as_str(),
            vec![rich_card(m, lang.t(Key::AboutServiceHelp))],
        ),
        Item::Credit(index) => {
            let list = credits(lang);
            let (name, what, license) = list[index.min(list.len() - 1)];
            let license = if license.is_empty() { "\u{2014}" } else { license };
            let list = vec![
                fact(m, lang.t(Key::CreditsTitle), name, ""),
                fact(m, lang.t(Key::CreditLicense), license, ""),
            ];
            Detail::new(
                Icon::File,
                name,
                what,
                vec![card(facts(m, list, 1, SPACE_LG)).into()],
            )
        }
        _ => {
            let texts = column![
                say::lead(m, format!("Overlan {APP_VERSION}")),
                say::small(m, lang.t(Key::UpdatesVersionHelp)),
            ];
            let content = row![logo(56.0), texts]
                .spacing(SPACE_XM)
                .align_y(Alignment::Center);
            Detail::new(
                Icon::Info,
                "Overlan",
                lang.t(Key::AboutText),
                vec![card(container(content).padding(SPACE_LG).width(Length::Fill)).into()],
            )
        }
    }
}

/// Both versions, side by side.
pub(super) fn versions<'a>(page: &Page<'a, '_>) -> Element<'a, Msg> {
    let (lang, m) = (page.lang(), page.m());
    let list = vec![
        fact(
            m,
            lang.t(Key::AboutApp),
            APP_VERSION,
            lang.t(Key::UpdatesVersionHelp),
        ),
        fact(
            m,
            lang.t(Key::AboutService),
            page.snapshot.service_version.as_str(),
            lang.t(Key::AboutServiceHelp),
        ),
    ];
    card(facts(m, list, 2, SPACE_LG)).into()
}
