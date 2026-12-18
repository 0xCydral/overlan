//! Command line. Overlan starts the player with these arguments; they are
//! also handy for testing by hand.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use clap::{ArgGroup, Parser, ValueEnum};
use overlan_lobby::{Mode, ROOM_PORT};

use crate::i18n::Lang;
use crate::session::DEFAULT_DELAY;

/// Default local UDP port for rollback.
pub(crate) const UDP_PORT: u16 = 7310;

/// Overlan Play: plays a game alone or with friends (rollback netplay or an
/// emulated link cable).
#[derive(Debug, Parser)]
#[command(version, group(ArgGroup::new("together").args(["host", "join", "synctest"])))]
pub(crate) struct Args {
    /// The emulator core (libretro .dll / .so). Not needed to watch a
    /// shared screen.
    #[arg(long, required_unless_present_any = ["join", "external"])]
    pub(crate) core: Option<PathBuf>,

    /// The game file. Not needed to watch a shared screen.
    #[arg(long, required_unless_present = "join")]
    pub(crate) game: Option<PathBuf>,

    /// BIOS and other system files the core may need.
    #[arg(long)]
    pub(crate) system_dir: Option<PathBuf>,

    /// Where cartridge saves live (default: next to the game).
    #[arg(long)]
    pub(crate) save_dir: Option<PathBuf>,

    /// A specific save file to use instead of `<save dir>/<game>.srm`.
    #[arg(long)]
    pub(crate) save: Option<PathBuf>,

    /// A core option, as `key=value` (repeatable).
    #[arg(long = "option", value_parser = parse_option)]
    pub(crate) options: Vec<(String, String)>,

    /// The game's name shown to people (default: the file name).
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) title: Option<String>,

    /// The console's short id (such as `snes`), announced in the game room.
    #[arg(long)]
    pub(crate) console: Option<String>,

    /// Open a game room and wait for a friend to join.
    #[arg(long)]
    pub(crate) host: bool,

    /// How to play together when hosting. Default: the link cable when the
    /// core has one (GBA), otherwise rollback. `lan`: every player runs their
    /// own game and the game's own network play goes over Overlan (PSP).
    #[arg(long, value_enum, requires = "host")]
    pub(crate) mode: Option<ModeArg>,

    /// Join the game room of the friend at this Overlan address (`IP` or
    /// `IP:port`).
    #[arg(long, value_parser = parse_room)]
    pub(crate) join: Option<SocketAddr>,

    /// TCP port of the game room when hosting.
    #[arg(long, default_value_t = ROOM_PORT)]
    pub(crate) room_port: u16,

    /// Local UDP port for rollback.
    #[arg(long, default_value_t = UDP_PORT)]
    pub(crate) udp_port: u16,

    /// Frames of input delay in rollback netplay (the host's value is used).
    #[arg(long, default_value_t = DEFAULT_DELAY)]
    pub(crate) delay: usize,

    /// Players a hosted game takes at most, the host included (the
    /// self-check plays this many).
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(2..=8))]
    pub(crate) players: u8,

    /// This PC's address in the Overlan network. A PSP game's ad hoc
    /// sockets are kept to it (and the host's ad hoc server listens on it),
    /// so nothing of the game's network play leaves the Overlan network.
    #[arg(long)]
    pub(crate) address: Option<IpAddr>,

    /// This player's name, shown to the others.
    #[arg(long, default_value = "", allow_hyphen_values = true)]
    pub(crate) name: String,

    /// Where the player's settings (volume, shared picture quality) are
    /// kept.
    #[arg(long)]
    pub(crate) settings: Option<PathBuf>,

    /// Check that the core replays frames identically (needed for rollback
    /// netplay), with random buttons, instead of playing.
    #[arg(long)]
    pub(crate) synctest: bool,

    /// Share the window of this program instead of running a core (an
    /// emulator of its own, such as Ryubing). Its arguments follow `--`.
    #[arg(long, requires = "host", conflicts_with = "core")]
    pub(crate) external: Option<PathBuf>,

    /// The external program's arguments (after `--`).
    #[arg(last = true, requires = "external")]
    pub(crate) external_arguments: Vec<std::ffi::OsString>,

    /// Runs the linked DS consoles without a window, driven by this script
    /// (a test of the DS link; see `pairtest.rs`).
    #[arg(long, hide = true)]
    pub(crate) pair_test: Option<PathBuf>,

    /// Measures input lag in frames without a window, with and without
    /// run-ahead, driven by this script (see `lagtest.rs`).
    #[arg(long, hide = true)]
    pub(crate) lag_test: Option<PathBuf>,

    /// The language of the overlay, menus and notices. Without it: the
    /// `OVERLAN_LANG` variable (Overlan sets it to the app's language),
    /// then the system's language, then English.
    #[arg(long, value_enum)]
    pub(crate) lang: Option<Lang>,
}

/// `--mode` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum ModeArg {
    Rollback,
    Link,
    Share,
    Lan,
}

impl From<ModeArg> for Mode {
    fn from(mode: ModeArg) -> Self {
        match mode {
            ModeArg::Rollback => Self::Rollback,
            ModeArg::Link => Self::Link,
            ModeArg::Share => Self::Share,
            ModeArg::Lan => Self::Lan,
        }
    }
}

impl Args {
    /// Arguments with only the core and the game set: playing alone.
    pub(crate) fn bare(core: PathBuf, game: PathBuf) -> Self {
        Self {
            core: Some(core),
            game: Some(game),
            system_dir: None,
            save_dir: None,
            save: None,
            options: Vec::new(),
            title: None,
            console: None,
            host: false,
            mode: None,
            join: None,
            room_port: ROOM_PORT,
            udp_port: UDP_PORT,
            delay: DEFAULT_DELAY,
            players: 2,
            name: String::new(),
            address: None,
            settings: None,
            synctest: false,
            external: None,
            external_arguments: Vec::new(),
            pair_test: None,
            lag_test: None,
            lang: None,
        }
    }

    pub(crate) fn option_map(&self) -> BTreeMap<String, String> {
        self.options.iter().cloned().collect()
    }
}

fn parse_option(raw: &str) -> Result<(String, String), String> {
    let (key, value) = raw
        .split_once('=')
        .ok_or_else(|| format!("expected key=value, got {raw:?}"))?;
    if key.trim().is_empty() {
        return Err("the option name is empty".to_owned());
    }
    Ok((key.trim().to_owned(), value.trim().to_owned()))
}

/// A room address: `IP:port`, or a bare IP with the default room port.
fn parse_room(raw: &str) -> Result<SocketAddr, String> {
    raw.parse::<SocketAddr>()
        .or_else(|_| raw.parse::<IpAddr>().map(overlan_lobby::room_address))
        .map_err(|_| format!("not an IP address: {raw:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(
            ["overlan-play", "--core", "c.dll", "--game", "g.sfc"]
                .iter()
                .chain(args),
        )
    }

    #[test]
    fn options_are_key_value_pairs() {
        assert_eq!(
            parse_option("gpsp_serial = mul_poke"),
            Ok(("gpsp_serial".into(), "mul_poke".into()))
        );
        assert!(parse_option("nothing").is_err());
        assert!(parse_option("=x").is_err());
    }

    #[test]
    fn a_room_is_an_ip_with_an_optional_port() {
        assert_eq!(
            parse_room("10.88.0.2"),
            Ok("10.88.0.2:7312".parse().unwrap_or_else(|e| panic!("{e}")))
        );
        assert_eq!(
            parse_room("10.88.0.2:9000"),
            Ok("10.88.0.2:9000".parse().unwrap_or_else(|e| panic!("{e}")))
        );
        assert!(parse_room("friend").is_err());
    }

    #[test]
    fn watching_needs_neither_core_nor_game() {
        assert!(Args::try_parse_from(["overlan-play", "--join", "10.88.0.2"]).is_ok());
        assert!(Args::try_parse_from(["overlan-play", "--host"]).is_err());
    }

    #[test]
    fn an_external_program_is_shared_without_a_core() {
        let args = Args::try_parse_from([
            "overlan-play",
            "--game",
            "Kart.nsp",
            "--host",
            "--mode",
            "share",
            "--external",
            "Ryujinx.exe",
            "--",
            "--root-data-dir",
            "switch",
            "Kart.nsp",
        ]);
        let args = args.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            args.external.as_deref(),
            Some(std::path::Path::new("Ryujinx.exe"))
        );
        assert_eq!(args.external_arguments, ["--root-data-dir", "switch", "Kart.nsp"]);
        assert!(args.core.is_none());
        // Only a host shares, and never a core and a program at once.
        assert!(Args::try_parse_from(["overlan-play", "--game", "g", "--external", "p"]).is_err());
        assert!(parse(&["--host", "--external", "p"]).is_err());
    }

    #[test]
    fn a_title_or_a_name_may_start_with_a_dash() {
        let args = parse(&["--title", "- - Mario Kart 8 Deluxe", "--name", "-Ana-", "--host"]);
        let args = args.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(args.title.as_deref(), Some("- - Mario Kart 8 Deluxe"));
        assert_eq!(args.name, "-Ana-");
        assert!(args.host);
    }

    #[test]
    fn only_one_way_of_playing_at_a_time() {
        assert!(parse(&["--host", "--join", "10.88.0.2"]).is_err());
        assert!(parse(&["--host", "--synctest"]).is_err());
        assert!(parse(&["--mode", "link"]).is_err());
        assert!(parse(&["--host", "--mode", "link"]).is_ok());
        assert!(parse(&[]).is_ok());
    }
}
