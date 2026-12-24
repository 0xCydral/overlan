//! How the others see this member.

use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length};
use overlan_ipc::{Role, SelfInfo};
use overlan_ui::icon::Icon;
use overlan_ui::theme::metrics::{SPACE_LG, SPACE_MD, SPACE_SM, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::avatar::{Presence, avatar};
use overlan_ui::widget::button::{Size, Variant, icon_button};
use overlan_ui::widget::field::selectable;
use overlan_ui::widget::input::field_for;
use overlan_ui::widget::kit::{Tone, chip};
use overlan_ui::widget::plane::card;
use overlan_ui::widget::rich::rich_card;
use overlan_ui::widget::say;
use overlan_ui::widget::section::section;
use overlan_ui::widget::tooltip::{Position, tip};
use overlan_ui::widget::truncate::truncate;

use super::parts::{Detail, Line, Page, group, with_button};
use super::{Item, Msg};
use crate::action::Purpose;
use crate::format;
use crate::i18n::Key;
use crate::screen::network;
use crate::validate;

pub(super) fn groups<'a>(page: &Page<'a, '_>) -> Vec<Element<'a, Msg>> {
    let (lang, m, state) = (page.lang(), page.m(), page.state);
    let current = page.snapshot.me.as_ref().map(|me| me.name.as_str());
    let saving = page.ctx.loading(|p| *p == Purpose::SetName);
    let can_save = state.pending_name(current).is_some() && saving.is_none();
    let help = validate::display_name(&state.name)
        .err()
        .unwrap_or(Key::SettingsNameHelp);
    let input = field_for(m, lang.t(Key::OnboardNamePlaceholder), &state.name)
        .on_input(Msg::Name)
        .on_submit_maybe(can_save.then_some(Msg::SaveName));
    let save = page
        .button(Key::Save)
        .variant(primary_when(can_save))
        .loading_maybe(saving)
        .on_press_maybe(can_save.then_some(Msg::SaveName));
    let mut lines = vec![
        Line::new(Item::Name, lang.t(Key::SettingsName))
            .note(m, lang.t(help))
            .control(with_button(page, input, save)),
    ];
    if let Some(me) = &page.snapshot.me {
        let address = me.address.to_string();
        let copy = tip(
            icon_button(Icon::Copy)
                .size(Size::Small)
                .on_press(Msg::Copy(address.clone())),
            lang.t(Key::CopyAddress),
            Position::Top,
        );
        lines.push(
            Line::new(Item::Address, lang.t(Key::PropAddress))
                .note(m, lang.t(Key::PropAddressShort))
                .control(
                    row![
                        selectable(&address, m.body, false, Msg::Noop).font(font::SEMIBOLD),
                        copy
                    ]
                    .spacing(SPACE_SM)
                    .align_y(Alignment::Center),
                ),
        );
        let (role, help) = role_keys(me.role);
        lines.push(
            Line::new(Item::Role, lang.t(Key::SettingsRole))
                .note(m, lang.t(help))
                .control(say::plain(m, lang.t(role))),
        );
    }
    vec![group(page, None, None, lines)]
}

/// The main look for a button that saves something, once there is something
/// to save.
pub(super) const fn primary_when(ready: bool) -> Variant {
    if ready {
        Variant::Primary
    } else {
        Variant::Secondary
    }
}

const fn role_keys(role: Role) -> (Key, Key) {
    match role {
        Role::Owner => (Key::RoleOwner, Key::RoleOwnerHelp),
        Role::Member => (Key::RoleMember, Key::RoleMemberHelp),
    }
}

pub(super) fn detail<'a>(page: &Page<'a, '_>, item: Item) -> Option<Detail<'a>> {
    let lang = page.lang();
    let me = page.snapshot.me.as_ref()?;
    Some(match item {
        Item::Address => Detail::new(
            Icon::Network,
            lang.t(Key::PropAddress),
            me.address.to_string(),
            vec![rich_card(page.m(), lang.t(Key::PropAddressHelp))],
        ),
        Item::Role => Detail::new(
            Icon::Crown,
            lang.t(Key::SettingsRole),
            lang.t(role_keys(me.role).0),
            vec![network::roles(page.ctx)],
        ),
        _ => Detail::new(
            Icon::User,
            lang.t(Key::SettingsName),
            me.name.as_str(),
            seen_by_others(page, me),
        ),
    })
}

/// How the name looks in the chat and in the list of members.
fn seen_by_others<'a>(page: &Page<'a, '_>, me: &'a SelfInfo) -> Vec<Element<'a, Msg>> {
    let (lang, m) = (page.lang(), page.m());
    let mut blocks = Vec::new();
    let last = page.snapshot.chat.iter().rev().find(|c| c.from == me.node_id);
    if let Some(message) = last {
        let when = format::ago(lang, format::unix_now(), message.at / 1000);
        let texts = column![
            row![
                truncate(me.name.as_str()).size(m.body).font(font::SEMIBOLD),
                say::small(m, when).size(TEXT_SMALL).color(color::MUTED),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            say::plain(m, message.text.as_str()).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        ]
        .width(Length::Fill);
        let line = row![avatar(&me.name, 32.0, Presence::Plain), texts].spacing(SPACE_SM);
        blocks.push(section(
            m,
            lang.t(Key::NavChat),
            card(container(line).padding(SPACE_LG).width(Length::Fill)),
        ));
    }
    let line = row![
        avatar(&me.name, 32.0, Presence::Online),
        truncate(me.name.as_str())
            .size(m.body)
            .font(font::SEMIBOLD)
            .width(Length::Fill),
        chip(m, Tone::Neutral, lang.t(role_keys(me.role).0), false),
        say::plain(m, me.address.to_string()),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    blocks.push(section(
        m,
        lang.t(Key::NavMembers),
        card(container(line).padding([SPACE_MD, SPACE_LG]).width(Length::Fill)),
    ));
    blocks
}
