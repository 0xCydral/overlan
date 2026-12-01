//! Overlan Play from the application: picking the games folder, scanning
//! it, installing consoles, starting the player and joining friends' games.
//!
//! Slow work (dialogs, scans, downloads, looking into a game room) runs off
//! the UI thread and comes back as a [`Message`].

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Child;

use iced::Task;
use overlan_ipc::{Hosting, RequestKind};
use overlan_lobby::Refusal;
use overlan_ui::widget::toast;

use super::{App, Message};
use crate::action::Purpose;
use crate::i18n::Key;
use crate::play::bios::{self, BiosError};
use crate::play::catalog::Console;
use crate::play::components::{self, InstallError};
use crate::play::covers;
use crate::play::launch::{self, Stopped, Way};
use crate::play::library::{self, Game};
use crate::screen::play::{self as screen, Event, Request};
use crate::validate::MAX_GAME_CHARS;

/// The game Overlan Play (or Ryubing, for the Switch) is running.
#[derive(Debug)]
pub(crate) struct Running {
    child: Child,
    pub(crate) title: String,
    /// Its room is announced to the network.
    pub(crate) hosting: bool,
    /// What this device announced before (restored afterwards).
    previous: Option<Hosting>,
    /// The user closed it from the app.
    stopped: bool,
}

impl Running {
    /// A game played without a room of Overlan's.
    pub(super) const fn new(child: Child, title: String) -> Self {
        Self {
            child,
            title,
            hosting: false,
            previous: None,
            stopped: false,
        }
    }
}

/// What joining a friend's room leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Joinable {
    /// Play the local copy of the game.
    Play(Game),
    /// Watch the shared screen (no copy needed); the game's title.
    Watch(String),
}

/// Why joining a friend's game did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JoinError {
    Gone,
    Full,
    /// The game has started: nobody can join it any more.
    Started,
    Version,
    NoCopy(String),
}

impl App {
    /// Scans the games folder at start-up and notes the installed consoles.
    pub(super) fn start_play(&mut self) -> Task<Message> {
        if let Some(data) = &self.play_data {
            self.play.installed = Console::ALL
                .into_iter()
                .filter(|&c| components::is_installed(data, c))
                .collect();
            self.play.bios = Console::ALL
                .into_iter()
                .filter(|&c| c.bios_dir().is_some() && bios::is_ready(data, c))
                .map(|c| (c, bios::describe(data, c).unwrap_or_default()))
                .collect();
        }
        self.load_switch();
        self.scan_games()
    }

    pub(super) fn play_request(&mut self, request: Request) -> Task<Message> {
        match request {
            Request::PickFolder => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .pick_folder()
                        .await
                        .map(|folder| folder.path().to_path_buf())
                },
                Message::FolderPicked,
            ),
            Request::Rescan => self.scan_games(),
            Request::Install(console) => self.install(console),
            Request::PickBios(console) => self.pick_bios(console),
            Request::SetUpSwitch => self.set_up_switch(None, None),
            Request::Remove(console) => {
                if let Some(data) = &self.play_data
                    && let Err(error) = components::remove(data, console)
                {
                    tracing::warn!(%error, "cannot remove the component");
                }
                self.play.update(screen::Msg::Event(Event::Removed(console)));
                Task::none()
            }
            Request::Start(game, way) => self.start_game(&game, way),
            Request::Join { address } => self.join(address),
            Request::Stop => {
                if let Some(running) = &mut self.running {
                    running.stopped = true;
                    let _ = running.child.kill();
                }
                Task::none()
            }
            Request::Reveal(path) => {
                reveal(&path);
                Task::none()
            }
            Request::FinishSetup => {
                self.prefs.play_picked = true;
                self.save_prefs();
                Task::none()
            }
        }
    }

    pub(super) fn folder_picked(&mut self, folder: Option<PathBuf>) -> Task<Message> {
        let Some(folder) = screen::remembered(folder) else {
            return Task::none();
        };
        self.prefs.games_dir = Some(folder);
        self.save_prefs();
        self.scan_games()
    }

    fn scan_games(&mut self) -> Task<Message> {
        let Some(folder) = self.prefs.games_dir.clone() else {
            return Task::none();
        };
        self.play.update(screen::Msg::Event(Event::Scanning));
        Task::perform(blocking(move || library::scan(&folder)), |games| {
            Message::LibraryScanned(games.unwrap_or_default())
        })
    }

    /// Shows the scanned library and its covers.
    pub(super) fn library_scanned(&mut self, games: Vec<Game>) -> Task<Message> {
        self.play.update(screen::Msg::Event(Event::Scanned(games)));
        self.load_covers()
    }

    /// Shows the covers already fetched and fetches the missing ones, when
    /// the user allows it.
    pub(super) fn load_covers(&mut self) -> Task<Message> {
        let Some(data) = self.play_data.clone() else {
            return Task::none();
        };
        if !self.prefs.covers {
            self.play.covers.clear();
            return Task::none();
        }
        let mut tasks = Vec::new();
        for game in &self.play.games {
            if self.play.covers.contains_key(&game.path) {
                continue;
            }
            if let Some(cover) = covers::cached(&data, game) {
                self.play.covers.insert(game.path.clone(), cover);
            } else if covers::wanted(&data, game) {
                let data = data.clone();
                let game = game.clone();
                let path = game.path.clone();
                tasks.push(Task::perform(
                    blocking(move || covers::fetch(&data, &game)),
                    move |result| {
                        let cover = match result {
                            Some(Ok(cover)) => Some(cover),
                            Some(Err(covers::CoverError::Failed(error))) => {
                                tracing::debug!(%error, "cannot fetch a cover");
                                None
                            }
                            Some(Err(covers::CoverError::Missing)) | None => None,
                        };
                        Message::CoverFetched(path.clone(), cover)
                    },
                ));
            }
        }
        Task::batch(tasks)
    }

    fn install(&mut self, console: Console) -> Task<Message> {
        let Some(data) = self.play_data.clone() else {
            return self.show_toast(toast::Kind::Err, Key::PlayInstallFailedDisk);
        };
        if self.play.installing.contains(&console) {
            return Task::none();
        }
        self.play.update(screen::Msg::Event(Event::Installing(console)));
        Task::perform(
            blocking(move || components::install(&data, console)),
            move |result| Message::PlayInstalled(console, result.unwrap_or(Err(InstallError::Disk))),
        )
    }

    pub(super) fn installed(&mut self, console: Console, result: Result<(), InstallError>) -> Task<Message> {
        self.play
            .update(screen::Msg::Event(Event::Installed(console, result)));
        match result {
            Ok(()) => {
                if let Some((game, address)) = self.pending_join.take_if(|(game, _)| game.console == console)
                {
                    return self.start_game(&game, Way::Join(address));
                }
                let text = self.lang.tf(Key::PlayInstalled, &[("console", console.name())]);
                self.show_text_toast(toast::Kind::Ok, text)
            }
            Err(error) => {
                self.pending_join = None;
                let key = match error {
                    InstallError::Network => Key::PlayInstallFailedNetwork,
                    InstallError::Damaged => Key::PlayInstallFailedDamaged,
                    InstallError::Disk => Key::PlayInstallFailedDisk,
                };
                self.show_toast(toast::Kind::Err, key)
            }
        }
    }

    /// Asks for the console's BIOS file and adds it.
    fn pick_bios(&mut self, console: Console) -> Task<Message> {
        let Some(data) = self.play_data.clone() else {
            return self.show_toast(toast::Kind::Err, Key::PlayInstallFailedDisk);
        };
        let title = self.lang.tf(Key::BiosPickTitle, &[("console", console.name())]);
        Task::perform(
            async move {
                let file = rfd::AsyncFileDialog::new()
                    .set_title(title)
                    // Windows matches any case; GTK only the one listed.
                    .add_filter(
                        "BIOS",
                        if cfg!(windows) {
                            &["bin", "zip"]
                        } else {
                            &["bin", "BIN", "zip", "ZIP"]
                        },
                    )
                    .pick_file()
                    .await?;
                let source = file.path().to_path_buf();
                let added = blocking(move || {
                    bios::import(&data, console, &source)
                        .map(|_| bios::describe(&data, console).unwrap_or_default())
                })
                .await;
                Some(added.unwrap_or(Err(BiosError::Disk)))
            },
            move |result| Message::BiosAdded(console, result),
        )
    }

    pub(super) fn bios_added(
        &mut self,
        console: Console,
        result: Option<Result<String, BiosError>>,
    ) -> Task<Message> {
        match result {
            None => Task::none(),
            Some(Ok(label)) => {
                self.play
                    .update(screen::Msg::Event(Event::BiosAdded(console, label)));
                let text = self.lang.tf(Key::BiosAdded, &[("console", console.name())]);
                self.show_text_toast(toast::Kind::Ok, text)
            }
            Some(Err(BiosError::NotBios)) => {
                let text = self.lang.tf(Key::BiosNotBios, &[("console", console.name())]);
                self.show_text_toast(toast::Kind::Err, text)
            }
            Some(Err(BiosError::Disk)) => self.show_toast(toast::Kind::Err, Key::PlayInstallFailedDisk),
        }
    }

    fn join(&mut self, address: IpAddr) -> Task<Message> {
        if self.prefs.games_dir.is_none() {
            return self.show_toast(toast::Kind::Err, Key::PlayJoinNoFolder);
        }
        self.play
            .update(screen::Msg::Event(Event::Joining(Some(address))));
        let games = self.play.games.clone();
        let data = self.play_data.clone().unwrap_or_default();
        Task::perform(
            blocking(move || find_game(address, &games, &data)),
            move |result| Message::JoinResolved(address, result.unwrap_or(Err(JoinError::Gone))),
        )
    }

    pub(super) fn join_resolved(
        &mut self,
        address: IpAddr,
        result: Result<Joinable, JoinError>,
    ) -> Task<Message> {
        self.play.update(screen::Msg::Event(Event::Joining(None)));
        let game = match result {
            Ok(Joinable::Play(game)) => game,
            Ok(Joinable::Watch(title)) => return self.start_watching(address, title),
            Err(JoinError::NoCopy(title)) => {
                let text = self.lang.tf(Key::PlayJoinNoCopy, &[("game", &title)]);
                return self.show_text_toast(toast::Kind::Err, text);
            }
            Err(error) => {
                let key = match error {
                    JoinError::Full => Key::PlayJoinFull,
                    JoinError::Started => Key::PlayJoinStarted,
                    JoinError::Version => Key::PlayJoinVersion,
                    JoinError::Gone | JoinError::NoCopy(_) => Key::PlayJoinGone,
                };
                return self.show_toast(toast::Kind::Err, key);
            }
        };
        let way = Way::Join(address);
        if self.play.installed.contains(&game.console) || launch::uses_builtin(&game, way) {
            return self.start_game(&game, way);
        }
        // Install the console first, then join (one press for the user).
        let console = game.console;
        self.pending_join = Some((game, address));
        self.install(console)
    }

    fn start_game(&mut self, game: &Game, way: Way) -> Task<Message> {
        if self.running.is_some() {
            return self.show_toast(toast::Kind::Err, Key::PlayBusy);
        }
        // Switch games open in Ryubing, which finds the other players
        // itself: every way to start is the same.
        if game.console == Console::Switch && game.archive.is_none() {
            return self.start_switch(game);
        }
        let (Some(player), Some(data)) = (launch::player(), self.play_data.clone()) else {
            return self.show_toast(toast::Kind::Err, Key::PlayMissingPlayer);
        };
        if !bios::is_ready(&data, game.console) {
            return self.show_toast(toast::Kind::Err, Key::BiosMissing);
        }
        // A game in an archive starts from its unpacked copy.
        let unpacked;
        let game = match game.playable(&data) {
            Some(path) if game.archive.is_some() => {
                unpacked = Game {
                    path,
                    archive: None,
                    ..game.clone()
                };
                &unpacked
            }
            Some(_) => game,
            None => return self.unpack(game, way, data),
        };
        if game.console == Console::Switch {
            return self.start_switch(game);
        }
        let me = self.player_name();
        let child = match launch::start(&player, &data, game, way, launch::Player { name: &me }) {
            Ok(child) => child,
            Err(error) => {
                tracing::warn!(%error, "cannot start Overlan Play");
                return self.show_toast(toast::Kind::Err, Key::PlayStartFailed);
            }
        };
        let hosting = matches!(way, Way::Host | Way::Share);
        let previous = self
            .snapshot
            .as_ref()
            .and_then(|s| s.hosting.clone())
            .filter(|h| h.port != Some(overlan_lobby::ROOM_PORT));
        self.running = Some(Running {
            child,
            title: game.title.clone(),
            hosting,
            previous,
            stopped: false,
        });
        if hosting {
            let room = Hosting {
                game: game.title.chars().take(MAX_GAME_CHARS).collect(),
                port: Some(overlan_lobby::ROOM_PORT),
            };
            return self.send(
                RequestKind::SetHosting { hosting: Some(room) },
                Purpose::SetHosting,
            );
        }
        Task::none()
    }

    fn start_watching(&mut self, address: IpAddr, title: String) -> Task<Message> {
        if self.running.is_some() {
            return self.show_toast(toast::Kind::Err, Key::PlayBusy);
        }
        let (Some(player), Some(data)) = (launch::player(), self.play_data.clone()) else {
            return self.show_toast(toast::Kind::Err, Key::PlayMissingPlayer);
        };
        let me = self.player_name();
        match launch::watch(&player, &data, address, &title, launch::Player { name: &me }) {
            Ok(child) => {
                self.running = Some(Running::new(child, title));
                Task::none()
            }
            Err(error) => {
                tracing::warn!(%error, "cannot start Overlan Play");
                self.show_toast(toast::Kind::Err, Key::PlayStartFailed)
            }
        }
    }

    /// Notices when the game has closed.
    pub(super) fn play_tick(&mut self) -> Task<Message> {
        let Some(running) = &mut self.running else {
            return Task::none();
        };
        let stopped = match running.child.try_wait() {
            Ok(None) => return Task::none(),
            Ok(Some(_)) if running.stopped => Stopped::Done,
            Ok(Some(status)) => Stopped::from_code(status.code()),
            Err(_) => Stopped::Done,
        };
        let Some(running) = self.running.take() else {
            return Task::none();
        };
        tracing::info!(game = %running.title, ?stopped, "Overlan Play closed");
        let mut tasks = Vec::new();
        if running.hosting {
            tasks.push(self.send(
                RequestKind::SetHosting {
                    hosting: running.previous,
                },
                Purpose::SetHosting,
            ));
        }
        let problem = match stopped {
            Stopped::Done => None,
            Stopped::Full => Some(Key::PlayJoinFull),
            Stopped::Started => Some(Key::PlayJoinStarted),
            Stopped::Version | Stopped::DifferentCore => Some(Key::PlayJoinVersion),
            Stopped::DifferentGame => Some(Key::PlayJoinDifferent),
            Stopped::Unreachable => Some(Key::PlayJoinGone),
            Stopped::Failed => Some(Key::PlayCrashed),
        };
        if let Some(key) = problem {
            tasks.push(self.show_toast(toast::Kind::Err, key));
        }
        Task::batch(tasks)
    }

    /// A room announced by an earlier run of the app whose game is gone.
    pub(super) fn clear_stale_room(&mut self) -> Task<Message> {
        let stale = self.running.is_none()
            && self
                .snapshot
                .as_ref()
                .and_then(|s| s.hosting.as_ref())
                .is_some_and(|h| h.port == Some(overlan_lobby::ROOM_PORT));
        if stale {
            self.send(RequestKind::SetHosting { hosting: None }, Purpose::SetHosting)
        } else {
            Task::none()
        }
    }

    /// Unpacks an archived game (once), then starts it.
    fn unpack(&mut self, game: &Game, way: Way, data: PathBuf) -> Task<Message> {
        if self.unpacking {
            return self.show_toast(toast::Kind::Info, Key::PlayUnpacking);
        }
        self.unpacking = true;
        let text = self.lang.tf(Key::PlayUnpackingGame, &[("game", &game.title)]);
        let toast = self.show_text_toast(toast::Kind::Info, text);
        let game = game.clone();
        let work = {
            let game = game.clone();
            move || match &game.archive {
                Some(inside) => {
                    crate::play::archive::unpack(&data, &game.path, inside).map_err(|e| e.to_string())
                }
                None => Ok(game.path.clone()),
            }
        };
        let unpack = Task::perform(blocking(work), move |result| {
            Message::GameUnpacked(
                Box::new(game.clone()),
                way,
                result.unwrap_or_else(|| Err("stopped".to_owned())),
            )
        });
        Task::batch([toast, unpack])
    }

    pub(super) fn game_unpacked(
        &mut self,
        game: Game,
        way: Way,
        result: Result<PathBuf, String>,
    ) -> Task<Message> {
        self.unpacking = false;
        match result {
            Ok(path) => {
                let game = Game {
                    path,
                    archive: None,
                    ..game
                };
                self.start_game(&game, way)
            }
            Err(error) => {
                tracing::warn!(%error, "cannot unpack the game");
                self.show_toast(toast::Kind::Err, Key::PlayUnpackFailed)
            }
        }
    }

    /// This user's name in the network, shown to the other players.
    pub(super) fn player_name(&self) -> String {
        self.snapshot
            .as_ref()
            .and_then(|s| s.me.as_ref())
            .map(|me| me.name.clone())
            .unwrap_or_default()
    }

    pub(super) fn play_setup(&self) -> screen::Setup<'_> {
        screen::Setup {
            folder: self.prefs.games_dir.as_deref(),
            picked: self.prefs.play_picked,
            running: self.running.as_ref().map(|r| (r.title.as_str(), r.hosting)),
            unpacking: self.unpacking,
            preparing: self.preparing,
        }
    }
}

/// Shows `path` in the system's file manager.
fn reveal(path: &Path) {
    #[cfg(windows)]
    let result = {
        let mut select = std::ffi::OsString::from("/select,");
        select.push(path.as_os_str());
        std::process::Command::new("explorer").arg(select).spawn()
    };
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn();
    if let Err(error) = result {
        tracing::warn!(%error, "cannot open the file manager");
    }
}

/// Looks into the member's room and finds the local copy of its game.
fn find_game(address: IpAddr, games: &[Game], data: &Path) -> Result<Joinable, JoinError> {
    let offer = overlan_lobby::query(overlan_lobby::room_address(address)).map_err(|error| match error {
        overlan_lobby::Error::Refused(Refusal::Version) => JoinError::Version,
        overlan_lobby::Error::Refused(Refusal::Full) => JoinError::Full,
        overlan_lobby::Error::Refused(Refusal::Started) => JoinError::Started,
        _ => JoinError::Gone,
    })?;
    if offer.version != overlan_lobby::VERSION {
        return Err(JoinError::Version);
    }
    if offer.started {
        return Err(JoinError::Started);
    }
    if !offer.open {
        return Err(JoinError::Full);
    }
    if !offer.mode.needs_game() {
        return Ok(Joinable::Watch(offer.title));
    }
    let console = offer.console.as_deref().and_then(Console::from_id);
    library::find_copy(games, console, offer.size, &offer.game, data)
        .cloned()
        .map(Joinable::Play)
        .ok_or(JoinError::NoCopy(offer.title))
}

/// Runs `work` on the blocking thread pool.
pub(super) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::Ipv4Addr;

    use overlan_lobby::{Mode, Room, Table};

    use super::*;

    #[test]
    fn joining_finds_the_local_copy_of_the_offered_game() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("overlan-join-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("Kart.sfc"), b"kart")?;
        std::fs::write(dir.join("Other.sfc"), b"else")?;
        let games = library::scan(&dir);
        let table = Table {
            title: "Super Mario Kart".into(),
            console: Some("snes".into()),
            game: overlan_lobby::fingerprint(&dir.join("Kart.sfc"))?,
            size: 4,
            core: "core".into(),
            mode: Mode::Rollback,
            udp_port: 7310,
            delay: 2,
            options: BTreeMap::new(),
            seats: 1,
            host_name: "Jean".into(),
        };
        let room = Room::open(overlan_lobby::ROOM_PORT, table)?;
        let local = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let found = find_game(local, &games, &dir);
        assert!(matches!(found, Ok(Joinable::Play(g)) if g.title == "Kart"));
        assert_eq!(
            find_game(local, &games[..0], &dir),
            Err(JoinError::NoCopy("Super Mario Kart".into()))
        );
        drop(room);
        std::fs::remove_dir_all(&dir)
    }
}
