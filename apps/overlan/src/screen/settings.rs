//! Settings: profile, language, troubleshooting and about.

use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use overlan_ipc::{AdminCommand, RequestKind, Role, Snapshot, UpdateInfo};
use overlan_ui::style::container as shapes;
use overlan_ui::theme::color;
use overlan_ui::theme::metrics::{SPACE_MD, SPACE_SM, SPACE_XS};
use overlan_ui::widget::button::{Variant, button};
use overlan_ui::widget::input::field;
use overlan_ui::widget::section::{key_value, section_header};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::text::{caption, secondary, strong};
use overlan_ui::widget::toggle::toggle;

use std::path::Path;

use overlan_ui::icon::Icon;
use overlan_ui::widget::button::Size;

use super::{Ctx, page, play};
use crate::action::{Action, Dialog, Purpose};
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::screen::play::Request;
use crate::validate;

/// The version of this application.
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The display name and network name being edited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    name: String,
    network: String,
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Name(String),
    SaveName,
    Network(String),
    SaveNetwork,
    Language(Lang),
    Repair,
    Leave,
    CheckUpdates,
    InstallUpdate,
    Advanced(bool),
    CopyReport,
    ChooseFolder,
    Component(Console, bool),
    PickBios(Console),
}

impl State {
    /// Resets the drafts to the current values.
    pub(crate) fn sync(&mut self, snapshot: Option<&Snapshot>) {
        own_name(snapshot).unwrap_or_default().clone_into(&mut self.name);
        network_name(snapshot)
            .unwrap_or_default()
            .clone_into(&mut self.network);
    }

    /// The name to save, when it is valid and different from `current`.
    fn pending_name(&self, current: Option<&str>) -> Option<String> {
        let name = validate::display_name(&self.name).ok()?;
        (Some(name.as_str()) != current).then_some(name)
    }

    /// The network name to save, when it is valid and different.
    fn pending_network(&self, current: Option<&str>) -> Option<String> {
        let name = validate::network_name(&self.network).ok()?;
        (Some(name.as_str()) != current).then_some(name)
    }

    pub(crate) fn update(&mut self, msg: Msg, snapshot: Option<&Snapshot>) -> Option<Action> {
        match msg {
            Msg::Name(name) => {
                self.name = validate::limit(&name, validate::MAX_NAME_CHARS);
                None
            }
            Msg::SaveName => self
                .pending_name(own_name(snapshot))
                .map(|name| Action::Send(RequestKind::SetName { name }, Purpose::SetName)),
            Msg::Network(name) => {
                self.network = name.chars().take(validate::MAX_NETWORK_NAME_BYTES).collect();
                None
            }
            Msg::SaveNetwork => self.pending_network(network_name(snapshot)).map(|name| {
                Action::Send(
                    RequestKind::Admin {
                        request: AdminCommand::RenameNetwork { name },
                    },
                    Purpose::RenameNetwork,
                )
            }),
            Msg::Language(lang) => Some(Action::SetLanguage(lang)),
            Msg::Repair => Some(Action::Send(RequestKind::RepairNetwork, Purpose::Repair)),
            Msg::Leave => Some(Action::Ask(Dialog::LeaveNetwork)),
            Msg::CheckUpdates => Some(Action::Send(RequestKind::CheckForUpdates, Purpose::CheckUpdate)),
            Msg::InstallUpdate => Some(Action::Send(RequestKind::ApplyUpdate, Purpose::ApplyUpdate)),
            Msg::Advanced(on) => Some(Action::SetAdvanced(on)),
            Msg::CopyReport => snapshot.map(|s| Action::Copy(crate::report::build(s, APP_VERSION))),
            Msg::ChooseFolder => Some(Action::Play(vec![Request::PickFolder])),
            Msg::Component(console, true) => Some(Action::Play(vec![Request::Install(console)])),
            Msg::Component(console, false) => Some(Action::Play(vec![Request::Remove(console)])),
            Msg::PickBios(console) => Some(Action::Play(vec![Request::PickBios(console)])),
        }
    }
}

pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    play: &'a play::State,
    folder: Option<&'a Path>,
) -> Element<'a, Msg> {
    page(vec![
        profile_section(state, ctx, snapshot),
        network_section(state, ctx, snapshot),
        general_section(ctx),
        components_section(ctx, play, folder),
        updates_section(ctx, snapshot.update.as_ref()),
        diagnostics_section(ctx),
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

fn network_section<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let owner = snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner);
    let role = snapshot.me.as_ref().map(|me| match me.role {
        Role::Owner => Key::RoleOwner,
        Role::Member => Key::RoleMember,
    });
    let mut section = column![section_header(lang.t(Key::SettingsNetwork), None)].spacing(SPACE_SM);
    if owner {
        let saving = ctx.loading(|p| *p == Purpose::RenameNetwork);
        let can_save = state.pending_network(snapshot.network_name.as_deref()).is_some() && saving.is_none();
        let form = row![
            field(lang.t(Key::SettingsNetworkName), &state.network)
                .on_input(Msg::Network)
                .on_submit_maybe(can_save.then_some(Msg::SaveNetwork)),
            button(lang.t(Key::Save))
                .variant(Variant::Primary)
                .loading_maybe(saving)
                .on_press_maybe(can_save.then_some(Msg::SaveNetwork)),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
        let hint = match validate::network_name(&state.network) {
            Err(key) => caption(lang.t(key)).color(color::DANGER_TEXT),
            Ok(_) => caption(lang.t(Key::SettingsNetworkNameHint)),
        };
        section = section
            .push(caption(lang.t(Key::SettingsNetworkName)))
            .push(form)
            .push(hint);
    } else if let Some(name) = &snapshot.network_name {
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
        row![
            column![
                secondary(lang.t(Key::AdvancedTitle)),
                caption(lang.t(Key::AdvancedText)).width(Length::Fill),
            ]
            .spacing(2)
            .width(Length::Fill),
            toggle(ctx.advanced, Msg::Advanced),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD)
    .into()
}

/// Overlan Play: the games folder and the console emulators.
fn components_section<'a>(ctx: &Ctx<'_>, play: &play::State, folder: Option<&Path>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let folder_text = folder.map_or_else(
        || lang.t(Key::GamesFolderNone).to_owned(),
        |f| path_tail(&f.display().to_string(), 34),
    );
    let mut list = column![
        section_header(lang.t(Key::SettingsComponents), None),
        caption(lang.t(Key::SettingsComponentsText)).width(Length::Fill),
        row![
            column![secondary(lang.t(Key::GamesFolder)), caption(folder_text)]
                .spacing(2)
                .width(Length::Fill),
            button(lang.t(Key::PlayChangeFolder))
                .size(Size::Small)
                .icon(Icon::Folder)
                .on_press(Msg::ChooseFolder),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);
    for console in Console::ALL {
        let core = console.core();
        let mut detail = format!("{} \u{b7} {}", core.name, play::megabytes(core.file().size));
        let installed = play.installed.contains(&console);
        if installed && console.bios_dir().is_some() {
            let bios = match play.bios.get(&console) {
                Some(label) if !label.is_empty() => lang.tf(Key::BiosReady, &[("name", label)]),
                Some(_) => lang.t(Key::BiosReadyPlain).to_owned(),
                None => lang.t(Key::BiosMissing).to_owned(),
            };
            detail = format!("{detail} \u{b7} {bios}");
        }
        let action: Element<'a, Msg> = if installed {
            let remove = button(lang.t(Key::ComponentRemove))
                .size(Size::Small)
                .variant(Variant::Ghost)
                .on_press(Msg::Component(console, false));
            if console.bios_dir().is_some() {
                row![
                    button(lang.t(Key::BiosPickShort))
                        .size(Size::Small)
                        .variant(if play.needs_bios(console) {
                            Variant::Primary
                        } else {
                            Variant::Ghost
                        })
                        .on_press(Msg::PickBios(console)),
                    remove,
                ]
                .spacing(SPACE_XS)
                .into()
            } else {
                remove.into()
            }
        } else {
            let installing = play.installing.contains(&console);
            button(lang.t(Key::ComponentInstall))
                .size(Size::Small)
                .icon(Icon::Download)
                .loading_maybe(installing.then_some(ctx.seconds))
                .on_press_maybe((!installing).then_some(Msg::Component(console, true)))
                .into()
        };
        list = list.push(
            row![
                column![secondary(console.name()), caption(detail)]
                    .spacing(2)
                    .width(Length::Fill),
                action,
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    list.into()
}

/// A long path shortened at the start, where it matters least:
/// `…\Games\SNES`.
fn path_tail(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars {
        return path.to_owned();
    }
    let tail: String = path.chars().skip(count - max_chars.saturating_sub(1)).collect();
    format!("\u{2026}{tail}")
}

fn diagnostics_section<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    column![
        section_header(lang.t(Key::DiagnosticsSection), None),
        caption(lang.t(Key::DiagnosticsText)).width(Length::Fill),
        container(button(lang.t(Key::DiagnosticsCopy)).on_press(Msg::CopyReport)).padding([SPACE_XS, 0.0]),
    ]
    .spacing(SPACE_SM)
    .into()
}

fn updates_section<'a>(ctx: &Ctx<'_>, update: Option<&UpdateInfo>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    // Only the Windows service updates itself (see `overlan-service`).
    if !cfg!(windows) {
        return column![
            section_header(lang.t(Key::UpdatesSection), None),
            key_value(lang.t(Key::UpdatesVersion), APP_VERSION),
            caption(lang.t(Key::UpdatesManual)).width(Length::Fill),
        ]
        .spacing(SPACE_SM)
        .into();
    }
    let checking = ctx.loading(|p| *p == Purpose::CheckUpdate);
    let installing = ctx.loading(|p| *p == Purpose::ApplyUpdate);
    let status = update.map(|update| {
        let key = if update.ready {
            Key::UpdatesReady
        } else {
            Key::UpdatesDownloading
        };
        lang.tf(key, &[("version", &update.version)])
    });

    let mut buttons = row![
        button(lang.t(Key::UpdatesCheck))
            .loading_maybe(checking)
            .on_press_maybe((checking.is_none() && installing.is_none()).then_some(Msg::CheckUpdates)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if update.is_some_and(|update| update.ready) {
        buttons = buttons.push(
            button(lang.t(Key::UpdateNow))
                .variant(Variant::Primary)
                .loading_maybe(installing)
                .on_press_maybe(installing.is_none().then_some(Msg::InstallUpdate)),
        );
    }

    let mut section = column![
        section_header(lang.t(Key::UpdatesSection), None),
        key_value(lang.t(Key::UpdatesVersion), APP_VERSION),
    ]
    .spacing(SPACE_SM);
    if let Some(status) = status {
        section = section.push(strong(status));
    }
    section
        .push(caption(lang.t(Key::UpdatesAutomatic)).width(Length::Fill))
        .push(container(buttons).padding([SPACE_XS, 0.0]))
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
        caption(lang.t(Key::CreditsPlay)).width(Length::Fill),
        credits(),
    ]
    .spacing(SPACE_SM)
    .into()
}

/// The emulators Overlan Play downloads, with their licenses.
fn credits<'a>() -> Element<'a, Msg> {
    let mut list = column![
        key_value("Overlan Play", "GPL-3.0"),
        // Built into Overlan Play: the linked GBAs.
        key_value("mGBA", "MPL-2.0"),
    ]
    .spacing(SPACE_XS);
    for console in Console::ALL {
        let core = console.core();
        list = list.push(key_value(core.name, core.license));
    }
    list.into()
}

fn own_name(snapshot: Option<&Snapshot>) -> Option<&str> {
    snapshot.and_then(|s| s.me.as_ref()).map(|me| me.name.as_str())
}

fn network_name(snapshot: Option<&Snapshot>) -> Option<&str> {
    snapshot.and_then(|s| s.network_name.as_deref())
}

#[cfg(test)]
mod tests {
    use overlan_ipc::{Quality, SelfInfo, Status};

    use super::*;

    fn snapshot(name: &str, network: &str, role: Role) -> Snapshot {
        Snapshot {
            service_version: "0.1.0".into(),
            status: Status::Connected,
            network_name: Some(network.into()),
            me: Some(SelfInfo {
                node_id: 1,
                name: name.into(),
                address: std::net::Ipv4Addr::new(10, 88, 0, 2),
                role,
            }),
            transport: None,
            server_quality: Quality::default(),
            server_address: None,
            public_address: None,
            nat_strict: None,
            members: Vec::new(),
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update: None,
        }
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(path_tail("C:\\Games", 34), "C:\\Games");
        let long = "C:\\Users\\Someone\\AppData\\Local\\Overlan\\Games\\SNES";
        let short = path_tail(long, 20);
        assert_eq!(short.chars().count(), 20);
        assert!(short.starts_with('\u{2026}') && short.ends_with("Games\\SNES"));
    }

    #[test]
    fn renaming_the_network_requires_a_valid_changed_name() {
        let current = snapshot("Ana", "Friday", Role::Owner);
        let mut state = State::default();
        state.sync(Some(&current));
        assert_eq!(state.update(Msg::SaveNetwork, Some(&current)), None);

        state.update(Msg::Network(" Saturday LAN ".into()), Some(&current));
        assert_eq!(
            state.update(Msg::SaveNetwork, Some(&current)),
            Some(Action::Send(
                RequestKind::Admin {
                    request: AdminCommand::RenameNetwork {
                        name: "Saturday LAN".into()
                    }
                },
                Purpose::RenameNetwork
            ))
        );
        state.update(Msg::Network("   ".into()), Some(&current));
        assert_eq!(state.update(Msg::SaveNetwork, Some(&current)), None);
    }

    #[test]
    fn saving_requires_a_valid_changed_name() {
        let current = snapshot("Ana", "Friday", Role::Member);
        let current = Some(&current);
        let mut state = State::default();
        state.sync(current);
        assert_eq!(state.update(Msg::SaveName, current), None);

        state.update(Msg::Name("Ana Maria".into()), current);
        assert_eq!(
            state.update(Msg::SaveName, current),
            Some(Action::Send(
                RequestKind::SetName {
                    name: "Ana Maria".into()
                },
                Purpose::SetName
            ))
        );

        state.update(Msg::Name("   ".into()), current);
        assert_eq!(state.update(Msg::SaveName, current), None);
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
    fn update_buttons_send_their_requests() {
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::CheckUpdates, None),
            Some(Action::Send(RequestKind::CheckForUpdates, Purpose::CheckUpdate))
        );
        assert_eq!(
            state.update(Msg::InstallUpdate, None),
            Some(Action::Send(RequestKind::ApplyUpdate, Purpose::ApplyUpdate))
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
