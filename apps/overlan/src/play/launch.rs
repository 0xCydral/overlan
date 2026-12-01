//! Starts Overlan Play for a game.
//!
//! Overlan Play is a separate program installed next to the app
//! (`overlan-play.exe` / `overlan-play`). Its log goes to
//! `<data>/logs/overlan-play.log`, replaced on every start.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use super::catalog::{Console, Together};
use super::components;
use super::library::Game;

/// What Overlan Play calls its built-in linked GBAs (instead of a core file).
const BUILTIN_GBA_LINK: &str = "builtin:gba-link";

/// Whether this game, started `way`, plays on the linked GBAs built into
/// Overlan Play (no download needed).
pub(crate) fn uses_builtin(game: &Game, way: Way) -> bool {
    game.console == Console::Gba
        && game.together == Together::Rollback
        && matches!(way, Way::Host | Way::Join(_))
}

/// How the game is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Alone,
    /// Open a game room for friends (rollback or link cable).
    Host,
    /// Open a game room where friends watch this screen and play.
    Share,
    /// Join the room of the member at this address.
    Join(IpAddr),
}

/// The Overlan Play program: `OVERLAN_PLAY` (development override) or the
/// file next to this app.
pub(crate) fn player() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OVERLAN_PLAY").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let name = if cfg!(windows) {
        "overlan-play.exe"
    } else {
        "overlan-play"
    };
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

/// The arguments for `game` played `way`.
pub(crate) fn arguments(data: &Path, game: &Game, way: Way) -> Vec<OsString> {
    let core: OsString = if uses_builtin(game, way) {
        BUILTIN_GBA_LINK.into()
    } else {
        components::core_path(data, game.console).into()
    };
    let mut args: Vec<OsString> = vec![
        "--core".into(),
        core,
        "--game".into(),
        game.path.clone().into(),
        "--title".into(),
        game.title.clone().into(),
        "--console".into(),
        game.console.id().into(),
        "--system-dir".into(),
        data.join("system").into(),
    ];
    // Saves made by other emulators sit next to the game as `<name>.sav`.
    let sav = game.path.with_extension("sav");
    if sav.is_file() {
        args.extend(["--save".into(), sav.into()]);
    }
    match way {
        Way::Alone => {}
        Way::Host => args.extend([
            "--host".into(),
            "--delay".into(),
            game.console.input_delay().to_string().into(),
        ]),
        Way::Share => args.extend(["--host".into(), "--mode".into(), "share".into()]),
        Way::Join(ip) => args.extend(["--join".into(), ip.to_string().into()]),
    }
    args
}

/// Starts the player.
pub(crate) fn start(player: &Path, data: &Path, game: &Game, way: Way) -> io::Result<Child> {
    fs::create_dir_all(data.join("system"))?;
    tracing::info!(game = %game.title, ?way, "starting Overlan Play");
    spawn(player, data, arguments(data, game, way))
}

/// Starts the player to watch the screen shared from `address` (no game
/// or emulator needed).
pub(crate) fn watch(player: &Path, data: &Path, address: IpAddr, title: &str) -> io::Result<Child> {
    tracing::info!(%address, "watching a shared screen");
    spawn(
        player,
        data,
        vec![
            "--join".into(),
            address.to_string().into(),
            "--title".into(),
            title.into(),
        ],
    )
}

fn spawn(player: &Path, data: &Path, args: Vec<OsString>) -> io::Result<Child> {
    let logs = data.join("logs");
    fs::create_dir_all(&logs)?;
    let log = File::create(logs.join("overlan-play.log"))?;
    Command::new(player)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        Game {
            path: PathBuf::from("games").join("Mario.sfc"),
            title: "Mario".into(),
            console: Console::Snes,
            size: 1,
            together: Together::Rollback,
        }
    }

    fn text(args: &[OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn hosting_and_joining_add_their_flag() {
        let data = Path::new("data");
        let alone = text(&arguments(data, &game(), Way::Alone));
        assert!(alone.contains(&"--console".to_owned()) && alone.contains(&"snes".to_owned()));
        assert!(!alone.iter().any(|a| a == "--host" || a == "--join"));
        let host = text(&arguments(data, &game(), Way::Host));
        assert_eq!(&host[host.len() - 3..], ["--host", "--delay", "2"]);
        let ip: IpAddr = [10, 88, 0, 5].into();
        let join = text(&arguments(data, &game(), Way::Join(ip)));
        assert_eq!(&join[join.len() - 2..], ["--join", "10.88.0.5"]);
        let share = text(&arguments(data, &game(), Way::Share));
        assert_eq!(&share[share.len() - 3..], ["--host", "--mode", "share"]);
    }

    #[test]
    fn gba_games_play_together_on_the_builtin_link() {
        let data = Path::new("data");
        let kirby = Game {
            console: Console::Gba,
            ..game()
        };
        let core = |game: &Game, way| text(&arguments(data, game, way))[1].clone();
        assert_eq!(core(&kirby, Way::Host), BUILTIN_GBA_LINK);
        assert_eq!(core(&kirby, Way::Join([10, 88, 0, 5].into())), BUILTIN_GBA_LINK);
        assert_ne!(core(&kirby, Way::Alone), BUILTIN_GBA_LINK);
        let pokemon = Game {
            together: Together::Link,
            ..kirby
        };
        assert_ne!(core(&pokemon, Way::Host), BUILTIN_GBA_LINK);
    }
}
