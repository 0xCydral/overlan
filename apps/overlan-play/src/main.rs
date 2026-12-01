//! Overlan Play: the game player of Overlan.
//!
//! A small libretro frontend: it loads an emulator core, runs a game in a
//! window and plays it alone, with rollback netplay (both PCs run the game,
//! only buttons travel) or over an emulated link cable (each PC runs its own
//! game and the cable's data travels). Overlan starts it as a separate
//! program; see `docs/PLAY.md`.
//!
//! This program loads GPL emulator cores into its own process and is
//! therefore licensed under the GPL (version 3 or later), unlike the rest of
//! Overlan.

// Test builds (`--features console`) keep the console for the guided start.
#![cfg_attr(
    all(not(debug_assertions), not(feature = "console")),
    windows_subsystem = "windows"
)]

mod app;
mod audio;
mod cli;
mod gba;
mod gl;
mod guide;
mod input;
mod libretro;
mod pad;
mod save;
mod session;
mod share;
mod video;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Parser;
use tracing_subscriber::EnvFilter;
use winit::event_loop::EventLoop;

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use overlan_lobby::{Mode, Room, Seat, Table};

use crate::cli::Args;
use crate::libretro::{Core, SystemAvInfo, host, netpacket};
use crate::session::{Link, Rollback, Session, SyncTest, Waiting};
use crate::share::{ShareHost, ShareViewer};

/// How long a joining player keeps trying to reach the room.
const JOIN_PATIENCE: Duration = Duration::from_secs(30);

fn main() -> Result<()> {
    let dropped = guide::dropped_game();
    logging(dropped.is_some());
    if let Some(game) = dropped {
        let result = guide::ask(&game).and_then(|args| run(&args));
        if let Err(error) = &result {
            tracing::error!("{error:#}");
        }
        guide::finish(&result);
        return result;
    }
    let args = Args::parse();
    if let Err(error) = run(&args) {
        tracing::error!("{error:#}");
        return Err(error);
    }
    Ok(())
}

/// Logs go to the console, or to `registro.txt` next to the program in the
/// guided start (the console is busy with the questions there).
fn logging(to_file: bool) {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("overlan_play=info,core=info"));
    let file = to_file
        .then(|| guide::program_dir().ok())
        .flatten()
        .and_then(|dir| std::fs::File::create(dir.join("registro.txt")).ok());
    match file {
        Some(file) => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        // Standard error: Overlan sends it to `overlan-play.log`.
        None => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            // Plain text when the log goes to a file.
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
            .init(),
    }
}

fn run(args: &Args) -> Result<()> {
    // Joining happens before the core starts: the host's options apply, and
    // a shared screen needs no core at all.
    let joined = match args.join {
        Some(room) => Some((room, take_seat(args, room)?)),
        None => None,
    };
    if let Some((room, (seat, _))) = &joined
        && seat.mode == Mode::Share
    {
        let viewer = ShareViewer::start(SocketAddr::new(room.ip(), seat.udp_port), args.udp_port)?;
        let title = args.title.clone().unwrap_or_else(|| "Overlan Play".to_owned());
        return play(
            Session::View(Box::new(viewer)),
            None,
            ShareViewer::initial_av(),
            title,
            None,
        );
    }

    let (Some(core_path), Some(game)) = (args.core.as_deref(), args.game.as_deref()) else {
        bail!("--core and --game are needed to play");
    };
    let game_dir = game.parent().map(Path::to_path_buf).unwrap_or_default();
    let system_dir = args.system_dir.clone().unwrap_or_else(|| game_dir.clone());
    let save_dir = args.save_dir.clone().unwrap_or_else(|| game_dir.clone());
    let title = args.title.clone().unwrap_or_else(|| {
        game.file_stem()
            .map_or_else(|| "Overlan Play".to_owned(), |s| s.to_string_lossy().into_owned())
    });

    let mut options = args.option_map();
    if let Some((_, (seat, _))) = &joined {
        options.extend(seat.options.clone());
    }
    host::reset(&system_dir, &save_dir, options);
    let mut core = Core::load(core_path, game)?;
    if let Some((_, (seat, _))) = &joined {
        // Linked GBAs: this PC shows its own player's console.
        core.set_view(usize::from(seat.player.saturating_sub(1)));
    }

    let session = if args.synctest {
        Session::SyncTest(Box::new(SyncTest::start()?))
    } else if let Some((room, (seat, stream))) = joined {
        guest_session(args, &core, room, &seat, stream)?
    } else if args.host {
        host_session(args, core_path, game, title.clone())?
    } else {
        Session::Solo
    };

    let save = session.keeps_saves().then(|| {
        args.save
            .clone()
            .unwrap_or_else(|| save::default_path(&save_dir, game))
    });
    let av = core.av;
    play(session, Some(core), av, title, save)
}

/// Opens the window and runs until it closes.
fn play(
    session: Session,
    core: Option<Core>,
    av: SystemAvInfo,
    title: String,
    save: Option<PathBuf>,
) -> Result<()> {
    let event_loop = EventLoop::new().context("cannot open a window")?;
    let mut app = app::App::new(session, core, av, title, save);
    event_loop
        .run_app(&mut app)
        .context("the window closed unexpectedly")?;
    match app.into_error() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Takes a seat in the friend's room. Without a game the seat can only be
/// one at a shared screen.
fn take_seat(args: &Args, room: SocketAddr) -> Result<(Seat, TcpStream)> {
    let game = match &args.game {
        Some(game) => overlan_lobby::fingerprint(game).context("cannot read the game")?,
        None => overlan_lobby::NO_GAME.to_owned(),
    };
    let core = match &args.core {
        Some(core) => core_identity(core)?,
        None => overlan_lobby::NO_GAME.to_owned(),
    };
    tracing::info!(%room, "joining the game room");
    let joined = overlan_lobby::join(room, &game, &core, args.udp_port, JOIN_PATIENCE)?;
    tracing::info!(mode = ?joined.0.mode, player = joined.0.player, "seat taken");
    if joined.0.mode != Mode::Share && args.game.is_none() {
        bail!("this game is played on every PC: a copy of it is needed");
    }
    Ok(joined)
}

fn guest_session(
    args: &Args,
    core: &Core,
    room: SocketAddr,
    seat: &Seat,
    stream: TcpStream,
) -> Result<Session> {
    Ok(match seat.mode {
        Mode::Rollback => {
            drop(stream);
            let socket = Rollback::bind(args.udp_port)?;
            let peer = SocketAddr::new(room.ip(), seat.udp_port);
            Session::Rollback(Box::new(Rollback::start(
                seat.player,
                socket,
                peer,
                seat.delay,
                core.av.timing.fps,
            )?))
        }
        Mode::Link if args.core.as_deref().is_some_and(gba::is_builtin) => {
            bail!("this friend's Overlan is older: both need the same version to link GBAs")
        }
        Mode::Link => Session::Link(Link::join(stream)?),
        Mode::Share => bail!("a shared screen is watched without a core"),
    })
}

/// What tells two emulators apart in a game room: the core file's
/// fingerprint, or the built-in link's name and version.
fn core_identity(core: &Path) -> Result<String> {
    if gba::is_builtin(core) {
        return Ok(gba::IDENTITY.to_owned());
    }
    overlan_lobby::fingerprint(core).context("cannot read the core")
}

/// Friends who can watch a shared screen at once (players 2 to 4).
const SHARE_SEATS: u8 = 3;

fn host_session(args: &Args, core: &Path, game: &Path, title: String) -> Result<Session> {
    let mode = args.mode.map_or_else(
        || {
            if netpacket::supported() {
                Mode::Link
            } else {
                Mode::Rollback
            }
        },
        Mode::from,
    );
    let table = Table {
        title,
        console: args.console.clone(),
        game: overlan_lobby::fingerprint(game).context("cannot read the game")?,
        size: std::fs::metadata(game).context("cannot read the game")?.len(),
        core: core_identity(core)?,
        mode,
        udp_port: args.udp_port,
        delay: args.delay,
        options: args.option_map(),
        seats: if mode == Mode::Share { SHARE_SEATS } else { 1 },
    };
    let open = |table| {
        Room::open(args.room_port, table)
            .with_context(|| format!("cannot open the game room on port {}", args.room_port))
    };
    Ok(match mode {
        Mode::Rollback => {
            // Take the UDP port first: the room promises it to the guest.
            let socket = Rollback::bind(args.udp_port)?;
            Session::Waiting(Box::new(Waiting::new(open(table)?, socket, args.delay)))
        }
        Mode::Link => Session::Link(Link::host(open(table)?)?),
        Mode::Share => Session::Share(Box::new(ShareHost::start(open(table)?, args.udp_port)?)),
    })
}
