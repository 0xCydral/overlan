//! Settings, one page per subject, listed at the left of the panel.
//!
//! Every option says in one line what it does; options that are only
//! about diagnosing problems live under "Help and diagnostics".

use std::path::Path;

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Length};
use overlan_ipc::{
    AdminCommand, ConnectionPrefs, PathChoice, RequestKind, Role, Snapshot, Status, Transport,
    TransportChoice, UpdateChannel,
};
use overlan_ui::icon::Icon;
use overlan_ui::style::button as button_style;
use overlan_ui::theme::metrics::{ITEM_HEIGHT, RADIUS, SPACE_MD, SPACE_SM, TEXT_BASE, TEXT_SMALL};
use overlan_ui::theme::{color, font};
use overlan_ui::widget::button::{Size, Variant, button as ui_button};
use overlan_ui::widget::field::{select, selectable, slider};
use overlan_ui::widget::input::field;
use overlan_ui::widget::kit::page_header;
use overlan_ui::widget::property::{setting, setting_with, settings_section, status};
use overlan_ui::widget::segmented::segmented;
use overlan_ui::widget::toggle::toggle;

use super::shell::centered_page;
use super::{Ctx, play};
use crate::action::{Action, Dialog, Purpose, Tab};
use crate::app::MAX_PROBLEM_CHARS;
use crate::i18n::{Key, Lang};
use crate::play::catalog::Console;
use crate::play::settings::{Filter, PlaySettings, Quality};
use crate::prefs::Prefs;
use crate::screen::play::Request;
use crate::validate;

/// The version of this application.
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Width of the list of pages.
const NAV_WIDTH: f32 = 220.0;

/// A page of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Page {
    #[default]
    Profile,
    Network,
    General,
    Games,
    Consoles,
    Updates,
    Diagnostics,
    About,
}

impl Page {
    const fn icon(self) -> Icon {
        match self {
            Self::Profile => Icon::User,
            Self::Network => Icon::Globe,
            Self::General => Icon::Sliders,
            Self::Games => Icon::Gamepad,
            Self::Consoles => Icon::Cpu,
            Self::Updates => Icon::Download,
            Self::Diagnostics => Icon::Stethoscope,
            Self::About => Icon::Info,
        }
    }

    const fn key(self) -> Key {
        match self {
            Self::Profile => Key::SettingsProfile,
            Self::Network => Key::SettingsNetwork,
            Self::General => Key::SettingsGeneral,
            Self::Games => Key::SettingsGames,
            Self::Consoles => Key::SettingsComponents,
            Self::Updates => Key::UpdatesSection,
            Self::Diagnostics => Key::SettingsTroubleshooting,
            Self::About => Key::AboutSection,
        }
    }
}

/// The open page, and the display and network names being edited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct State {
    page: Page,
    name: String,
    network: String,
    /// The game settings changed and must be saved.
    play_changed: bool,
    /// The connection choices just asked for, shown at once while the
    /// service applies them (the service's answer wins afterwards).
    asked: Option<ConnectionPrefs>,
    /// What the member wrote about a problem, not yet sent.
    problem: String,
}

/// A labelled quality, for the drop-down.
#[derive(Debug, Clone, PartialEq)]
struct QualityChoice {
    value: Quality,
    label: String,
}

impl std::fmt::Display for QualityChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// A labelled filter, for the drop-down.
#[derive(Debug, Clone, PartialEq)]
struct FilterChoice {
    value: Filter,
    label: String,
}

impl std::fmt::Display for FilterChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// A labelled language, for the drop-down.
#[derive(Debug, Clone, PartialEq)]
struct LangChoice(Lang);

impl std::fmt::Display for LangChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.native_name())
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Msg {
    Open(Page),
    Name(String),
    SaveName,
    Network(String),
    SaveNetwork,
    Language(Lang),
    Repair,
    Leave,
    CheckUpdates,
    Channel(UpdateChannel),
    InstallUpdate(RequestKind),
    CopyReport,
    ChooseFolder,
    Component(Console, bool),
    PickBios(Console),
    SetUpSwitch,
    Covers(bool),
    Diagnostics(bool),
    ProblemText(String),
    SendProblem,
    Volume(f32),
    Muted(bool),
    Quality(Quality),
    Filter(Option<Console>, Filter),
    ShowPlayers(bool),
    Transport(TransportChoice),
    Path(PathChoice),
    Noop,
}

impl State {
    /// Resets the drafts to the current values.
    pub(crate) fn sync(&mut self, snapshot: Option<&Snapshot>) {
        own_name(snapshot).unwrap_or_default().clone_into(&mut self.name);
        network_name(snapshot)
            .unwrap_or_default()
            .clone_into(&mut self.network);
    }

    /// Opens `page` the next time the settings are shown.
    pub(crate) fn open(&mut self, page: Page) {
        self.page = page;
    }

    /// Whether the game settings changed since the last call.
    pub(crate) fn take_play_changed(&mut self) -> bool {
        std::mem::take(&mut self.play_changed)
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

    pub(crate) fn update(
        &mut self,
        msg: Msg,
        snapshot: Option<&Snapshot>,
        game: &mut PlaySettings,
    ) -> Option<Action> {
        match msg {
            Msg::Open(page) => {
                self.page = page;
                Some(Action::Navigate(Tab::Settings))
            }
            Msg::Name(name) => {
                self.name = validate::limit(&name, validate::MAX_NAME_CHARS);
                None
            }
            Msg::SaveName => self
                .pending_name(own_name(snapshot))
                .map(|name| Action::Send(RequestKind::SetName { name }, Purpose::SetName)),
            Msg::Network(name) => {
                self.network = validate::limit_network_name(&name);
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
            Msg::Channel(channel) => snapshot
                .and_then(|s| s.update_channel)
                .filter(|current| *current != channel)
                .map(|_| {
                    Action::Send(
                        RequestKind::SetUpdateChannel { channel },
                        Purpose::SetUpdateChannel,
                    )
                }),
            Msg::InstallUpdate(request) => snapshot
                .and_then(Snapshot::install_request)
                .filter(|current| *current == request)
                .map(|current| Action::Send(current, Purpose::ApplyUpdate)),
            Msg::CopyReport => snapshot.map(|s| Action::Copy(crate::report::build(s, APP_VERSION))),
            Msg::ChooseFolder => Some(Action::Play(vec![Request::PickFolder])),
            Msg::Component(console, true) => Some(Action::Play(vec![Request::Install(console)])),
            Msg::Component(console, false) => Some(Action::Play(vec![Request::Remove(console)])),
            Msg::PickBios(console) => Some(Action::Play(vec![Request::PickBios(console)])),
            Msg::SetUpSwitch => Some(Action::Play(vec![Request::SetUpSwitch])),
            Msg::Covers(on) => Some(Action::SetCovers(on)),
            Msg::Diagnostics(on) => Some(Action::SetDiagnostics(on)),
            Msg::ProblemText(text) => {
                self.problem = text.chars().take(MAX_PROBLEM_CHARS).collect();
                None
            }
            Msg::SendProblem => {
                let description = std::mem::take(&mut self.problem);
                (!description.trim().is_empty()).then_some(Action::ReportProblem(description))
            }
            Msg::Volume(volume) => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let volume = (volume.clamp(0.0, 1.0) * 100.0).round() as u8;
                if game.volume != volume {
                    game.volume = volume;
                    self.play_changed = true;
                }
                None
            }
            Msg::Muted(on) => {
                game.muted = on;
                self.play_changed = true;
                None
            }
            Msg::Quality(quality) => {
                game.quality = quality;
                self.play_changed = true;
                None
            }
            Msg::Filter(console, filter) => {
                game.set_filter(console, filter);
                self.play_changed = true;
                None
            }
            Msg::ShowPlayers(on) => {
                game.show_players = on;
                self.play_changed = true;
                None
            }
            Msg::Transport(transport) => self.change_connection(snapshot, |c| c.transport = transport),
            Msg::Path(path) => self.change_connection(snapshot, |c| c.path = path),
            Msg::Noop => None,
        }
    }
}

impl State {
    /// Sends the connection choices with `change` applied, when it changes
    /// anything.
    fn change_connection(
        &mut self,
        snapshot: Option<&Snapshot>,
        change: impl FnOnce(&mut ConnectionPrefs),
    ) -> Option<Action> {
        let current = snapshot?.connection?;
        let mut connection = current;
        change(&mut connection);
        if connection == current {
            return None;
        }
        self.asked = Some(connection);
        Some(Action::Send(
            RequestKind::SetConnection { connection },
            Purpose::SetConnection,
        ))
    }
}

/// The page.
pub(crate) fn view<'a>(
    state: &'a State,
    ctx: &Ctx<'_>,
    snapshot: &'a Snapshot,
    play: &'a play::State,
    game: &'a PlaySettings,
    prefs: &'a Prefs,
) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let content = match state.page {
        Page::Profile => profile_page(state, ctx, snapshot),
        Page::Network => network_page(state, ctx, snapshot),
        Page::General => general_page(ctx),
        Page::Games => games_page(lang, game, prefs.games_dir.as_deref(), prefs.covers),
        Page::Consoles => consoles_page(ctx, play),
        Page::Updates => updates_page(ctx, snapshot),
        Page::Diagnostics => diagnostics_page(state, ctx, prefs.diagnostics),
        Page::About => about_page(lang, snapshot),
    };
    let nav = nav(state.page, lang);
    let layout: Element<'a, Msg> = if ctx.window.width >= 640.0 {
        row![nav, container(content).width(Length::Fill)]
            .spacing(40)
            .align_y(Alignment::Start)
            .into()
    } else {
        column![nav, content].spacing(24).into()
    };
    centered_page(vec![
        page_header(lang.t(Key::NavSettings), lang.t(Key::SettingsLead), Vec::new()),
        layout,
    ])
}

/// The blocks of a settings page, stacked.
fn page_blocks(blocks: Vec<Element<'_, Msg>>) -> Element<'_, Msg> {
    column(blocks).spacing(22).width(Length::Fill).into()
}

/// The title and description of a settings page.
fn section_head<'a>(title: &str, description: &str) -> Element<'a, Msg> {
    column![
        text(title.to_owned())
            .size(20)
            .font(font::BOLD)
            .color(color::TEXT),
        text(description.to_owned())
            .size(TEXT_BASE)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(6)
    .into()
}

/// The list of pages, in groups.
fn nav<'a>(current: Page, lang: Lang) -> Element<'a, Msg> {
    let group = |key: Key| {
        container(
            text(lang.t(key))
                .size(TEXT_SMALL)
                .font(font::MEDIUM)
                .color(color::MUTED),
        )
        .padding(iced::Padding::from([0.0, 8.0]).top(14.0).bottom(4.0))
    };
    let item = |page: Page| {
        let selected = current == page;
        button(
            row![
                page.icon()
                    .view(14.0, if selected { color::TEXT } else { color::MUTED }),
                text(lang.t(page.key()))
                    .size(TEXT_BASE)
                    .font(font::MEDIUM)
                    .color(if selected { color::TEXT } else { color::TEXT_2 }),
            ]
            .spacing(9)
            .align_y(Alignment::Center)
            .height(Length::Fill),
        )
        .height(ITEM_HEIGHT)
        .width(Length::Fill)
        .padding([0.0, SPACE_SM])
        .on_press(Msg::Open(page))
        .style(move |_theme, status| button_style::row(selected, RADIUS, status))
    };
    column![
        group(Key::SettingsGroupAccount),
        item(Page::Profile),
        item(Page::Network),
        group(Key::SettingsGroupApp),
        item(Page::General),
        item(Page::Games),
        item(Page::Consoles),
        item(Page::Updates),
        group(Key::SettingsGroupSupport),
        item(Page::Diagnostics),
        item(Page::About),
    ]
    .spacing(1)
    .padding([4.0, SPACE_SM])
    .width(NAV_WIDTH)
    .into()
}

fn profile_page<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let current = snapshot.me.as_ref().map(|me| me.name.as_str());
    let saving = ctx.loading(|p| *p == Purpose::SetName);
    let can_save = state.pending_name(current).is_some() && saving.is_none();
    let error = validate::display_name(&state.name).err();
    let name_control = row![
        field(lang.t(Key::OnboardNamePlaceholder), &state.name)
            .on_input(Msg::Name)
            .on_submit_maybe(can_save.then_some(Msg::SaveName))
            .width(Length::Fixed(200.0)),
        ui_button(lang.t(Key::Save))
            .variant(Variant::Primary)
            .loading_maybe(saving)
            .on_press_maybe(can_save.then_some(Msg::SaveName)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    let name_help = match error {
        Some(key) => lang.t(key),
        None => lang.t(Key::SettingsNameHelp),
    };
    let mut rows = vec![setting(lang.t(Key::SettingsName), name_help, name_control)];
    if let Some(me) = &snapshot.me {
        rows.push(setting(
            lang.t(Key::PropAddress),
            lang.t(Key::PropAddressShort),
            selectable(&me.address.to_string(), TEXT_BASE, true, Msg::Noop),
        ));
        let role = match me.role {
            Role::Owner => (Key::RoleOwner, Key::RoleOwnerHelp),
            Role::Member => (Key::RoleMember, Key::RoleMemberHelp),
        };
        rows.push(setting(
            lang.t(Key::SettingsRole),
            lang.t(role.1),
            text(lang.t(role.0)).size(TEXT_BASE).color(color::TEXT_2),
        ));
    }
    page_blocks(vec![
        section_head(lang.t(Key::SettingsProfile), lang.t(Key::SettingsProfileText)),
        overlan_ui::widget::property::settings_group(rows),
    ])
}

fn network_page<'a>(state: &'a State, ctx: &Ctx<'_>, snapshot: &'a Snapshot) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let owner = snapshot.me.as_ref().is_some_and(|me| me.role == Role::Owner);
    let mut rows = Vec::new();
    if owner {
        let saving = ctx.loading(|p| *p == Purpose::RenameNetwork);
        let can_save = state.pending_network(snapshot.network_name.as_deref()).is_some() && saving.is_none();
        let help = match validate::network_name(&state.network) {
            Err(key) => lang.t(key),
            Ok(_) => lang.t(Key::SettingsNetworkNameHint),
        };
        rows.push(setting(
            lang.t(Key::SettingsNetworkName),
            help,
            row![
                field(lang.t(Key::SettingsNetworkName), &state.network)
                    .on_input(Msg::Network)
                    .on_submit_maybe(can_save.then_some(Msg::SaveNetwork))
                    .width(Length::Fixed(200.0)),
                ui_button(lang.t(Key::Save))
                    .variant(Variant::Primary)
                    .loading_maybe(saving)
                    .on_press_maybe(can_save.then_some(Msg::SaveNetwork)),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        ));
    } else if let Some(name) = &snapshot.network_name {
        rows.push(setting(
            lang.t(Key::SettingsNetworkName),
            lang.t(Key::SettingsNetworkNameOwnerOnly),
            text(name.as_str()).size(TEXT_BASE).color(color::TEXT_2),
        ));
    }
    let repairing = ctx.loading(|p| *p == Purpose::Repair);
    rows.push(setting(
        lang.t(Key::RepairTitle),
        lang.t(Key::RepairText),
        ui_button(lang.t(Key::RepairButton))
            .icon(Icon::Wrench)
            .loading_maybe(repairing)
            .on_press_maybe(repairing.is_none().then_some(Msg::Repair)),
    ));
    let leaving = ctx.loading(|p| *p == Purpose::Leave);
    let mut blocks = vec![
        section_head(lang.t(Key::SettingsNetwork), lang.t(Key::SettingsNetworkText)),
        overlan_ui::widget::property::settings_group(rows),
    ];
    if let Some(prefs) = snapshot.connection {
        let asking = ctx.loading(|p| *p == Purpose::SetConnection).is_some();
        let shown = state.asked.filter(|_| asking).unwrap_or(prefs);
        blocks.push(connection_section(lang, snapshot, shown));
    }
    blocks.push(settings_section(
        lang.t(Key::DangerZone),
        vec![setting(
            lang.t(Key::LeaveTitle),
            lang.t(Key::LeaveText),
            ui_button(lang.t(Key::LeaveButton))
                .variant(Variant::Danger)
                .icon(Icon::LogOut)
                .loading_maybe(leaving)
                .on_press_maybe(leaving.is_none().then_some(Msg::Leave)),
        )],
    ));
    page_blocks(blocks)
}

/// How this device connects: the user's choices, each with what it does
/// and what is happening right now.
fn connection_section<'a>(lang: Lang, snapshot: &Snapshot, prefs: ConnectionPrefs) -> Element<'a, Msg> {
    let transport_help = match prefs.transport {
        TransportChoice::Auto => Key::TransportAutoHelp,
        TransportChoice::Udp => Key::TransportUdpHelp,
        TransportChoice::Tcp => Key::TransportTcpHelp,
    };
    let (transport_now, transport_tone) = transport_now(lang, snapshot, prefs);
    let transport = setting_with(
        lang.t(Key::ServerTransportTitle),
        column![
            help_text(lang.t(transport_help)),
            live_line(transport_tone, transport_now)
        ]
        .spacing(4),
        segmented(
            [
                (lang.t(Key::ChoiceAuto), TransportChoice::Auto),
                (lang.t(Key::ChoiceForceUdp), TransportChoice::Udp),
                (lang.t(Key::ChoiceForceTcp), TransportChoice::Tcp),
            ],
            &prefs.transport,
            Msg::Transport,
        ),
    );
    let path_help = match prefs.path {
        PathChoice::Auto => Key::PathAutoHelp,
        PathChoice::Direct => Key::PathDirectHelp,
        PathChoice::Shortcut => Key::PathShortcutHelp,
        PathChoice::Relay => Key::PathRelayHelp,
    };
    let mut path_detail = column![help_text(lang.t(path_help))].spacing(4);
    if let Some((now, tone)) = path_now(lang, snapshot, prefs) {
        path_detail = path_detail.push(live_line(tone, now));
    }
    let path = setting_with(
        lang.t(Key::PathChoiceTitle),
        path_detail,
        segmented(
            [
                (lang.t(Key::ChoiceAuto), PathChoice::Auto),
                (lang.t(Key::ChoiceDirect), PathChoice::Direct),
                (lang.t(Key::ChoiceShortcut), PathChoice::Shortcut),
                (lang.t(Key::ChoiceRelay), PathChoice::Relay),
            ],
            &prefs.path,
            Msg::Path,
        ),
    );
    column![
        text(lang.t(Key::ConnectionSection))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT),
        help_text(lang.t(Key::ConnectionSectionText)),
        overlan_ui::widget::property::settings_group(vec![transport, path]),
    ]
    .spacing(8)
    .into()
}

/// What the server connection is doing now, against what was chosen.
fn transport_now(lang: Lang, snapshot: &Snapshot, prefs: ConnectionPrefs) -> (String, iced::Color) {
    let retry = || snapshot.udp_retry_in_secs.unwrap_or(0).to_string();
    match (snapshot.status, snapshot.transport) {
        (Status::Connected, Some(Transport::Udp)) if prefs.transport == TransportChoice::Tcp => {
            (lang.t(Key::TransportNowUdpForcedTcp).to_owned(), color::WARN)
        }
        (Status::Connected, Some(Transport::Udp)) => {
            (lang.t(Key::TransportNowUdp).to_owned(), color::SUCCESS)
        }
        (Status::Connected, Some(Transport::Tcp)) => match prefs.transport {
            TransportChoice::Tcp => (lang.t(Key::TransportNowTcpChosen).to_owned(), color::SUCCESS),
            TransportChoice::Udp => (
                lang.tf(Key::TransportNowTcpForcedUdp, &[("secs", &retry())]),
                color::WARN,
            ),
            TransportChoice::Auto => (
                lang.tf(Key::TransportNowTcpBlocked, &[("secs", &retry())]),
                color::WARN,
            ),
        },
        _ => (lang.t(Key::TransportNowOffline).to_owned(), color::MUTED),
    }
}

/// Whether the chosen path is in use with every online member, when one
/// was chosen.
fn path_now(lang: Lang, snapshot: &Snapshot, prefs: ConnectionPrefs) -> Option<(String, iced::Color)> {
    if prefs.path == PathChoice::Auto || snapshot.status != Status::Connected {
        return None;
    }
    let apart: Vec<_> = snapshot
        .members
        .iter()
        .filter_map(|m| m.note.filter(|_| m.online).map(|note| (m, note)))
        .collect();
    let names: Vec<&str> = apart.iter().map(|(m, _)| m.name.as_str()).collect();
    Some(if names.is_empty() {
        (lang.t(Key::PathNowAll).to_owned(), color::SUCCESS)
    } else if let [(member, note)] = apart.as_slice() {
        // One member: the reason itself, not a pointer to it.
        (super::members::note_text(lang, member, *note), color::WARN)
    } else {
        (
            lang.tf(Key::PathNowSome, &[("names", &names.join(", "))]),
            color::WARN,
        )
    })
}

fn help_text<'a>(body: &str) -> Element<'a, Msg> {
    text(body.to_owned())
        .size(TEXT_SMALL)
        .color(color::MUTED)
        .wrapping(text::Wrapping::WordOrGlyph)
        .width(Length::Fill)
        .into()
}

/// A colored dot and a sentence that may wrap.
fn live_line<'a>(tone: iced::Color, body: String) -> Element<'a, Msg> {
    row![
        container(space())
            .width(6)
            .height(6)
            .style(move |_theme| overlan_ui::style::container::filled(tone, 3.0)),
        text(body)
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
            .wrapping(text::Wrapping::WordOrGlyph)
            .width(Length::Fill),
    ]
    .spacing(7)
    .align_y(Alignment::Center)
    .into()
}

fn general_page<'a>(ctx: &Ctx<'_>) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let languages: Vec<LangChoice> = Lang::ALL.into_iter().map(LangChoice).collect();
    page_blocks(vec![
        section_head(lang.t(Key::SettingsGeneral), lang.t(Key::SettingsGeneralText)),
        overlan_ui::widget::property::settings_group(vec![setting(
            lang.t(Key::LanguageLabel),
            lang.t(Key::LanguageHelp),
            select(languages, Some(LangChoice(lang)), |choice: LangChoice| {
                Msg::Language(choice.0)
            }),
        )]),
    ])
}

fn games_page<'a>(
    lang: Lang,
    game: &'a PlaySettings,
    folder: Option<&'a Path>,
    covers: bool,
) -> Element<'a, Msg> {
    let folder_detail: Element<'a, Msg> = match folder {
        Some(folder) => selectable(&folder.display().to_string(), TEXT_SMALL, true, Msg::Noop).into(),
        None => text(lang.t(Key::GamesFolderNone))
            .size(TEXT_SMALL)
            .color(color::MUTED)
            .into(),
    };
    let qualities: Vec<QualityChoice> = Quality::ALL
        .into_iter()
        .map(|value| QualityChoice {
            value,
            label: lang.t(quality_key(value)).to_owned(),
        })
        .collect();
    let current = qualities.iter().find(|q| q.value == game.quality).cloned();
    let volume = row![
        Icon::Volume.view(14.0, color::MUTED),
        slider(0.0..=1.0, f32::from(game.volume) / 100.0, Msg::Volume),
        text(format!("{}", game.volume))
            .size(TEXT_SMALL)
            .color(color::TEXT_2)
            .width(26)
            .align_x(Alignment::End),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    page_blocks(vec![
        section_head(lang.t(Key::SettingsGames), lang.t(Key::SettingsGamesText)),
        settings_section(
            lang.t(Key::NavLibrary),
            vec![
                setting_with(
                    lang.t(Key::GamesFolder),
                    folder_detail,
                    ui_button(lang.t(Key::PlayChangeFolder))
                        .icon(Icon::Folder)
                        .on_press(Msg::ChooseFolder),
                ),
                setting(
                    lang.t(Key::CoversTitle),
                    lang.t(Key::CoversText),
                    toggle(covers, Msg::Covers),
                ),
            ],
        ),
        settings_section(
            lang.t(Key::SettingsInGame),
            vec![
                setting(lang.t(Key::VolumeTitle), lang.t(Key::VolumeText), volume),
                setting(
                    lang.t(Key::MuteTitle),
                    lang.t(Key::MuteText),
                    toggle(game.muted, Msg::Muted),
                ),
                setting(
                    lang.t(Key::QualityTitle),
                    lang.t(Key::QualityText),
                    select(qualities, current, |choice: QualityChoice| {
                        Msg::Quality(choice.value)
                    }),
                ),
                setting(
                    lang.t(Key::ShowPlayersTitle),
                    lang.t(Key::ShowPlayersText),
                    toggle(game.show_players, Msg::ShowPlayers),
                ),
            ],
        ),
        settings_section(
            lang.t(Key::FilterTitle),
            Console::ALL
                .into_iter()
                .filter(|console| *console != Console::Switch)
                .map(|console| setting(console.name(), "", filter_select(lang, game, Some(console))))
                .chain([setting(
                    lang.t(Key::FilterViewer),
                    lang.t(Key::FilterViewerText),
                    filter_select(lang, game, None),
                )])
                .collect(),
        ),
    ])
}

/// A drop-down of the filters `console` offers (`None`: a shared screen's
/// viewer, which cannot know the console).
fn filter_select<'a>(lang: Lang, game: &PlaySettings, console: Option<Console>) -> Element<'a, Msg> {
    let choices: Vec<FilterChoice> = console
        .map_or(
            &[Filter::Original, Filter::Smooth, Filter::Crt][..],
            Filter::choices,
        )
        .iter()
        .map(|&value| FilterChoice {
            value,
            label: lang.t(filter_key(value)).to_owned(),
        })
        .collect();
    let current = choices.iter().find(|c| c.value == game.filter(console)).cloned();
    select(choices, current, move |choice: FilterChoice| {
        Msg::Filter(console, choice.value)
    })
}

const fn filter_key(filter: Filter) -> Key {
    match filter {
        Filter::Original => Key::FilterOriginal,
        Filter::Smooth => Key::FilterSmooth,
        Filter::Crt => Key::FilterCrt,
        Filter::Lcd => Key::FilterLcd,
    }
}

const fn quality_key(quality: Quality) -> Key {
    match quality {
        Quality::Auto => Key::QualityAuto,
        Quality::High => Key::QualityHigh,
        Quality::Medium => Key::QualityMedium,
        Quality::Low => Key::QualityLow,
    }
}

/// The emulators Overlan Play downloads, one row per console.
fn consoles_page<'a>(ctx: &Ctx<'_>, play: &play::State) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let mut rows = Vec::new();
    for console in Console::ALL {
        let core = console.core();
        let games = play.games.iter().filter(|g| g.console == console).count();
        let mut detail = format!("{} \u{b7} {}", core.name, play::megabytes(core.file().size));
        if games > 0 {
            detail = format!(
                "{detail} \u{b7} {}",
                if games == 1 {
                    lang.t(Key::PlayPickerOneGame).to_owned()
                } else {
                    lang.tf(Key::PlayPickerGames, &[("n", &games.to_string())])
                }
            );
        }
        let installed = play.installed.contains(&console);
        let installing = play.installing.contains(&console);
        let control: Element<'a, Msg> = if installed {
            let mut controls = row![].spacing(SPACE_SM).align_y(Alignment::Center);
            if console == Console::Switch {
                let busy = play.setting_up_switch;
                let shown = if play.switch_missing(console).is_some() {
                    status(color::WARN, lang.t(Key::SwitchMissingShort))
                } else if let Some(version) = play.switch.version() {
                    status(color::SUCCESS, lang.tf(Key::SwitchReady, &[("version", version)]))
                } else {
                    status(color::SUCCESS, lang.t(Key::SwitchReadyPlain))
                };
                controls = controls.push(shown).push(
                    ui_button(lang.t(Key::SwitchSetUpShort))
                        .size(Size::Small)
                        .variant(if play.switch_missing(console).is_some() {
                            Variant::Primary
                        } else {
                            Variant::Secondary
                        })
                        .loading_maybe(busy.then_some(ctx.seconds))
                        .on_press_maybe((!busy).then_some(Msg::SetUpSwitch)),
                );
            } else if console.bios_dir().is_some() {
                if play.needs_bios(console) {
                    controls = controls.push(status(color::WARN, lang.t(Key::BiosMissingShort)));
                    controls = controls.push(
                        ui_button(lang.t(Key::BiosPickShort))
                            .size(Size::Small)
                            .variant(Variant::Primary)
                            .on_press(Msg::PickBios(console)),
                    );
                } else {
                    let label = play.bios.get(&console).cloned().unwrap_or_default();
                    let shown = if label.is_empty() {
                        lang.t(Key::BiosReadyPlain).to_owned()
                    } else {
                        lang.tf(Key::BiosReady, &[("name", &label)])
                    };
                    controls = controls.push(status(color::SUCCESS, shown));
                }
            } else {
                controls = controls.push(status(color::SUCCESS, lang.t(Key::ConsoleInstalled)));
            }
            controls
                .push(
                    ui_button(lang.t(Key::ComponentRemove))
                        .size(Size::Small)
                        .variant(Variant::Ghost)
                        .on_press(Msg::Component(console, false)),
                )
                .into()
        } else {
            let label = if installing {
                Key::StatusInstalling
            } else {
                Key::ComponentInstall
            };
            ui_button(lang.t(label))
                .size(Size::Small)
                .icon(Icon::Download)
                .loading_maybe(installing.then_some(ctx.seconds))
                .on_press_maybe((!installing).then_some(Msg::Component(console, true)))
                .into()
        };
        rows.push(setting(console.name(), detail, control));
    }
    page_blocks(vec![
        section_head(
            lang.t(Key::SettingsComponents),
            lang.t(Key::SettingsComponentsText),
        ),
        overlan_ui::widget::property::settings_group(rows),
    ])
}

fn updates_page<'a>(ctx: &Ctx<'_>, snapshot: &Snapshot) -> Element<'a, Msg> {
    let update = snapshot.update.as_ref();
    let lang = ctx.lang;
    let mut rows = vec![setting(
        lang.t(Key::UpdatesVersion),
        lang.t(Key::UpdatesVersionHelp),
        text(APP_VERSION)
            .size(TEXT_BASE)
            .font(font::MONO)
            .color(color::TEXT_2),
    )];
    // Only the Windows service updates itself (see `overlan-service`).
    if cfg!(windows) || (cfg!(test) && snapshot.update_channel.is_some()) {
        let checking = ctx.loading(|p| *p == Purpose::CheckUpdate);
        let installing = ctx.loading(|p| *p == Purpose::ApplyUpdate);
        let switching = ctx.loading(|p| *p == Purpose::SetUpdateChannel);
        let busy = checking.is_some() || installing.is_some() || switching.is_some();
        if let Some(channel) = snapshot.update_channel {
            let control = if switching.is_some() {
                text(lang.t(Key::ChannelPending)).size(TEXT_BASE).into()
            } else if busy {
                text(match channel {
                    UpdateChannel::Stable => lang.t(Key::ChannelStable),
                    UpdateChannel::Nightly => "Nightly",
                })
                .size(TEXT_BASE)
                .into()
            } else {
                segmented(
                    [
                        (lang.t(Key::ChannelStable), UpdateChannel::Stable),
                        ("Nightly", UpdateChannel::Nightly),
                    ],
                    &channel,
                    Msg::Channel,
                )
            };
            rows.push(setting(
                lang.t(Key::UpdatesChannel),
                lang.t(Key::ChannelHelp),
                control,
            ));
        }
        let state: String = match update {
            Some(update) if update.ready => lang.tf(Key::UpdatesReady, &[("version", &update.version)]),
            Some(update) => lang.tf(Key::UpdatesDownloading, &[("version", &update.version)]),
            None => lang.t(Key::UpdatesAutomatic).to_owned(),
        };
        let mut buttons = row![].spacing(SPACE_SM);
        // While a newer version downloads, looking for one makes no sense.
        if update.is_none_or(|update| update.ready) {
            buttons = buttons.push(
                ui_button(lang.t(Key::UpdatesCheck))
                    .icon(Icon::Refresh)
                    .loading_maybe(checking)
                    .on_press_maybe((!busy).then_some(Msg::CheckUpdates)),
            );
        }
        if let Some(request) = snapshot.install_request() {
            buttons = buttons.push(
                ui_button(lang.t(Key::UpdateNow))
                    .variant(Variant::Primary)
                    .loading_maybe(installing)
                    .on_press_maybe((!busy).then_some(Msg::InstallUpdate(request))),
            );
        }
        rows.push(setting(lang.t(Key::UpdatesStatus), state, buttons));
        if let Some(update) = update.filter(|update| !update.notes.trim().is_empty()) {
            rows.push(setting(
                lang.tf(Key::UpdatesNotes, &[("version", &update.version)]),
                update.notes.trim().to_owned(),
                space(),
            ));
        }
    } else {
        rows.push(setting(
            lang.t(Key::UpdatesStatus),
            lang.t(Key::UpdatesManual),
            space(),
        ));
    }
    page_blocks(vec![
        section_head(lang.t(Key::UpdatesSection), lang.t(Key::UpdatesPageText)),
        overlan_ui::widget::property::settings_group(rows),
    ])
}

fn diagnostics_page<'a>(state: &'a State, ctx: &Ctx<'_>, diagnostics: bool) -> Element<'a, Msg> {
    let lang = ctx.lang;
    let repairing = ctx.loading(|p| *p == Purpose::Repair);
    let can_send = !state.problem.trim().is_empty();
    let problem = column![
        text(lang.t(Key::ReportProblem))
            .size(TEXT_BASE)
            .font(font::MEDIUM)
            .color(color::TEXT),
        text(lang.t(Key::ReportProblemHelp))
            .size(TEXT_SMALL)
            .color(color::MUTED)
            .wrapping(text::Wrapping::WordOrGlyph),
        row![
            field(lang.t(Key::ReportProblemPlaceholder), &state.problem)
                .on_input(Msg::ProblemText)
                .on_submit_maybe(can_send.then_some(Msg::SendProblem)),
            ui_button(lang.t(Key::ReportProblemSend))
                .variant(Variant::Primary)
                .on_press_maybe(can_send.then_some(Msg::SendProblem)),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_SM);
    page_blocks(vec![
        section_head(
            lang.t(Key::SettingsTroubleshooting),
            lang.t(Key::DiagnosticsPageText),
        ),
        overlan_ui::widget::property::settings_group(vec![
            setting(
                lang.t(Key::DiagnosticsSection),
                lang.t(Key::DiagnosticsText),
                ui_button(lang.t(Key::DiagnosticsCopy))
                    .icon(Icon::Copy)
                    .on_press(Msg::CopyReport),
            ),
            setting(
                lang.t(Key::RepairTitle),
                lang.t(Key::RepairText),
                ui_button(lang.t(Key::RepairButton))
                    .icon(Icon::Wrench)
                    .loading_maybe(repairing)
                    .on_press_maybe(repairing.is_none().then_some(Msg::Repair)),
            ),
        ]),
        settings_section(
            lang.t(Key::DiagSection),
            vec![
                setting(
                    lang.t(Key::DiagToggle),
                    lang.t(Key::DiagToggleHelp),
                    toggle(diagnostics, Msg::Diagnostics),
                ),
                container(problem).padding([SPACE_MD, 14.0]).into(),
            ],
        ),
    ])
}

fn about_page<'a>(lang: Lang, snapshot: &Snapshot) -> Element<'a, Msg> {
    let mut credits = vec![
        setting("Overlan Play", lang.t(Key::CreditsPlayLine), license("GPL-3.0")),
        setting("mGBA", lang.t(Key::CreditsMgba), license("MPL-2.0")),
    ];
    for console in Console::ALL {
        let core = console.core();
        credits.push(setting(core.name, console.name(), license(core.license)));
    }
    credits.push(setting(
        "Manrope, Geist Mono",
        lang.t(Key::CreditsFonts),
        license("OFL-1.1"),
    ));
    credits.push(setting("Lucide", lang.t(Key::CreditsIcons), license("ISC")));
    credits.push(setting(
        "libretro-thumbnails",
        lang.t(Key::CreditsCovers),
        space(),
    ));
    page_blocks(vec![
        section_head(lang.t(Key::AboutSection), lang.t(Key::AboutText)),
        overlan_ui::widget::property::settings_group(vec![
            setting(
                lang.t(Key::AboutApp),
                "",
                text(APP_VERSION)
                    .size(TEXT_BASE)
                    .font(font::MONO)
                    .color(color::TEXT_2),
            ),
            setting(
                lang.t(Key::AboutService),
                lang.t(Key::AboutServiceHelp),
                text(snapshot.service_version.clone())
                    .size(TEXT_BASE)
                    .font(font::MONO)
                    .color(color::TEXT_2),
            ),
        ]),
        settings_section(lang.t(Key::CreditsTitle), credits),
    ])
}

fn license<'a>(name: &str) -> Element<'a, Msg> {
    text(name.to_owned())
        .size(TEXT_SMALL)
        .font(font::MONO)
        .color(color::MUTED)
        .into()
}

fn own_name(snapshot: Option<&Snapshot>) -> Option<&str> {
    snapshot.and_then(|s| s.me.as_ref()).map(|me| me.name.as_str())
}

fn network_name(snapshot: Option<&Snapshot>) -> Option<&str> {
    snapshot.and_then(|s| s.network_name.as_deref())
}

#[cfg(test)]
mod tests {
    use overlan_ipc::{Quality as LinkQuality, SelfInfo, Status};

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
            reports: false,
            server_quality: LinkQuality::default(),
            server_address: None,
            public_address: None,
            nat_strict: None,
            members: Vec::new(),
            hosting: None,
            chat: Vec::new(),
            problem: None,
            update: None,
            update_channel: None,
            connection: Some(overlan_ipc::ConnectionPrefs::default()),
            udp_retry_in_secs: None,
        }
    }

    #[test]
    fn channel_selection_requires_support_and_installs_name_the_offer() {
        let mut current = snapshot("Ana", "Friday", Role::Member);
        let mut state = State::default();
        let mut game = PlaySettings::default();
        let channel = UpdateChannel::Nightly;
        let select = Msg::Channel(channel);
        assert_eq!(state.update(select.clone(), Some(&current), &mut game), None);
        current.update_channel = Some(UpdateChannel::Stable);
        assert_eq!(
            state.update(select.clone(), Some(&current), &mut game),
            Some(Action::Send(
                RequestKind::SetUpdateChannel { channel },
                Purpose::SetUpdateChannel
            ))
        );
        current.update_channel = Some(channel);
        assert_eq!(state.update(select, Some(&current), &mut game), None);
        assert_eq!(current.install_request(), None);
        current.update = Some(overlan_ipc::UpdateInfo {
            ready: true,
            version: "1.2.3".into(),
            notes: String::new(),
        });
        assert_eq!(
            current.install_request(),
            Some(RequestKind::ApplyRelease {
                channel,
                version: "1.2.3".into()
            })
        );
        current.update_channel = Some(UpdateChannel::Stable);
        assert_eq!(
            current.install_request(),
            Some(RequestKind::ApplyRelease {
                channel: UpdateChannel::Stable,
                version: "1.2.3".into()
            })
        );
        current.update_channel = None;
        assert_eq!(current.install_request(), Some(RequestKind::ApplyUpdate));
        assert_eq!(
            state.update(
                Msg::InstallUpdate(RequestKind::ApplyRelease {
                    channel,
                    version: "1.2.3".into()
                }),
                Some(&current),
                &mut game
            ),
            None
        );
    }

    #[test]
    fn connection_choices_are_sent_only_when_they_change() {
        let mut current = snapshot("Ana", "Friday", Role::Member);
        let mut game = PlaySettings::default();
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::Transport(TransportChoice::Tcp), Some(&current), &mut game),
            Some(Action::Send(
                RequestKind::SetConnection {
                    connection: ConnectionPrefs {
                        transport: TransportChoice::Tcp,
                        path: PathChoice::Auto,
                    }
                },
                Purpose::SetConnection
            ))
        );
        assert_eq!(
            state.update(Msg::Path(PathChoice::Auto), Some(&current), &mut game),
            None
        );
        // A service too old for the choices gets nothing.
        current.connection = None;
        assert_eq!(
            state.update(Msg::Path(PathChoice::Relay), Some(&current), &mut game),
            None
        );
    }

    #[test]
    fn the_live_transport_line_follows_the_engine() {
        let mut current = snapshot("Ana", "Friday", Role::Member);
        let auto = ConnectionPrefs::default();
        current.transport = Some(Transport::Tcp);
        current.udp_retry_in_secs = Some(40);
        let (line, tone) = transport_now(Lang::Es, &current, auto);
        assert_eq!(
            line,
            "Ahora: TCP. Tu red parece bloquear UDP; se vuelve a probar UDP en 40 s."
        );
        assert_eq!(tone, color::WARN);
        let tcp = ConnectionPrefs {
            transport: TransportChoice::Tcp,
            ..auto
        };
        assert_eq!(
            transport_now(Lang::En, &current, tcp).0,
            "Now: TCP, as you chose."
        );
        current.transport = Some(Transport::Udp);
        assert_eq!(transport_now(Lang::En, &current, auto).0, "Now: UDP.");
        current.status = Status::Connecting;
        assert_eq!(transport_now(Lang::En, &current, auto).0, "Now: not connected.");
    }

    #[test]
    fn renaming_the_network_requires_a_valid_changed_name() {
        let current = snapshot("Ana", "Friday", Role::Owner);
        let mut game = PlaySettings::default();
        let mut state = State::default();
        state.sync(Some(&current));
        assert_eq!(state.update(Msg::SaveNetwork, Some(&current), &mut game), None);

        state.update(Msg::Network(" Saturday LAN ".into()), Some(&current), &mut game);
        assert_eq!(
            state.update(Msg::SaveNetwork, Some(&current), &mut game),
            Some(Action::Send(
                RequestKind::Admin {
                    request: AdminCommand::RenameNetwork {
                        name: "Saturday LAN".into()
                    }
                },
                Purpose::RenameNetwork
            ))
        );
    }

    #[test]
    fn saving_requires_a_valid_changed_name() {
        let current = snapshot("Ana", "Friday", Role::Member);
        let current = Some(&current);
        let mut game = PlaySettings::default();
        let mut state = State::default();
        state.sync(current);
        assert_eq!(state.update(Msg::SaveName, current, &mut game), None);
        state.update(Msg::Name("Ana Maria".into()), current, &mut game);
        assert_eq!(
            state.update(Msg::SaveName, current, &mut game),
            Some(Action::Send(
                RequestKind::SetName {
                    name: "Ana Maria".into()
                },
                Purpose::SetName
            ))
        );
    }

    #[test]
    fn game_settings_change_and_ask_to_be_saved() {
        let mut game = PlaySettings::default();
        let mut state = State::default();
        state.update(Msg::Volume(0.426), None, &mut game);
        assert_eq!(game.volume, 43);
        assert!(state.take_play_changed());
        assert!(!state.take_play_changed());
        state.update(Msg::Quality(Quality::Low), None, &mut game);
        assert_eq!(game.quality, Quality::Low);
        assert!(state.take_play_changed());
    }

    #[test]
    fn opening_a_page_goes_to_the_settings() {
        let mut game = PlaySettings::default();
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::Open(Page::Network), None, &mut game),
            Some(Action::Navigate(Tab::Settings))
        );
        assert_eq!(state.page, Page::Network);
    }

    #[test]
    fn leaving_asks_for_confirmation() {
        let mut game = PlaySettings::default();
        let mut state = State::default();
        assert_eq!(
            state.update(Msg::Leave, None, &mut game),
            Some(Action::Ask(Dialog::LeaveNetwork))
        );
    }

    #[test]
    fn a_network_name_that_can_be_typed_can_be_saved() {
        let mut state = State::default();
        let mut game = PlaySettings::default();
        for (typed, kept) in [
            ("\u{1F3AE}".repeat(9), "\u{1F3AE}".repeat(8)),
            ("x".repeat(40), "x".repeat(32)),
            // The last letter would end at byte 33.
            (format!("{}\u{f1}", "x".repeat(31)), "x".repeat(31)),
        ] {
            state.update(Msg::Network(typed), None, &mut game);
            assert_eq!(validate::network_name(&state.network), Ok(kept));
        }
    }
}
