//! Application state, update loop and view dispatch.

mod playing;

use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::widget::column;
use iced::{Element, Size, Subscription, Task, Theme, clipboard, window};
use overlan_ipc::{
    AdminCommand, ChatMessage, Endpoint, Event as ServiceEvent, Failure, FailureCode, InviteInfo,
    RequestKind, Response, Role, ServerStats, ServiceMessage, Snapshot, Status, UpdateInfo,
};
use overlan_ui::anim::{self, Clock};
use overlan_ui::theme;
use overlan_ui::theme::metrics::SPACE_SM;
use overlan_ui::widget::modal::{confirm, modal};
use overlan_ui::widget::toast::{self, toast_layer};

use crate::action::{Action, Dialog, Purpose, Tab};
use crate::i18n::{Key, Lang};
use crate::ipc::{self, Handle, LinkIssue, Tracker};
use crate::play::bios::BiosError;
use crate::play::catalog::Console;
use crate::play::components::InstallError;
use crate::play::launch::Way;
use crate::play::library::Game;
use crate::prefs::{self, Prefs};
use crate::screen::{self, Ctx, admin, chat, home, onboarding, play, settings};

use self::playing::{JoinError, Joinable, Running};

/// How long a toast stays visible.
const TOAST_DURATION: Duration = Duration::from_millis(2500);

/// Opens the window and runs the application until it closes.
pub(crate) fn run() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("Overlan")
        .theme(App::theme)
        .subscription(App::subscription)
        .window(window::Settings {
            size: Size::new(440.0, 700.0),
            min_size: Some(Size::new(420.0, 640.0)),
            icon: overlan_ui::brand::window_icon(),
            // Matches `StartupWMClass` of the Linux menu entry.
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: "overlan".to_owned(),
                ..window::settings::PlatformSpecific::default()
            },
            ..window::Settings::default()
        })
        .run()
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Frame(Instant),
    Ipc(ipc::Event),
    Onboarding(onboarding::Msg),
    Home(home::Msg),
    Chat(chat::Msg),
    Admin(admin::Msg),
    Settings(settings::Msg),
    Play(play::Msg),
    /// The folder dialog closed.
    FolderPicked(Option<PathBuf>),
    PlayInstalled(Console, Result<(), InstallError>),
    /// The BIOS dialog closed (`None`) or the picked file was added.
    BiosAdded(Console, Option<Result<String, BiosError>>),
    JoinResolved(IpAddr, Result<Joinable, JoinError>),
    /// A game kept in an archive was unpacked (or could not be).
    GameUnpacked(Box<Game>, Way, Result<PathBuf, String>),
    /// Checks whether the running game has closed.
    PlayTick,
    Navigate(Tab),
    /// Forget a removed membership.
    LeaveRemoved,
    ConfirmDialog,
    CloseDialog,
    DismissProblem,
    InstallUpdate,
    DismissUpdate,
    ToastExpired(u64),
}

/// State of the connection to the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Link {
    /// No attempt has finished yet.
    Starting,
    Up,
    Down(LinkIssue),
}

/// Which screen to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Loading,
    Unavailable(LinkIssue),
    Onboarding,
    Removed,
    Main,
}

/// Picks the screen from the link state and the last known status.
pub(crate) fn route(link: Link, status: Option<Status>) -> Route {
    match (link, status) {
        (Link::Down(issue), _) => Route::Unavailable(issue),
        (Link::Starting | Link::Up, None) | (Link::Starting, Some(_)) => Route::Loading,
        (Link::Up, Some(Status::NotJoined | Status::Joining)) => Route::Onboarding,
        (Link::Up, Some(Status::Removed)) => Route::Removed,
        (Link::Up, Some(_)) => Route::Main,
    }
}

#[derive(Debug)]
struct Toast {
    id: u64,
    kind: toast::Kind,
    text: String,
}

pub(crate) struct App {
    lang: Lang,
    prefs: Prefs,
    prefs_path: Option<PathBuf>,
    endpoint: Endpoint,
    clock: Clock,
    link: Link,
    handle: Option<Handle>,
    snapshot: Option<Snapshot>,
    pending: Tracker<Purpose>,
    tab: Tab,
    onboarding: onboarding::State,
    home: home::State,
    chat: chat::State,
    admin: admin::State,
    settings: settings::State,
    play: play::State,
    /// Overlan Play's per-user data folder.
    play_data: Option<PathBuf>,
    running: Option<Running>,
    /// A friend's game to join once its console is installed.
    pending_join: Option<(Game, IpAddr)>,
    /// A game is being unpacked from its archive.
    unpacking: bool,
    dialog: Option<Dialog>,
    toast: Option<Toast>,
    toast_seq: u64,
    unread_chat: u32,
    dismissed_problem: Option<FailureCode>,
    /// The version whose notice the user sent away with "Later".
    dismissed_update: Option<String>,
}

impl App {
    pub(crate) fn new() -> (Self, Task<Message>) {
        let prefs_path = prefs::default_path();
        let prefs = prefs_path.as_deref().map(Prefs::load_from).unwrap_or_default();
        let mut app = Self {
            lang: prefs.language.unwrap_or_else(Lang::detect),
            prefs,
            prefs_path,
            endpoint: ipc::endpoint(),
            clock: Clock::new(),
            link: Link::Starting,
            handle: None,
            snapshot: None,
            pending: Tracker::new(),
            tab: Tab::default(),
            onboarding: onboarding::State::new(),
            home: home::State::default(),
            chat: chat::State::default(),
            admin: admin::State::default(),
            settings: settings::State::default(),
            play: play::State::default(),
            play_data: crate::play::data_dir(),
            running: None,
            pending_join: None,
            unpacking: false,
            dialog: None,
            toast: None,
            toast_seq: 0,
            unread_chat: 0,
            dismissed_problem: None,
            dismissed_update: None,
        };
        let task = app.start_play();
        (app, task)
    }

    fn theme(_state: &Self) -> Theme {
        theme::overlan()
    }

    fn subscription(&self) -> Subscription<Message> {
        let service = ipc::subscription(&self.endpoint).map(Message::Ipc);
        let mut subscriptions = vec![service];
        if self.animating() {
            subscriptions.push(anim::frames().map(Message::Frame));
        }
        if self.running.is_some() {
            subscriptions.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::PlayTick));
        }
        Subscription::batch(subscriptions)
    }

    /// Whether something visible is animated. Frames are only requested
    /// then, so an idle window does not redraw continuously.
    fn animating(&self) -> bool {
        let busy_status = matches!(self.status(), Some(Status::Connecting | Status::Joining));
        let screen_animates = matches!(self.route(), Route::Loading | Route::Unavailable(_));
        screen_animates || busy_status || self.pending.any(|_| true) || self.play.busy()
    }

    fn status(&self) -> Option<Status> {
        self.snapshot.as_ref().map(|snapshot| snapshot.status)
    }

    fn route(&self) -> Route {
        route(self.link, self.status())
    }

    fn is_owner(&self) -> bool {
        self.snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.me.as_ref())
            .is_some_and(|me| me.role == Role::Owner)
    }

    /// The visible tab: the owner-only tab falls back to the members tab.
    fn current_tab(&self) -> Tab {
        if self.tab == Tab::Manage && !self.is_owner() {
            Tab::Members
        } else {
            self.tab
        }
    }

    // ----- update -------------------------------------------------------

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Frame(now) => {
                self.clock.tick(now);
                Task::none()
            }
            Message::Ipc(event) => self.on_ipc(event),
            Message::Onboarding(msg) => {
                let action = self.onboarding.update(msg);
                self.perform_all(action)
            }
            Message::Home(msg) => {
                let status = self.status().unwrap_or(Status::NotJoined);
                let action = self.home.update(msg, status);
                self.perform_all(action)
            }
            Message::Chat(msg) => {
                let action = self.chat.update(msg);
                self.perform_all(action)
            }
            Message::Admin(msg) => {
                let action = self.admin.update(msg, self.lang);
                self.perform_all(action)
            }
            Message::Settings(msg) => {
                let action = self.settings.update(msg, self.snapshot.as_ref());
                self.perform_all(action)
            }
            Message::Play(msg) => {
                let action = self.play.update(msg);
                self.perform_all(action)
            }
            Message::FolderPicked(folder) => self.folder_picked(folder),
            Message::PlayInstalled(console, result) => self.installed(console, result),
            Message::BiosAdded(console, result) => self.bios_added(console, result),
            Message::JoinResolved(address, result) => self.join_resolved(address, result),
            Message::GameUnpacked(game, way, result) => self.game_unpacked(*game, way, result),
            Message::PlayTick => self.play_tick(),
            Message::Navigate(tab) => self.navigate(tab),
            Message::LeaveRemoved => self.send(RequestKind::Leave, Purpose::Leave),
            Message::ConfirmDialog => self.confirm_dialog(),
            Message::CloseDialog => {
                self.dialog = None;
                Task::none()
            }
            Message::DismissProblem => {
                self.dismissed_problem = self.snapshot.as_ref().and_then(|snapshot| snapshot.problem);
                Task::none()
            }
            Message::InstallUpdate => self.send(RequestKind::ApplyUpdate, Purpose::ApplyUpdate),
            Message::DismissUpdate => {
                self.dismissed_update = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.update.as_ref())
                    .map(|update| update.version.clone());
                Task::none()
            }
            Message::ToastExpired(id) => {
                if self.toast.as_ref().is_some_and(|toast| toast.id == id) {
                    self.toast = None;
                }
                Task::none()
            }
        }
    }

    fn perform_all(&mut self, actions: impl IntoIterator<Item = Action>) -> Task<Message> {
        let tasks: Vec<_> = actions.into_iter().map(|action| self.perform(action)).collect();
        Task::batch(tasks)
    }

    fn perform(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Send(command, purpose) => self.send(command, purpose),
            Action::Copy(text) => Task::batch([
                clipboard::write(text),
                self.show_toast(toast::Kind::Ok, Key::Copied),
            ]),
            Action::Ask(dialog) => {
                self.dialog = Some(dialog);
                Task::none()
            }
            Action::SetLanguage(lang) => {
                self.set_language(lang);
                Task::none()
            }
            Action::SetAdvanced(on) => {
                self.prefs.advanced = on;
                self.save_prefs();
                Task::none()
            }
            Action::Play(requests) => {
                let tasks: Vec<_> = requests.into_iter().map(|r| self.play_request(r)).collect();
                Task::batch(tasks)
            }
        }
    }

    fn set_language(&mut self, lang: Lang) {
        self.lang = lang;
        self.prefs.language = Some(lang);
        self.save_prefs();
    }

    fn save_prefs(&self) {
        if let Some(path) = &self.prefs_path
            && let Err(error) = self.prefs.save_to(path)
        {
            tracing::warn!(%error, "cannot save preferences");
        }
    }

    fn navigate(&mut self, tab: Tab) -> Task<Message> {
        self.tab = tab;
        match tab {
            Tab::Chat => {
                self.unread_chat = 0;
                Task::none()
            }
            Tab::Manage => self.perform_all(admin::State::refresh()),
            Tab::Settings => {
                self.settings.sync(self.snapshot.as_ref());
                Task::none()
            }
            Tab::Members | Tab::Play => Task::none(),
        }
    }

    fn confirm_dialog(&mut self) -> Task<Message> {
        match self.dialog.take() {
            Some(Dialog::LeaveNetwork) => self.send(RequestKind::Leave, Purpose::Leave),
            Some(Dialog::RemoveMember { node_id, name }) => self.send(
                RequestKind::Admin {
                    request: AdminCommand::RemoveMember { node_id },
                },
                Purpose::RemoveMember(name),
            ),
            Some(Dialog::MoveServer { endpoints }) => self.send(
                RequestKind::Admin {
                    request: AdminCommand::PublishMove { endpoints },
                },
                Purpose::PublishMove,
            ),
            None => Task::none(),
        }
    }

    // ----- requests and responses --------------------------------------

    fn send(&mut self, command: RequestKind, purpose: Purpose) -> Task<Message> {
        let Some(handle) = &self.handle else {
            return self.show_toast(toast::Kind::Err, Key::ServiceLost);
        };
        let request = self.pending.issue(command, purpose);
        if handle.send(request) {
            Task::none()
        } else {
            self.handle = None;
            self.pending.drain();
            self.show_toast(toast::Kind::Err, Key::ServiceLost)
        }
    }

    fn on_ipc(&mut self, event: ipc::Event) -> Task<Message> {
        match event {
            ipc::Event::Connected(handle) => {
                self.handle = Some(handle);
                self.link = Link::Up;
                Task::none()
            }
            ipc::Event::Disconnected(issue) => {
                self.handle = None;
                self.pending.drain();
                self.dialog = None;
                self.link = Link::Down(issue);
                Task::none()
            }
            ipc::Event::Message(message) => self.on_service_message(message),
        }
    }

    fn on_service_message(&mut self, message: ServiceMessage) -> Task<Message> {
        match message {
            // The greeting is consumed while connecting.
            ServiceMessage::Hello { .. } => Task::none(),
            ServiceMessage::Response { id, response } => self.on_response(id, response),
            ServiceMessage::Event(ServiceEvent::State(snapshot)) => self.apply_snapshot(*snapshot),
            ServiceMessage::Event(ServiceEvent::Chat(message)) => {
                self.on_chat(message);
                Task::none()
            }
        }
    }

    fn on_response(&mut self, id: u64, response: Response) -> Task<Message> {
        let purpose = self.pending.resolve(id);
        match response {
            Response::State(snapshot) => self.apply_snapshot(*snapshot),
            Response::Ok => self.on_ok(purpose),
            Response::Invite { id, code, expires_at } => {
                if let Some(Purpose::CreateInvite(label)) = purpose {
                    self.admin.invite_created(id, label, code, expires_at);
                }
                Task::none()
            }
            Response::Invites { invites } => self.set_invites(invites),
            Response::Stats(stats) => self.set_stats(stats),
            Response::Update { update } => self.on_update_checked(purpose.as_ref(), update.as_ref()),
            Response::Error(failure) => self.on_failure(purpose.as_ref(), &failure),
        }
    }

    fn set_invites(&mut self, invites: Vec<InviteInfo>) -> Task<Message> {
        self.admin.set_invites(invites);
        Task::none()
    }

    fn set_stats(&mut self, stats: ServerStats) -> Task<Message> {
        self.admin.set_stats(stats);
        Task::none()
    }

    fn on_update_checked(&mut self, purpose: Option<&Purpose>, update: Option<&UpdateInfo>) -> Task<Message> {
        if purpose != Some(&Purpose::CheckUpdate) {
            return Task::none();
        }
        match update {
            None => self.show_toast(toast::Kind::Ok, Key::UpdatesUpToDate),
            Some(update) => {
                let text = self.lang.tf(Key::UpdatesFound, &[("version", &update.version)]);
                self.show_text_toast(toast::Kind::Ok, text)
            }
        }
    }

    fn on_ok(&mut self, purpose: Option<Purpose>) -> Task<Message> {
        match purpose {
            Some(Purpose::ApplyUpdate) => self.show_toast(toast::Kind::Ok, Key::UpdateStarting),
            Some(Purpose::SetName) => self.show_toast(toast::Kind::Ok, Key::SettingsNameSaved),
            Some(Purpose::RenameNetwork) => self.show_toast(toast::Kind::Ok, Key::NetworkRenamed),
            Some(Purpose::Repair) => self.show_toast(toast::Kind::Ok, Key::RepairDone),
            Some(Purpose::RemoveMember(name)) => {
                let text = self.lang.tf(Key::MemberRemoved, &[("name", &name)]);
                self.show_text_toast(toast::Kind::Ok, text)
            }
            Some(Purpose::PublishMove) => {
                self.admin.move_published();
                self.show_toast(toast::Kind::Ok, Key::MoveDone)
            }
            Some(Purpose::RevokeInvite) => {
                self.send(admin_command(AdminCommand::ListInvites), Purpose::ListInvites)
            }
            _ => Task::none(),
        }
    }

    fn on_failure(&mut self, purpose: Option<&Purpose>, failure: &Failure) -> Task<Message> {
        tracing::warn!(code = ?failure.code, detail = %failure.detail, ?purpose, "request failed");
        if purpose == Some(&Purpose::Join) {
            self.onboarding.join_failed(failure.code);
            return Task::none();
        }
        let text = self.lang.failure(failure.code).to_owned();
        self.show_text_toast(toast::Kind::Err, text)
    }

    // ----- state from the service --------------------------------------

    fn apply_snapshot(&mut self, snapshot: Snapshot) -> Task<Message> {
        let previous = self.snapshot.take();
        let first = previous.is_none();
        if previous.as_ref().map(|old| old.problem) != Some(snapshot.problem) {
            self.dismissed_problem = None;
        }

        let was_joining = previous
            .as_ref()
            .is_some_and(|old| matches!(old.status, Status::NotJoined | Status::Joining));
        let is_joined = !matches!(
            snapshot.status,
            Status::NotJoined | Status::Joining | Status::Removed
        );
        if was_joining && is_joined {
            self.onboarding.joined();
        }
        if snapshot.status == Status::NotJoined {
            self.forget_network();
        }

        self.snapshot = Some(snapshot);
        if self.tab != Tab::Settings {
            self.settings.sync(self.snapshot.as_ref());
        }
        if first {
            self.clear_stale_room()
        } else {
            Task::none()
        }
    }

    /// Resets everything that belongs to a network the device just left.
    fn forget_network(&mut self) {
        self.tab = Tab::default();
        self.home = home::State::default();
        self.chat = chat::State::default();
        self.admin = admin::State::default();
        self.unread_chat = 0;
    }

    fn on_chat(&mut self, message: ChatMessage) {
        let Some(snapshot) = &mut self.snapshot else {
            return;
        };
        if snapshot.chat.iter().any(|m| m.id == message.id) {
            return;
        }
        let mine = snapshot.me.as_ref().is_some_and(|me| me.node_id == message.from);
        snapshot.chat.push(message);
        if !mine && self.current_tab() != Tab::Chat {
            self.unread_chat = self.unread_chat.saturating_add(1);
        }
    }

    // ----- toasts --------------------------------------------------------

    fn show_toast(&mut self, kind: toast::Kind, key: Key) -> Task<Message> {
        let text = self.lang.t(key).to_owned();
        self.show_text_toast(kind, text)
    }

    fn show_text_toast(&mut self, kind: toast::Kind, text: String) -> Task<Message> {
        self.toast_seq += 1;
        let id = self.toast_seq;
        self.toast = Some(Toast { id, kind, text });
        Task::perform(tokio::time::sleep(TOAST_DURATION), move |()| {
            Message::ToastExpired(id)
        })
    }

    // ----- view ----------------------------------------------------------

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            lang: self.lang,
            seconds: self.clock.seconds(),
            advanced: self.prefs.advanced,
            pending: &self.pending,
        }
    }

    pub(crate) fn view(&self) -> Element<'_, Message> {
        let toast = self
            .toast
            .as_ref()
            .map(|toast| toast::toast(toast.kind, toast.text.clone()));
        let base = match (self.route(), &self.snapshot) {
            // The toast floats above the page but below the toolbar.
            (Route::Main, Some(snapshot)) => self.main_view(&self.ctx(), snapshot, toast),
            _ => toast_layer(self.standalone_screen(), toast),
        };
        modal(base, self.dialog_view(), Some(Message::CloseDialog))
    }

    /// The screens that fill the whole window.
    fn standalone_screen(&self) -> Element<'_, Message> {
        let ctx = self.ctx();
        match (self.route(), &self.snapshot) {
            (Route::Unavailable(issue), _) => screen::unavailable::view(&ctx, issue),
            (Route::Onboarding, Some(snapshot)) => {
                let joining = snapshot.status == Status::Joining || self.pending.any(|p| *p == Purpose::Join);
                onboarding::view(&self.onboarding, &ctx, joining).map(Message::Onboarding)
            }
            (Route::Removed, _) => {
                let leaving = ctx.loading(|p| *p == Purpose::Leave);
                screen::removed::view(&ctx, leaving, Message::LeaveRemoved)
            }
            _ => screen::loading::view(&ctx),
        }
    }

    fn main_view<'a>(
        &'a self,
        ctx: &Ctx<'_>,
        snapshot: &'a Snapshot,
        toast: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let tab = self.current_tab();
        let page: Element<'a, Message> = match tab {
            Tab::Members => home::view(&self.home, ctx, snapshot).map(Message::Home),
            Tab::Play => play::view(&self.play, ctx, snapshot, self.play_setup()).map(Message::Play),
            Tab::Chat => chat::view(&self.chat, ctx, snapshot).map(Message::Chat),
            Tab::Manage => admin::view(&self.admin, ctx, snapshot).map(Message::Admin),
            Tab::Settings => settings::view(
                &self.settings,
                ctx,
                snapshot,
                &self.play,
                self.prefs.games_dir.as_deref(),
            )
            .map(Message::Settings),
        };
        let problem = snapshot
            .problem
            .filter(|code| self.dismissed_problem != Some(*code))
            .map(|code| screen::shell::problem(ctx, code, Message::DismissProblem));
        let update = snapshot
            .update
            .as_ref()
            .filter(|update| update.ready && self.dismissed_update.as_ref() != Some(&update.version))
            .map(|update| {
                let installing = self.pending.any(|p| *p == Purpose::ApplyUpdate);
                screen::shell::update_ready(
                    ctx,
                    update,
                    installing,
                    Message::InstallUpdate,
                    Message::DismissUpdate,
                )
            });
        let notices: Vec<Element<'a, Message>> = [problem, update].into_iter().flatten().collect();
        let notices = (!notices.is_empty()).then(|| column(notices).spacing(SPACE_SM).into());
        let toolbar = screen::shell::toolbar(ctx, tab, self.is_owner(), self.unread_chat, Message::Navigate);

        screen::shell::frame(
            screen::shell::header(ctx, snapshot),
            notices,
            toast_layer(page, toast),
            toolbar,
        )
    }

    fn dialog_view(&self) -> Option<Element<'_, Message>> {
        let lang = self.lang;
        let dialog = self.dialog.as_ref()?;
        let (title, text, confirm_label) = match dialog {
            Dialog::LeaveNetwork => {
                let network = self
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.network_name.as_deref())
                    .unwrap_or("Overlan");
                (
                    lang.t(Key::LeaveConfirmTitle).to_owned(),
                    lang.tf(Key::LeaveConfirmText, &[("network", network)]),
                    Key::LeaveConfirm,
                )
            }
            Dialog::RemoveMember { name, .. } => (
                lang.tf(Key::RemoveTitle, &[("name", name)]),
                lang.t(Key::RemoveText).to_owned(),
                Key::RemoveConfirm,
            ),
            Dialog::MoveServer { endpoints } => {
                let list = endpoints
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    lang.t(Key::MoveConfirmTitle).to_owned(),
                    lang.tf(Key::MoveConfirmText, &[("address", &list)]),
                    Key::MoveConfirm,
                )
            }
        };
        Some(confirm(
            &title,
            &text,
            lang.t(Key::Cancel),
            lang.t(confirm_label),
            true,
            Message::CloseDialog,
            Message::ConfirmDialog,
        ))
    }
}

fn admin_command(request: AdminCommand) -> RequestKind {
    RequestKind::Admin { request }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_follows_the_link_before_the_status() {
        let down = Link::Down(LinkIssue::NotRunning);
        assert_eq!(
            route(down, Some(Status::Connected)),
            Route::Unavailable(LinkIssue::NotRunning)
        );
        assert_eq!(route(down, None), Route::Unavailable(LinkIssue::NotRunning));
        assert_eq!(route(Link::Starting, None), Route::Loading);
        assert_eq!(route(Link::Up, None), Route::Loading);
    }

    #[test]
    fn route_follows_the_status_when_the_service_is_up() {
        let up = |status| route(Link::Up, Some(status));
        assert_eq!(up(Status::NotJoined), Route::Onboarding);
        assert_eq!(up(Status::Joining), Route::Onboarding);
        assert_eq!(up(Status::Removed), Route::Removed);
        for status in [Status::Connected, Status::Connecting, Status::Disconnected] {
            assert_eq!(up(status), Route::Main);
        }
    }
}
