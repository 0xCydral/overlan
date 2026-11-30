//! Command line. Overlan starts the player with these arguments; they are
//! also handy for testing by hand.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{ArgGroup, Parser};

use crate::session::DEFAULT_DELAY;

/// Overlan Play: plays a game alone, with rollback netplay or over an
/// emulated link cable.
#[derive(Debug, Parser)]
#[command(version, group(ArgGroup::new("mode").args(["peer", "link_host", "link_join", "synctest"])))]
pub(crate) struct Args {
    /// The emulator core (libretro .dll / .so).
    #[arg(long)]
    pub(crate) core: PathBuf,

    /// The game file.
    #[arg(long)]
    pub(crate) game: PathBuf,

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

    /// Rollback netplay with the player at this address (`IP:port`).
    #[arg(long, requires = "player")]
    pub(crate) peer: Option<SocketAddr>,

    /// Which player this PC is in rollback netplay (1 or 2).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=2))]
    pub(crate) player: Option<u8>,

    /// Frames of input delay in rollback netplay.
    #[arg(long, default_value_t = DEFAULT_DELAY)]
    pub(crate) delay: usize,

    /// Hold the link cable: wait for the other player to join.
    #[arg(long)]
    pub(crate) link_host: bool,

    /// Join the link cable of the player at this address (`IP:port`).
    #[arg(long)]
    pub(crate) link_join: Option<SocketAddr>,

    /// Check that the core replays frames identically (needed for rollback
    /// netplay), with random buttons, instead of playing.
    #[arg(long)]
    pub(crate) synctest: bool,

    /// Local port: UDP for rollback (default 7310), TCP when holding the
    /// link cable (default 7311).
    #[arg(long)]
    pub(crate) port: Option<u16>,
}

impl Args {
    /// Arguments with only the core and the game set: playing alone.
    pub(crate) fn bare(core: PathBuf, game: PathBuf) -> Self {
        Self {
            core,
            game,
            system_dir: None,
            save_dir: None,
            save: None,
            options: Vec::new(),
            peer: None,
            player: None,
            delay: DEFAULT_DELAY,
            link_host: false,
            link_join: None,
            synctest: false,
            port: None,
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
    fn rollback_needs_a_player_number() {
        assert!(parse(&["--peer", "10.88.0.2:7310"]).is_err());
        assert!(parse(&["--peer", "10.88.0.2:7310", "--player", "3"]).is_err());
        assert!(parse(&["--peer", "10.88.0.2:7310", "--player", "2"]).is_ok());
    }

    #[test]
    fn only_one_way_of_playing_at_a_time() {
        assert!(parse(&["--link-host", "--link-join", "10.88.0.2:7311"]).is_err());
        assert!(parse(&["--link-host"]).is_ok());
        assert!(parse(&[]).is_ok());
    }
}
