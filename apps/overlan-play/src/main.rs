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
mod guide;
mod input;
mod libretro;
mod save;
mod session;
mod video;

use anyhow::{Context, Result};
use clap::Parser;
use tracing_subscriber::EnvFilter;
use winit::event_loop::EventLoop;

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use overlan_lobby::{Mode, Room, Seat, Table};

use crate::cli::Args;
use crate::libretro::{Core, host, netpacket};
use crate::session::{Link, Rollback, Session, SyncTest, Waiting};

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
        None => tracing_subscriber::fmt()
            .with_env_filter(filter)
            // Plain text when the log goes to a file.
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
            .init(),
    }
}

fn run(args: &Args) -> Result<()> {
    let game_dir = args
        .game
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let system_dir = args.system_dir.clone().unwrap_or_else(|| game_dir.clone());
    let save_dir = args.save_dir.clone().unwrap_or_else(|| game_dir.clone());
    let title = args.title.clone().unwrap_or_else(|| {
        args.game
            .file_stem()
            .map_or_else(|| "Overlan Play".to_owned(), |s| s.to_string_lossy().into_owned())
    });

    // Joining happens before the core starts: the host's options apply.
    let joined = match args.join {
        Some(room) => Some((room, take_seat(args, room)?)),
        None => None,
    };
    let mut options = args.option_map();
    if let Some((_, (seat, _))) = &joined {
        options.extend(seat.options.clone());
    }
    host::reset(&system_dir, &save_dir, options);
    let core = Core::load(&args.core, &args.game)?;

    let session = if args.synctest {
        Session::SyncTest(Box::new(SyncTest::start()?))
    } else if let Some((room, (seat, stream))) = joined {
        guest_session(args, &core, room, &seat, stream)?
    } else if args.host {
        host_session(args, title.clone())?
    } else {
        Session::Solo
    };

    let save = session.keeps_saves().then(|| {
        args.save
            .clone()
            .unwrap_or_else(|| save::default_path(&save_dir, &args.game))
    });

    let event_loop = EventLoop::new().context("cannot open a window")?;
    let mut app = app::App::new(session, core, title, save);
    event_loop
        .run_app(&mut app)
        .context("the window closed unexpectedly")?;
    match app.into_error() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Takes a seat in the friend's room.
fn take_seat(args: &Args, room: SocketAddr) -> Result<(Seat, TcpStream)> {
    let game = overlan_lobby::fingerprint(&args.game).context("cannot read the game")?;
    let core = overlan_lobby::fingerprint(&args.core).context("cannot read the core")?;
    tracing::info!(%room, "joining the game room");
    let joined = overlan_lobby::join(room, &game, &core, args.udp_port, JOIN_PATIENCE)?;
    tracing::info!(mode = ?joined.0.mode, player = joined.0.player, "seat taken");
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
        Mode::Link => Session::Link(Link::join(stream)?),
    })
}

fn host_session(args: &Args, title: String) -> Result<Session> {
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
        game: overlan_lobby::fingerprint(&args.game).context("cannot read the game")?,
        size: std::fs::metadata(&args.game)
            .context("cannot read the game")?
            .len(),
        core: overlan_lobby::fingerprint(&args.core).context("cannot read the core")?,
        mode,
        udp_port: args.udp_port,
        delay: args.delay,
        options: args.option_map(),
    };
    Ok(match mode {
        Mode::Rollback => {
            // Take the UDP port first: the room promises it to the guest.
            let socket = Rollback::bind(args.udp_port)?;
            let room = Room::open(args.room_port, table)
                .with_context(|| format!("cannot open the game room on port {}", args.room_port))?;
            Session::Waiting(Box::new(Waiting::new(room, socket, args.delay)))
        }
        Mode::Link => {
            let room = Room::open(args.room_port, table)
                .with_context(|| format!("cannot open the game room on port {}", args.room_port))?;
            Session::Link(Link::host(room)?)
        }
    })
}
