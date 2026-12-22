//! Automatic updates.
//!
//! One task owns everything slow and blocking about updating (HTTPS,
//! hashing, the updates folder) so the service actor never waits on it. It
//! talks to the actor through [`Command`]s and [`Event`]s:
//!
//! - it checks the published manifest shortly after start, then every few
//!   hours, and whenever the GUI asks;
//! - a newer, correctly signed release is downloaded and verified against
//!   the signed size and SHA-256;
//! - the actor decides *when* to apply (see [`overlan_update::policy`]);
//!   this task re-verifies the installer and starts it.
//!
//! The network and the operating system sit behind [`Source`] and
//! [`Launcher`], so the whole flow is tested without either.

mod files;
mod system;

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use overlan_ipc::UpdateInfo;
use overlan_update::policy::Attempt;
use overlan_update::{Error, SignedManifest, UpdateChannel, VerifiedManifest, Version};
use tokio::sync::mpsc;
use tokio::task::spawn_blocking;
use tracing::{debug, info, warn};

use self::files::Files;
use crate::runtime::ClientId;

/// Where the answer to a GUI request goes.
pub type Reply = (ClientId, u64);

/// Where the manifest and the installer come from.
pub trait Source: fmt::Debug + Send + Sync + 'static {
    /// Fetches the latest manifest. [`Error::NotFound`] means nothing is
    /// published yet.
    ///
    /// # Errors
    ///
    /// The manifest could not be fetched or parsed.
    fn manifest(&self, channel: UpdateChannel) -> Result<SignedManifest, Error>;

    /// Streams the installer into `out`, checking it against `manifest`.
    ///
    /// # Errors
    ///
    /// The transfer failed or the bytes are not the signed installer.
    fn download(&self, manifest: &VerifiedManifest, out: &mut dyn Write) -> Result<(), Error>;
}

impl Source for overlan_update::Client {
    fn manifest(&self, channel: UpdateChannel) -> Result<SignedManifest, Error> {
        self.fetch_manifest(channel.manifest_url())
    }

    fn download(&self, manifest: &VerifiedManifest, mut out: &mut dyn Write) -> Result<(), Error> {
        overlan_update::Client::download(self, manifest, &mut out)
    }
}

/// What starts the installer and the app.
pub trait Launcher: fmt::Debug + Send + Sync + 'static {
    /// Starts the installer quietly and detached: it replaces this very
    /// service, so it must outlive it.
    ///
    /// # Errors
    ///
    /// The process could not be started.
    fn launch_installer(&self, installer: &Path) -> io::Result<()>;

    /// Opens the app for the user at the console, if there is one.
    ///
    /// # Errors
    ///
    /// Nobody is logged in, or the process could not be started.
    fn open_app(&self) -> io::Result<()>;
}

/// Everything the updater needs from its surroundings.
#[derive(Debug, Clone)]
pub struct UpdateSetup {
    /// The version this service is.
    pub current: Version,
    /// The key manifests must be signed with.
    pub public_key: [u8; 32],
    /// Where releases come from.
    pub source: Arc<dyn Source>,
    /// How installers and the app are started.
    pub launcher: Arc<dyn Launcher>,
    /// Delay before the first check after the service starts.
    pub first_check: Duration,
    /// Time between checks.
    pub check_every: Duration,
    /// Time before trying again after a failed check.
    pub retry_after: Duration,
    /// How long after start the app is reopened following an update, so the
    /// IPC endpoint is up by then.
    pub reopen_delay: Duration,
    /// How long an installer may take to stop this service. Still running
    /// after that, the service takes the installer for failed.
    pub installer_limit: Duration,
}

impl UpdateSetup {
    /// The real thing: GitHub releases, the embedded key, this PC. `None`
    /// where updating by installer is not supported (everything but
    /// Windows).
    #[must_use]
    pub fn production() -> Option<Self> {
        system::production()
    }
}

/// What the updater tells the service.
#[derive(Debug)]
pub(crate) enum Event {
    /// What is on offer changed.
    Status(Status),
    /// Selection is durable; no previous offer survives a successful switch.
    Selected {
        reply_to: Reply,
        result: Result<UpdateChannel, String>,
    },
    /// A check asked for by a GUI finished (its manifest was read; the
    /// download may still run).
    Checked {
        reply_to: Reply,
        result: Result<Option<UpdateInfo>, String>,
    },
    /// An apply asked for by a GUI, or by the service itself, finished.
    Applied {
        reply_to: Option<Reply>,
        result: Result<(), ApplyFailure>,
    },
}

/// The offer and what the service needs to decide about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    /// The newer release, if any.
    pub(crate) update: Option<UpdateInfo>,
    /// A verified installer was already on disk when the service started.
    pub(crate) found_at_startup: bool,
    /// How many times this release was launched already.
    pub(crate) attempts: u32,
}

/// Why an update was not started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApplyFailure {
    /// Nothing verified is ready.
    NothingReady,
    /// The installer is gone, changed or would not start.
    Failed(String),
}

#[derive(Debug)]
enum Command {
    Select {
        channel: UpdateChannel,
        reply_to: Reply,
    },
    Check {
        reply_to: Option<Reply>,
    },
    Apply {
        expected: (UpdateChannel, String),
        reply_to: Option<Reply>,
        reopen_app: bool,
    },
    InstallerFailed {
        reopen_app: bool,
    },
}

/// Talks to the updater task.
#[derive(Debug, Clone)]
pub(crate) struct Handle {
    commands: mpsc::Sender<Command>,
    pub(crate) channel: UpdateChannel,
}

impl Handle {
    pub(crate) fn select(&self, channel: UpdateChannel, reply_to: Reply) -> bool {
        self.commands
            .try_send(Command::Select { channel, reply_to })
            .is_ok()
    }

    /// Asks for a check now. `false` when the task is not running.
    pub(crate) fn check(&self, reply_to: Option<Reply>) -> bool {
        self.commands.try_send(Command::Check { reply_to }).is_ok()
    }

    /// Asks to start the installer. `reopen_app`: a GUI is open, so the
    /// new service should open it again once it is up.
    pub(crate) fn apply(&self, reply_to: Option<Reply>, reopen_app: bool, version: &str) -> bool {
        self.commands
            .try_send(Command::Apply {
                reply_to,
                reopen_app,
                expected: (self.channel, version.to_owned()),
            })
            .is_ok()
    }

    /// The installer was started and did not replace this service.
    /// `reopen_app`: no GUI is open, so open the one the installer closed.
    pub(crate) fn installer_failed(&self, reopen_app: bool) -> bool {
        self.commands
            .try_send(Command::InstallerFailed { reopen_app })
            .is_ok()
    }
}

/// Starts the updater task; `dir` is the updates folder and `game_open` tells
/// whether a game is open on this PC.
pub(crate) fn spawn(
    setup: UpdateSetup,
    dir: PathBuf,
    game_open: fn() -> bool,
    events: mpsc::Sender<Event>,
) -> Handle {
    let (commands, rx) = mpsc::channel(8);
    let files = Files::new(dir);
    if let Err(e) = files.create() {
        warn!("could not create the updates folder: {e}");
    }
    let updater = Updater::new(setup, files, game_open, events);
    let channel = updater.channel;
    tokio::spawn(updater.run(rx));
    Handle { commands, channel }
}

/// A release the service holds and may install.
#[derive(Debug, Clone)]
struct Ready {
    verified: VerifiedManifest,
}

struct Updater {
    channel: UpdateChannel,
    setup: UpdateSetup,
    files: Files,
    game_open: fn() -> bool,
    events: mpsc::Sender<Event>,
    ready: Option<Ready>,
    offer: Option<UpdateInfo>,
    found_at_startup: bool,
}

impl Updater {
    fn new(setup: UpdateSetup, files: Files, game_open: fn() -> bool, events: mpsc::Sender<Event>) -> Self {
        Self {
            setup,
            channel: files.channel(),
            files,
            game_open,
            events,
            ready: None,
            offer: None,
            found_at_startup: false,
        }
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        self.start().await;
        let sleep = tokio::time::sleep(self.setup.first_check);
        tokio::pin!(sleep);
        // Whether the member is waiting for the next timed check.
        let mut asked = false;
        loop {
            tokio::select! {
                () = &mut sleep => {
                    let ok = self.check(None, std::mem::take(&mut asked)).await;
                    let wait = if ok { self.setup.check_every } else { self.setup.retry_after };
                    sleep.as_mut().reset(tokio::time::Instant::now() + wait);
                }
                command = commands.recv() => match command {
                    None => return,
                    Some(Command::Check { reply_to }) => {
                        let ok = self.check(reply_to, true).await;
                        let wait = if ok { self.setup.check_every } else { self.setup.retry_after };
                        sleep.as_mut().reset(tokio::time::Instant::now() + wait);
                    }
                    Some(Command::Select { channel, reply_to }) => {
                        let files = self.files.clone();
                        let result = spawn_blocking(move || files.select(channel))
                            .await.map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string()));
                        if result.is_ok() {
                            self.channel = channel;
                            self.offer = None;
                            self.ready = None;
                            self.found_at_startup = false;
                            asked = true;
                            sleep.as_mut().reset(tokio::time::Instant::now());
                        }
                        self.send(Event::Selected { reply_to, result: result.map(|()| channel) }).await;
                    }
                    Some(Command::Apply { reply_to, reopen_app, expected }) => {
                        // A check may have finished between the actor seeing an
                        // offer and this task processing the install command.
                        let (channel, version) = expected;
                        let matches = channel == self.channel
                            && self.ready.as_ref().is_some_and(|r| r.verified.version().to_string() == version);
                        let result = if matches {
                            self.apply(reopen_app).await
                        } else {
                            Err(ApplyFailure::NothingReady)
                        };
                        if result.is_err() {
                            // A failed start is not retried at once: the
                            // service waits for a quiet moment again.
                            self.found_at_startup = false;
                        }
                        self.send_status().await;
                        self.send(Event::Applied { reply_to, result }).await;
                    }
                    Some(Command::InstallerFailed { reopen_app }) => self.installer_failed(reopen_app).await,
                },
            }
        }
    }

    /// Reopens the app after an update, and picks up an installer that was
    /// downloaded before this start.
    async fn start(&mut self) {
        let files = self.files.clone();
        let launcher = Arc::clone(&self.setup.launcher);
        let (key, current, channel) = (self.setup.public_key, self.setup.current, self.channel);
        let reopen_delay = self.setup.reopen_delay;
        let found = spawn_blocking(move || {
            let reopen = files.take_relaunch_mark();
            let found = files.find_ready(&key, current, channel);
            // Anything else in the folder is stale: older, unverifiable or
            // left over from an interrupted download.
            files.prune(found.as_ref().map(|(_, v)| v.version()));
            (reopen, found)
        })
        .await;
        let Ok((reopen, found)) = found else { return };
        if reopen {
            tokio::spawn(async move {
                tokio::time::sleep(reopen_delay).await;
                match spawn_blocking(move || launcher.open_app()).await {
                    Ok(Ok(())) => info!("the app was opened after the update"),
                    Ok(Err(e)) => info!("could not reopen the app after the update: {e}"),
                    Err(_) => {}
                }
            });
        }
        if let Some((_, verified)) = found {
            info!(version = %verified.version(), "an update was downloaded earlier");
            self.offer = Some(info_of(&verified, true));
            self.ready = Some(Ready { verified });
            self.found_at_startup = true;
            self.send_status().await;
        }
    }

    /// One look at the published manifest. `true` unless it has to be
    /// repeated soon: it failed, or the download waits for a game to end
    /// (unless the member `asked` for it).
    async fn check(&mut self, reply_to: Option<Reply>, asked: bool) -> bool {
        let source = Arc::clone(&self.setup.source);
        let (key, current, channel) = (self.setup.public_key, self.setup.current, self.channel);
        let fetched = spawn_blocking(move || {
            let signed = match source.manifest(channel) {
                Ok(signed) => signed,
                Err(Error::NotFound) => return Ok(None),
                Err(e) => return Err(e),
            };
            let verified = signed.verify_for(&key, channel)?;
            Ok(Some((signed, verified)))
        })
        .await
        .unwrap_or_else(|e| Err(Error::Transfer(e.to_string())));

        let (signed, verified) = match fetched {
            Ok(Some(pair)) => pair,
            Ok(None) => {
                debug!("no release is published yet");
                self.clear_offer().await;
                self.answer_check(reply_to, Ok(None)).await;
                return true;
            }
            Err(e) => {
                info!("checking for updates failed: {e}");
                self.answer_check(reply_to, Err(e.to_string())).await;
                return false;
            }
        };
        if !verified.is_update_for(current) {
            debug!(latest = %verified.version(), %current, "this is the latest release");
            self.clear_offer().await;
            self.answer_check(reply_to, Ok(None)).await;
            return true;
        }

        let files = self.files.clone();
        let already = {
            let verified = verified.clone();
            spawn_blocking(move || files.matches(&verified).unwrap_or(false))
                .await
                .unwrap_or(false)
        };
        if !already || self.ready.as_ref().is_none_or(|r| r.verified != verified) {
            self.ready = None;
            self.found_at_startup = false;
        }
        if already {
            self.ready = Some(Ready {
                verified: verified.clone(),
            });
        }
        self.offer = Some(info_of(&verified, already));
        self.send_status().await;
        self.answer_check(reply_to, Ok(self.offer.clone())).await;
        if already {
            return true;
        }

        // A download fills the connection the game needs.
        if !asked && spawn_blocking(self.game_open).await.unwrap_or(true) {
            info!(version = %verified.version(), "a game is open; the update is downloaded later");
            return false;
        }

        info!(version = %verified.version(), size = verified.size(), "downloading the update");
        match self.download(signed, verified.clone()).await {
            Ok(()) => {
                info!(version = %verified.version(), "the update is ready to install");
                self.offer = Some(info_of(&verified, true));
                self.ready = Some(Ready { verified });
                self.send_status().await;
                true
            }
            Err(e) => {
                warn!("downloading the update failed: {e}");
                false
            }
        }
    }

    /// Downloads, then keeps only this release on disk.
    async fn download(&self, signed: SignedManifest, verified: VerifiedManifest) -> Result<(), String> {
        let (files, source) = (self.files.clone(), Arc::clone(&self.setup.source));
        spawn_blocking(move || {
            let version = verified.version();
            let mut part = files.create_part(version).map_err(|e| e.to_string())?;
            let result = source
                .download(&verified, &mut part)
                .map_err(|e| e.to_string())
                .and_then(|()| part.sync_all().map_err(|e| e.to_string()));
            drop(part);
            if let Err(e) = result {
                files.discard_part(version);
                return Err(e);
            }
            files.commit(&signed, version).map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
    }

    /// Nothing newer exists (or nothing is published): forget downloads.
    async fn clear_offer(&mut self) {
        if self.offer.is_none() && self.ready.is_none() {
            return;
        }
        self.offer = None;
        self.ready = None;
        self.found_at_startup = false;
        let files = self.files.clone();
        let _ = spawn_blocking(move || files.prune(None)).await;
        self.send_status().await;
    }

    /// Verifies the installer once more, then starts it.
    async fn apply(&mut self, reopen_app: bool) -> Result<(), ApplyFailure> {
        let Some(ready) = self.ready.clone() else {
            return Err(ApplyFailure::NothingReady);
        };
        let (files, launcher) = (self.files.clone(), Arc::clone(&self.setup.launcher));
        let version = ready.verified.version();
        spawn_blocking(move || {
            // The installer runs as SYSTEM: hash it again right before it
            // starts, not only when it was downloaded.
            match files.matches(&ready.verified) {
                Ok(true) => {}
                Ok(false) => return Err(ApplyFailure::Failed("the installer is missing or changed".into())),
                Err(e) => return Err(ApplyFailure::Failed(format!("reading the installer: {e}"))),
            }
            if reopen_app && let Err(e) = files.mark_relaunch() {
                warn!("could not leave the reopen marker: {e}");
            }
            let attempt = Attempt::after_launch(files.attempt(), version);
            if let Err(e) = files.record_attempt(attempt) {
                warn!("could not record the update attempt: {e}");
            }
            info!(%version, "starting the installer");
            launcher.launch_installer(&files.installer(version)).map_err(|e| {
                files.unmark_relaunch();
                ApplyFailure::Failed(format!("starting the installer: {e}"))
            })
        })
        .await
        .unwrap_or_else(|e| Err(ApplyFailure::Failed(e.to_string())))
    }

    /// Undoes [`Self::apply`] after an installer that did nothing: this
    /// service goes on, and so does the app the installer closed.
    async fn installer_failed(&mut self, reopen_app: bool) {
        self.found_at_startup = false;
        let (files, launcher) = (self.files.clone(), Arc::clone(&self.setup.launcher));
        let _ = spawn_blocking(move || {
            if files.take_relaunch_mark()
                && reopen_app
                && let Err(e) = launcher.open_app()
            {
                info!("could not reopen the app after the failed update: {e}");
            }
        })
        .await;
        self.send_status().await;
    }

    async fn answer_check(&self, reply_to: Option<Reply>, result: Result<Option<UpdateInfo>, String>) {
        if let Some(reply_to) = reply_to {
            self.send(Event::Checked { reply_to, result }).await;
        }
    }

    async fn send_status(&self) {
        let files = self.files.clone();
        let version = self.offer.as_ref().and_then(|o| Version::parse(&o.version).ok());
        let attempts = spawn_blocking(move || version.map_or(0, |v| Attempt::count_for(files.attempt(), v)))
            .await
            .unwrap_or(0);
        self.send(Event::Status(Status {
            update: self.offer.clone(),
            found_at_startup: self.found_at_startup && self.ready.is_some(),
            attempts,
        }))
        .await;
    }

    async fn send(&self, event: Event) {
        // The service going away ends this task at its next command.
        let _ = self.events.send(event).await;
    }
}

fn info_of(verified: &VerifiedManifest, ready: bool) -> UpdateInfo {
    UpdateInfo {
        version: verified.version().to_string(),
        notes: verified.notes().to_owned(),
        ready,
    }
}

#[cfg(test)]
mod tests;
