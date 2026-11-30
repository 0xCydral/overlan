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

use crate::cli::Args;
use crate::libretro::{Core, host};
use crate::session::{Link, Rollback, Session, SyncTest, link};

/// Default ports: UDP for rollback, TCP for the link cable.
const ROLLBACK_PORT: u16 = 7310;
const LINK_PORT: u16 = 7311;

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
    host::reset(&system_dir, &save_dir, args.option_map());
    let core = Core::load(&args.core, &args.game)?;

    let session = if let (Some(peer), Some(player)) = (args.peer, args.player) {
        let port = args.port.unwrap_or(ROLLBACK_PORT);
        Session::Rollback(Box::new(Rollback::start(
            player,
            port,
            peer,
            args.delay,
            core.av.timing.fps,
        )?))
    } else if args.synctest {
        Session::SyncTest(Box::new(SyncTest::start()?))
    } else if args.link_host {
        Session::Link(Link::start(link::Role::Host {
            port: args.port.unwrap_or(LINK_PORT),
        })?)
    } else if let Some(host) = args.link_join {
        Session::Link(Link::start(link::Role::Join { host })?)
    } else {
        Session::Solo
    };

    let save = session.keeps_saves().then(|| {
        args.save
            .clone()
            .unwrap_or_else(|| save::default_path(&save_dir, &args.game))
    });
    let game = args
        .game
        .file_stem()
        .map_or_else(|| "Overlan Play".to_owned(), |s| s.to_string_lossy().into_owned());

    let event_loop = EventLoop::new().context("cannot open a window")?;
    let mut app = app::App::new(session, core, game, save);
    event_loop
        .run_app(&mut app)
        .context("the window closed unexpectedly")?;
    match app.into_error() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
