//! Settings: profile, language, troubleshooting and about.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{RequestKind, Role, Snapshot};
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::section::{key_value, section_header};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::text::{caption, secondary, strong};

use super::{Ctx, page};
use crate::action::{Action, Dialog, Purpose};
use crate::i18n::{Key, Lang};
use crate::validate;

/// The version of this application.
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The display name being edited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    name: String,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Name(String),
    SaveName,
    Language(Lang),
    Repair,
    Leave,
}

impl State {
    /// Resets the draft to the current name.
    pub(crate) fn sync(&mut self, current: Option<&str>) {
        current.unwrap_or_default().clone_into(&mut self.name);
    }

    /// The name to save, when it is valid and different from `current`.
    fn pending_name(&self, current: Option<&str>) -> Option<String> {
        let name = validate::display_name(&self.name).ok()?;
        (Some(name.as_str()) != current).then_some(name)
    }

    pub(crate) fn update(&mut self, msg: Msg, current: Option<&str>) -> Option<Action> {
        match msg {
            Msg::Name(name) => {
                self.name = validate::limit(&name, validate::MAX_NAME_CHARS);
                None
            }
            Msg::SaveName => self
                .pending_name(current)
                .map(|name| Action::Send(RequestKind::SetName { name }, Purpose::SetName)),
            Msg::Language(lang) => Some(Action::SetLanguage(lang)),
            Msg::Repair => Some(Action::Send(RequestKind::RepairNetwork, Purpose::Repair)),
            Msg::Leave => Some(Action::Ask(Dialog::LeaveNetwork)),
        }
    }
}

pub(crate) fn view<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    page(vec![
        profile_section(state, ctx, snapshot),
        network_section(ctx, snapshot),
        general_section(ctx),
        troubleshooting_section(ctx),
        about_section(ctx, snapshot),
    ])
}

fn profile_section<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let current = snapshot.me.as_ref().map(|me| me.name.as_str());
    let saving = ctx.loading(|p| *p == Purpose::SetName);
    let can_save = state.pending_name(current).is_some() && saving.is_none();

    let error = validate::display_name(&state.name)
        .err()
        .map(|key| caption(lang.t(key)).color(color::DANGER_TEXT));
    let form = row![
        field(lang.t(Key::OnboardNamePlaceholder), &state.name)
            .on_input(Msg::Name)
            .on_submit_maybe(can_save.then_some(Msg::SaveName)),
        button(lang.t(Key::Save))
            .variant(Variant::Primary)
            .loading_maybe(saving)
            .on_press_maybe(can_save.then_some(Msg::SaveName)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    let mut section = column![
        section_header(lang.t(Key::SettingsProfile), None),
        caption(lang.t(Key::SettingsName)),
        form
    ]
    .spacing(SPACE_SM);
    if let Some(error) = error {
        section = section.push(error);
    }
    section.into()
}

fn network_section<'a>(ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let role = snapshot.me.as_ref().map(|me| match me.role {
        Role::Owner => Key::RoleOwner,
        Role::Member => Key::RoleMember,
    });
    let mut section = column![section_header(lang.t(Key::SettingsNetwork), None)].spacing(SPACE_SM);
    if let Some(name) = &snapshot.network_name {
        section = section.push(key_value(lang.t(Key::SettingsNetwork), name));
    }
    if let Some(role) = role {
        section = section.push(key_value(lang.t(Key::SettingsRole), lang.t(role)));
    }
    section.into()
}

fn general_section<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    column![
        section_header(lang.t(Key::SettingsGeneral), None),
        row![
            secondary(lang.t(Key::LanguageLabel)),
            space::horizontal(),
            segmented(Lang::ALL.map(|l| (l.native_name(), l)), &lang, Msg::Language),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_SM)
    .into()
}

fn troubleshooting_section<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let repairing = ctx.loading(|p| *p == Purpose::Repair);
    let leaving = ctx.loading(|p| *p == Purpose::Leave);

    let action = |title: Key, text: Key, button: Element<'a, Msg>| -> Element<'a, Msg> {
        container(
            column![
                strong(lang.t(title)),
                caption(lang.t(text)).width(Length::Fill),
                container(button).padding([SPACE_XS, 0.0]),
            ]
            .spacing(SPACE_XS),
        )
        .padding(SPACE_MD)
        .width(Length::Fill)
        .style(shapes::panel)
        .into()
    };

    column![
        section_header(lang.t(Key::SettingsTroubleshooting), None),
        action(
            Key::RepairTitle,
            Key::RepairText,
            button(lang.t(Key::RepairButton))
                .loading_maybe(repairing)
                .on_press_maybe(repairing.is_none().then_some(Msg::Repair))
                .into(),
        ),
        action(
            Key::LeaveTitle,
            Key::LeaveText,
            button(lang.t(Key::LeaveButton))
                .variant(Variant::Danger)
                .loading_maybe(leaving)
                .on_press_maybe(leaving.is_none().then_some(Msg::Leave))
                .into(),
        ),
    ]
    .spacing(SPACE_SM)
    .into()
}

fn about_section<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    column![
        section_header(lang.t(Key::AboutSection), None),
        key_value(lang.t(Key::AboutApp), APP_VERSION),
        key_value(lang.t(Key::AboutService), &snapshot.service_version),
    ]
    .spacing(SPACE_SM)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_requires_a_valid_changed_name() {
        let mut state = State::default();
        state.sync(Some("Ana"));
        assert_eq!(state.update(Msg::SaveName, Some("Ana")), None);

        state.update(Msg::Name("Ana Maria".into()), Some("Ana"));
        assert_eq!(
            state.update(Msg::SaveName, Some("Ana")),
            Some(Action::Send(
                RequestKind::SetName {
                    name: "Ana Maria".into()
                },
                Purpose::SetName
            ))
        );

        state.update(Msg::Name("   ".into()), Some("Ana"));
        assert_eq!(state.update(Msg::SaveName, Some("Ana")), None);
    }

    #[test]
    fn leaving_asks_for_confirmation() {
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::Leave, None),
            Some(Action::Ask(Dialog::LeaveNetwork))
        );
    }

    #[test]
    fn language_changes_are_forwarded() {
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::Language(Lang::Es), None),
            Some(Action::SetLanguage(Lang::Es))
        );
    }
}
