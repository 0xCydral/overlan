//! The version of Overlan and the next one.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{UpdateChannel, UpdateInfo};
use overlan_ui::icon::Icon;
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XM};
use overlan_ui::widget::button::Variant;
use overlan_ui::widget::plane::card;
use overlan_ui::widget::property::{fact, facts};
use overlan_ui::widget::radio::{Choice, radios};
use overlan_ui::widget::rich::rich_card;
use overlan_ui::widget::say;
use overlan_ui::widget::spinner::spinner;

use super::parts::{Detail, Line, Page, group, segments};
use super::{APP_VERSION, Item, Msg};
use crate::action::Purpose;
use crate::i18n::{Key, Lang};

/// Only the Windows service updates itself (see `overlan-service`).
fn updates_itself(page: &Page<'_, '_>) -> bool {
    cfg!(windows) || (cfg!(test) && page.snapshot.update_channel.is_some())
}

/// What the app is doing about a newer version.
fn state_text(page: &Page<'_, '_>) -> String {
    let lang = page.lang();
    if !updates_itself(page) {
        return lang.t(Key::UpdatesManual).to_owned();
    }
    match &page.snapshot.update {
        Some(update) if update.ready => lang.tf(Key::UpdatesReady, &[("version", &update.version)]),
        Some(update) => lang.tf(Key::UpdatesDownloading, &[("version", &update.version)]),
        None => lang.t(Key::UpdatesAutomatic).to_owned(),
    }
}

/// What the newer version brings, when it says so.
fn news(update: Option<&UpdateInfo>) -> Option<(&str, &str)> {
    update
        .map(|update| (update.version.as_str(), update.notes.trim()))
        .filter(|(_, notes)| !notes.is_empty())
}

fn channel_name(lang: Lang, channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => lang.t(Key::ChannelStable),
        UpdateChannel::Nightly => "Nightly",
    }
}

const CHANNELS: [UpdateChannel; 2] = [UpdateChannel::Stable, UpdateChannel::Nightly];

/// Something about the updates is under way.
fn busy(page: &Page<'_, '_>) -> bool {
    page.ctx.loading(Purpose::is_update).is_some()
}

pub(super) fn groups<'a>(page: &Page<'a, '_>) -> Vec<Element<'a, Msg>> {
    let (lang, m) = (page.lang(), page.m());
    let mut lines = vec![
        Line::new(Item::Version, lang.t(Key::UpdatesVersion))
            .note(m, lang.t(Key::UpdatesVersionHelp))
            .control(say::strong(m, APP_VERSION)),
    ];
    let status = Line::new(Item::Status, lang.t(Key::UpdatesStatus)).note(m, state_text(page));
    if updates_itself(page) {
        lines.extend(page.snapshot.update_channel.map(|channel| {
            Line::new(Item::Channel, lang.t(Key::UpdatesChannel))
                .note(m, lang.t(Key::ChannelHelp))
                .control(channel_control(page, channel))
        }));
        lines.push(match buttons(page) {
            Some(buttons) => status.control(buttons),
            None => status,
        });
    } else {
        lines.push(status);
    }
    lines.extend(news(page.snapshot.update.as_ref()).map(|(version, notes)| {
        Line::new(Item::Notes, lang.tf(Key::UpdatesNotes, &[("version", version)])).note(m, notes)
    }));
    vec![group(page, None, None, lines)]
}

fn channel_control<'a>(page: &Page<'a, '_>, channel: UpdateChannel) -> Element<'a, Msg> {
    let (lang, m) = (page.lang(), page.m());
    let switching = page.ctx.loading(|p| *p == Purpose::SetUpdateChannel);
    if let Some(seconds) = switching {
        return row![
            spinner(14.0, color::TEXT_SOFT, seconds),
            say::plain(m, lang.t(Key::ChannelPending)),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
        .into();
    }
    if busy(page) {
        return say::plain(m, channel_name(lang, channel)).into();
    }
    let options = CHANNELS.map(|value| (channel_name(lang, value).to_owned(), value));
    segments(page, options, &channel, Msg::Channel)
}

/// What can be done about the updates now, if anything.
fn buttons<'a>(page: &Page<'a, '_>) -> Option<Element<'a, Msg>> {
    let checking = page.ctx.loading(|p| *p == Purpose::CheckUpdate);
    let installing = page.ctx.loading(|p| *p == Purpose::ApplyUpdate);
    let idle = !busy(page);
    let mut buttons: Vec<Element<'a, Msg>> = Vec::new();
    // While a newer version downloads, looking for one makes no sense.
    if page.snapshot.update.as_ref().is_none_or(|update| update.ready) {
        buttons.push(
            page.button(Key::UpdatesCheck)
                .icon(Icon::Refresh)
                .loading_maybe(checking)
                .on_press_maybe(idle.then_some(Msg::CheckUpdates))
                .view(),
        );
    }
    if let Some(request) = page.snapshot.install_request() {
        buttons.push(
            page.button(Key::UpdateNow)
                .variant(Variant::Primary)
                .loading_maybe(installing)
                .on_press_maybe(idle.then_some(Msg::InstallUpdate(request)))
                .view(),
        );
    }
    (!buttons.is_empty()).then(|| row(buttons).spacing(SPACE_SM).into())
}

pub(super) fn detail<'a>(page: &Page<'a, '_>, item: Item) -> Detail<'a> {
    let (lang, m) = (page.lang(), page.m());
    match (item, page.snapshot.update_channel) {
        (Item::Version, _) => {
            let service = page.snapshot.service_version.as_str();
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
                    service,
                    lang.t(Key::AboutServiceHelp),
                ),
            ];
            Detail::new(
                Icon::Info,
                lang.t(Key::UpdatesVersion),
                APP_VERSION,
                vec![card(facts(m, list, 2, SPACE_LG)).into()],
            )
        }
        (Item::Channel, Some(channel)) => {
            let help = rich_card(m, lang.t(Key::ChannelHelp));
            // The choice waits while something is under way, as in the list.
            let body = if busy(page) {
                vec![help]
            } else {
                let choices = CHANNELS.map(|value| Choice {
                    label: channel_name(lang, value).to_owned(),
                    note: String::new(),
                    value,
                });
                vec![radios(m, choices, &channel, Msg::Channel), help]
            };
            Detail::new(
                Icon::Shield,
                lang.t(Key::UpdatesChannel),
                channel_name(lang, channel),
                body,
            )
        }
        _ => status_detail(page),
    }
}

fn status_detail<'a>(page: &Page<'a, '_>) -> Detail<'a> {
    let (lang, m) = (page.lang(), page.m());
    let update = page.snapshot.update.as_ref();
    let version = |label: Key, version: &'a str, tone| {
        column![
            say::small(m, lang.t(label)),
            say::lead(m, version)
                .color(tone)
                .wrapping(iced::widget::text::Wrapping::None),
        ]
    };
    let mut versions = row![version(Key::UpdatesVersion, APP_VERSION, color::TEXT)]
        .spacing(SPACE_XM)
        .align_y(Alignment::Center);
    if let Some(update) = update {
        versions = versions
            .push(Icon::ChevronRight.glyph(16.0, color::TEXT_SOFT))
            .push(version(Key::UpdatesSection, &update.version, color::ACCENT_TEXT));
    }
    let downloading = update.is_some_and(|update| !update.ready);
    let content = column![versions]
        .push(downloading.then(|| waiting(page.ctx.seconds)))
        .spacing(SPACE_MD);
    let mut body = vec![card(container(content).padding(SPACE_LG).width(Length::Fill)).into()];
    if let Some((version, notes)) = news(update) {
        let title = lang.tf(Key::UpdatesNotes, &[("version", version)]);
        let news = column![
            say::strong(m, title),
            say::plain(m, notes).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .spacing(4);
        body.push(card(container(news).padding(SPACE_LG).width(Length::Fill)).into());
    }
    let next = if update.is_some() {
        lang.t(Key::UpdateReadyText)
    } else if updates_itself(page) {
        lang.t(Key::UpdatesAutomatic)
    } else {
        lang.t(Key::UpdatesManual)
    };
    body.push(rich_card(m, next));
    let line = if page.ctx.loading(|p| *p == Purpose::CheckUpdate).is_some() {
        format!("{}\u{2026}", lang.t(Key::UpdatesCheck))
    } else {
        state_text(page)
    };
    Detail::new(Icon::Download, lang.t(Key::UpdatesStatus), line, body)
}

/// A bar for work whose end is not known: a light that runs along it.
fn waiting<'a>(seconds: f32) -> Element<'a, Msg> {
    /// Seconds from one end to the other.
    const PERIOD: f32 = 1.5;
    /// Parts of the bar: the light takes 30 of 100.
    const LIGHT: u16 = 30;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let before = ((seconds / PERIOD).fract() * f32::from(100 - LIGHT)) as u16;
    let light = container(space())
        .width(Length::FillPortion(LIGHT))
        .height(5)
        .style(|_theme| shapes::filled(color::TEXT_SOFT, 2.5));
    container(row![
        space().width(Length::FillPortion(before + 1)),
        light,
        space().width(Length::FillPortion(100 - LIGHT - before + 1)),
    ])
    .width(Length::Fill)
    .height(5)
    .style(|_theme| shapes::filled(color::white(0.07), 2.5))
    .into()
}
