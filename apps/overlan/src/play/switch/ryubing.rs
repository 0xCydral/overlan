//! Preparing and starting Ryubing, the Switch emulator.
//!
//! Ryubing keeps everything in the data folder Overlan gives it (`-r`):
//! `Config.json`, the keys, the firmware, saves and profiles. Before every
//! start Overlan sets what it owns in `Config.json` and leaves the rest as
//! the user left it:
//!
//! - local wireless play goes over the Overlan adapter (multiplayer mode
//!   `ldn_mitm`, the adapter's id), so friends' games find each other as
//!   on one local network;
//! - no update prompts, exit confirmation or Discord status;
//! - the system language and volume follow Overlan's;
//! - player 1 takes the keyboard and every connected controller at once
//!   (Ryubing's "dynamic input swap", which maps each controller itself).
//!   The controllers' ids come from Ryubing itself (`--list-input-ids`),
//!   so they match what it opens.
//!
//! The emulator's profile takes the user's Overlan name, which the games
//! show to the other players.

use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Map, Value, json};

/// Ryubing's default `Config.json` (version 73, Ryubing 1.4.0): the base
/// when there is none yet or it cannot be read.
const TEMPLATE: &str = include_str!("ryubing-config.json");
/// The configuration version [`TEMPLATE`] has.
const CONFIG_VERSION: u64 = 73;
/// Multiplayer mode `ldn_mitm` (`MultiplayerMode.LdnMitm`).
const LDN_MITM: u64 = 2;
/// The Overlan adapter as .NET names it: its fixed GUID on Windows (see
/// `overlan-tun`'s `native.rs`), its name on Linux.
const LAN_INTERFACE: &str = if cfg!(windows) {
    "{6F0DA4C2-3B7E-4F19-9A51-C8D2E07B41A6}"
} else {
    "Overlan"
};
/// How long listing the controllers may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Once the list has started, a pause this long means it is over (Ryubing
/// prints it at once).
const LIST_PAUSE: Duration = Duration::from_millis(500);
/// The Switch's limit for a profile name.
const MAX_NAME_CHARS: usize = 10;

/// What Overlan sets before a start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Prepare<'a> {
    /// The player's name, for the emulator's profile.
    pub(crate) name: &'a str,
    /// Spanish rather than English.
    pub(crate) spanish: bool,
    /// Volume, 0 to 100 (0 when muted).
    pub(crate) volume: u8,
}

/// Sets Ryubing up in `root` for the next start (blocking: it runs
/// Ryubing briefly to list the controllers).
pub(crate) fn prepare(program: &Path, root: &Path, settings: Prepare<'_>) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let controllers = controllers(program, root).unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot list the controllers for the Switch");
        Vec::new()
    });
    let path = root.join("Config.json");
    let current = fs::read_to_string(&path).ok().and_then(|text| usable(&text));
    let mut config = current.unwrap_or_else(template);
    configure(&mut config, settings, &controllers);
    write_atomic(
        &path,
        &serde_json::to_vec_pretty(&Value::Object(config)).map_err(io::Error::other)?,
    )?;
    name_profiles(root, settings.name)
}

/// The command that starts `game`.
pub(crate) fn command(program: &Path, root: &Path, game: &Path) -> Command {
    with_arguments(program, arguments(root, game))
}

fn with_arguments(program: &Path, arguments: Vec<OsString>) -> Command {
    let mut command = Command::new(program);
    command.args(arguments);
    in_own_folder(&mut command, program);
    if cfg!(not(windows)) {
        // What Ryubing's own Linux launcher sets.
        command
            .env("LANG", "C.UTF-8")
            .env("DOTNET_EnableAlternateStackCheck", "1");
    }
    command
}

/// Runs Ryubing from its own folder. Otherwise it inherits Overlan's working
/// directory, which is `C:\Program Files\Overlan` after a fresh install, and
/// Ryubing refuses to start from anywhere under Program Files.
fn in_own_folder(command: &mut Command, program: &Path) {
    if let Some(folder) = program.parent().filter(|f| !f.as_os_str().is_empty()) {
        command.current_dir(folder);
    }
}

/// The option of Overlan's build that logs the speed every ten seconds.
const STATS_OPTION: &str = "--overlan-stats";

/// Ryubing's arguments to start `game` with its data in `root`.
pub(crate) fn arguments(root: &Path, game: &Path) -> Vec<OsString> {
    vec!["--root-data-dir".into(), root.into(), game.into()]
}

/// Starts `game` (the emulator's log stays in its own `Logs` folder). With
/// `stats`, Overlan's current build logs its speed for the session summary
/// (`--overlan-stats`, see `third_party/ryubing/README.md`): never for an
/// earlier build still in use while the current one downloads, nor for the
/// Linux build, which is Ryubing's own; neither knows the option.
pub(crate) fn start(program: &Path, root: &Path, game: &Path, stats: bool) -> io::Result<Child> {
    let mut arguments = arguments(root, game);
    if stats && cfg!(windows) {
        // Before the game, as Ryubing reads its options.
        arguments.insert(arguments.len() - 1, STATS_OPTION.into());
    }
    with_arguments(program, arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn template() -> Map<String, Value> {
    match serde_json::from_str(TEMPLATE) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// A configuration Ryubing will read as it is: an object of the version
/// Overlan knows.
fn usable(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) if map.get("version").and_then(Value::as_u64) == Some(CONFIG_VERSION) => {
            Some(map)
        }
        _ => None,
    }
}

/// Sets what Overlan owns in the configuration.
fn configure(config: &mut Map<String, Value>, settings: Prepare<'_>, controllers: &[String]) {
    let set = |config: &mut Map<String, Value>, key: &str, value: Value| {
        config.insert(key.to_owned(), value);
    };
    set(config, "multiplayer_mode", json!(LDN_MITM));
    set(config, "multiplayer_lan_interface_id", json!(LAN_INTERFACE));
    set(config, "multiplayer_disable_p2p", json!(false));
    set(config, "check_updates_on_start", json!(false));
    set(config, "update_checker_type", json!("Off"));
    set(config, "show_confirm_exit", json!(false));
    set(config, "enable_discord_integration", json!(false));
    // No profile picker between the game and the player.
    set(config, "skip_user_profiles", json!(true));
    let (system, interface) = if settings.spanish {
        ("LatinAmericanSpanish", "es_ES")
    } else {
        ("AmericanEnglish", "en_US")
    };
    set(config, "system_language", json!(system));
    set(config, "language_code", json!(interface));
    set(
        config,
        "audio_volume",
        json!(f64::from(settings.volume.min(100)) / 100.0),
    );

    // Player 1 is a keyboard in Ryubing's defaults; keep one there as the
    // base the controllers' mappings are made from.
    let has_keyboard = config
        .get("input_config")
        .and_then(Value::as_array)
        .is_some_and(|inputs| {
            inputs.iter().any(|input| {
                input.get("player_index") == Some(&json!("Player1"))
                    && input.get("backend") == Some(&json!("WindowKeyboard"))
            })
        });
    if !has_keyboard && let Some(inputs) = template().remove("input_config") {
        set(config, "input_config", inputs);
    }
    let mut devices = vec![json!({ "type": "Keyboard", "id": "0", "profile_name": null })];
    devices.extend(
        controllers
            .iter()
            .map(|id| json!({ "type": "Controller", "id": id, "profile_name": null })),
    );
    set(
        config,
        "player_input_assignments",
        json!([{
            "player_index": "Player1",
            "enable_dynamic_input_swap": true,
            "devices": devices,
        }]),
    );
}

/// Gives the emulator's profiles the player's name (the file exists once
/// Ryubing has run, which listing the controllers does).
fn name_profiles(root: &Path, name: &str) -> io::Result<()> {
    let name: String = name.trim().chars().take(MAX_NAME_CHARS).collect();
    let name = name.trim_end().to_owned();
    let path = root.join("system").join("Profiles.json");
    let (false, Ok(text)) = (name.is_empty(), fs::read_to_string(&path)) else {
        return Ok(());
    };
    let Ok(mut profiles) = serde_json::from_str::<Value>(&text) else {
        return Ok(());
    };
    let mut changed = false;
    if let Some(list) = profiles.get_mut("profiles").and_then(Value::as_array_mut) {
        for profile in list {
            if profile.get("name").and_then(Value::as_str) != Some(name.as_str())
                && let Some(field) = profile.get_mut("name")
            {
                *field = json!(name);
                changed = true;
            }
        }
    }
    if changed {
        write_atomic(
            &path,
            &serde_json::to_vec_pretty(&profiles).map_err(io::Error::other)?,
        )?;
    }
    Ok(())
}

/// The ids of the connected controllers, as Ryubing names them. Ryubing
/// prints them and then does not exit, so it is stopped once the list is
/// read.
fn controllers(program: &Path, root: &Path) -> io::Result<Vec<String>> {
    // Without its folder Ryubing would fall back to one of its own in the
    // user's profile.
    if !root.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no data folder"));
    }
    let mut command = Command::new(program);
    in_own_folder(&mut command, program);
    command
        .args(["--no-gui", "--list-input-ids", "--root-data-dir"])
        .arg(root)
        // Headless mode wants a game to load, even only to list.
        .arg("none")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if cfg!(not(windows)) {
        command.env("LANG", "C.UTF-8");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// No console window flashing up.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("no output"))?;
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let ids = read_list(&lines);
    let _ = child.kill();
    let _ = child.wait();
    // "0" is the keyboard, assigned anyway.
    Ok(ids?.into_iter().filter(|id| id != "0").collect())
}

/// Reads the listed ids from Ryubing's output lines: waits for the list
/// to start, then takes ids until another line or a pause.
fn read_list(lines: &mpsc::Receiver<String>) -> io::Result<Vec<String>> {
    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "the controller list did not come");
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let line = lines.recv_timeout(left).map_err(|_| timed_out())?;
        if line.contains("Input Ids:") {
            break;
        }
    }
    let mut ids = Vec::new();
    while let Ok(line) = lines.recv_timeout(LIST_PAUSE) {
        match parse_id(&line) {
            Some(id) => ids.push(id),
            None => break,
        }
    }
    Ok(ids)
}

/// The id in a listed line: `... Load: - 0-00000003-045e-0000-e002-000000007200 ("Xbox Controller")`.
fn parse_id(line: &str) -> Option<String> {
    let (_, rest) = line.split_once(": - ")?;
    let id = rest.split_whitespace().next()?;
    (!id.is_empty()).then(|| id.to_owned())
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut partial: OsString = path.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    fs::write(&partial, bytes)?;
    fs::rename(&partial, path).inspect_err(|_| {
        let _ = fs::remove_file(&partial);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Prepare<'static> = Prepare {
        name: "Ana Lucia Torres",
        spanish: true,
        volume: 80,
    };

    #[test]
    fn the_template_is_the_version_overlan_knows() {
        assert!(usable(TEMPLATE).is_some());
        assert!(usable("{\"version\": 12}").is_none());
        assert!(usable("not json").is_none());
    }

    #[test]
    fn the_configuration_plays_over_overlan_with_every_controller() {
        let mut config = template();
        configure(&mut config, ME, &["0-0000abcd".to_owned()]);
        assert_eq!(config["multiplayer_mode"], json!(LDN_MITM));
        assert_eq!(config["multiplayer_lan_interface_id"], json!(LAN_INTERFACE));
        assert_eq!(config["update_checker_type"], json!("Off"));
        assert_eq!(config["system_language"], json!("LatinAmericanSpanish"));
        assert_eq!(config["audio_volume"], json!(0.8));
        let devices = &config["player_input_assignments"][0]["devices"];
        assert_eq!(devices[0]["type"], json!("Keyboard"));
        assert_eq!(
            devices[1],
            json!({ "type": "Controller", "id": "0-0000abcd", "profile_name": null })
        );
        assert_eq!(
            config["player_input_assignments"][0]["enable_dynamic_input_swap"],
            json!(true)
        );
    }

    #[test]
    fn a_lost_keyboard_comes_back_from_the_template() {
        let mut config = template();
        config.insert("input_config".into(), json!([]));
        configure(&mut config, ME, &[]);
        assert_eq!(config["input_config"][0]["backend"], json!("WindowKeyboard"));
    }

    #[test]
    fn listed_controllers_are_read_from_the_log_lines() {
        assert_eq!(
            parse_id("00:00:02.030 |I| Application Load: - 0 (\"All keyboards\")").as_deref(),
            Some("0")
        );
        assert_eq!(
            parse_id(
                "00:00:02.031 |I| Application Load: - 0-00000003-045e-0000-e002-000000007200 (\"Xbox\")"
            )
            .as_deref(),
            Some("0-00000003-045e-0000-e002-000000007200")
        );
        assert_eq!(parse_id("00:00:02.100 |I| Something else"), None);
    }

    #[test]
    fn the_list_ends_at_a_pause_or_another_line() -> io::Result<()> {
        let (sender, lines) = mpsc::channel();
        for line in [
            "00:00:00.600 |I| Configuration LogValueChange: GdbStubPort set to: 55555",
            "00:00:01.941 |I| Application Load: Input Ids:",
            "00:00:01.941 |I| Application Load: - 0 (\"All keyboards\")",
            "00:00:01.942 |I| Application Load: - 0-0000ab (\"Pad\")",
            "00:00:01.950 |I| Something else",
            "00:00:01.951 |I| Application Load: - 0-0000cd (\"Late\")",
        ] {
            sender.send(line.to_owned()).map_err(io::Error::other)?;
        }
        assert_eq!(read_list(&lines)?, ["0", "0-0000ab"]);
        // A pause ends a list too (Ryubing stays open after it).
        sender
            .send("x: Input Ids:".to_owned())
            .map_err(io::Error::other)?;
        sender
            .send("x: - 0 (\"All keyboards\")".to_owned())
            .map_err(io::Error::other)?;
        assert_eq!(read_list(&lines)?, ["0"]);
        Ok(())
    }

    #[test]
    fn profiles_take_the_players_name() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("overlan-ryubing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("system"))?;
        let file = root.join("system").join("Profiles.json");
        fs::write(
            &file,
            r#"{"profiles":[{"user_id":"1","name":"RyuPlayer","image":"AA=="}],"last_opened":"1"}"#,
        )?;
        name_profiles(&root, "Ana Lucia Torres")?;
        let saved: Value = serde_json::from_str(&fs::read_to_string(&file)?).map_err(io::Error::other)?;
        assert_eq!(saved["profiles"][0]["name"], json!("Ana Lucia"));
        assert_eq!(saved["profiles"][0]["image"], json!("AA=="));
        fs::remove_dir_all(&root)
    }

    /// Prepares a scratch folder with the real Ryubing in
    /// `OVERLAN_TEST_RYUBING`.
    #[test]
    #[ignore = "needs Ryubing installed"]
    #[allow(clippy::print_stdout)] // a report for the person running it
    fn real_prepare() -> io::Result<()> {
        let Some(program) = std::env::var_os("OVERLAN_TEST_RYUBING").map(PathBuf::from) else {
            panic!("set OVERLAN_TEST_RYUBING");
        };
        let root = std::env::temp_dir().join(format!("overlan-ryubing-real-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        assert!(controllers(&program, &root.join("missing")).is_err());
        fs::create_dir_all(&root)?;
        println!("controllers: {:?}", controllers(&program, &root));
        prepare(&program, &root, ME)?;
        let config: Value =
            serde_json::from_str(&fs::read_to_string(root.join("Config.json"))?).map_err(io::Error::other)?;
        println!(
            "lan: {} {}",
            config["multiplayer_mode"], config["multiplayer_lan_interface_id"]
        );
        println!("players: {}", config["player_input_assignments"]);
        println!(
            "profiles: {:?}",
            fs::read_to_string(root.join("system").join("Profiles.json"))
                .ok()
                .map(|t| t.len())
        );
        fs::remove_dir_all(&root)
    }

    #[test]
    fn ryubing_runs_from_its_own_folder() {
        let program = Path::new("components").join("ryujinx").join("Ryujinx.exe");
        let command = command(&program, Path::new("root"), Path::new("Kart.nsp"));
        assert_eq!(command.get_current_dir(), program.parent());
    }

    #[test]
    fn the_game_starts_in_overlans_folder() {
        let args = arguments(Path::new("root"), Path::new("Kart.nsp"));
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--root-data-dir", "root", "Kart.nsp"]);
    }
}
