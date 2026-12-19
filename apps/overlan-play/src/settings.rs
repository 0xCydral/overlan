//! The player's own settings, kept between games: sound volume, the shared
//! picture's quality and whether the ping and every player's frames per
//! second are shown.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filter::Filter;
use crate::share::preference::Preference;
use crate::share::quality::Quality;

/// Settings the player changes from the in-game menu.
#[allow(clippy::struct_excessive_bools)] // one switch per menu entry
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    /// Sound volume, 0 to 100.
    pub(crate) volume: u8,
    /// Sound off (the volume is kept for when it comes back).
    pub(crate) muted: bool,
    /// The quality of a shared screen.
    pub(crate) quality: Quality,
    /// The quality this player asks for when watching a shared screen.
    pub(crate) watch_quality: Preference,
    /// Players and their ping stay on screen while playing together.
    pub(crate) show_players: bool,
    /// Every player's frames per second stay on screen while playing
    /// together.
    pub(crate) show_fps: bool,
    /// Run-ahead (see `runahead.rs`): consoles that allow it show the
    /// picture a frame ahead, so the game answers the buttons sooner.
    pub(crate) run_ahead: bool,
    /// The advanced "stats for nerds" panel (see `nerd.rs`), hidden unless
    /// turned on.
    pub(crate) nerd: bool,
    /// The panel shows only the essentials.
    pub(crate) nerd_compact: bool,
    /// The buttons the player set for a controller ("Configurar mando"), by
    /// the controller model's GUID: SDL mapping strings.
    pub(crate) pad_mappings: BTreeMap<String, String>,
    /// The keys the player gave to the keyboard's actions, by action name
    /// (empty while the keyboard keeps its original layout).
    pub(crate) key_bindings: BTreeMap<String, Vec<String>>,
    /// The picture filter the player chose, by console id (`filter::VIEWER`
    /// for a shared screen); a console not here has its default.
    pub(crate) filters: BTreeMap<String, Filter>,
    /// Fields only the app knows (the numbers of players it keeps per game),
    /// written back untouched.
    #[serde(flatten)]
    pub(crate) others: serde_json::Map<String, serde_json::Value>,
    /// How this player holds the Wii remote.
    pub(crate) wiimote_style: crate::wiimote::Style,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            quality: Quality::Auto,
            watch_quality: Preference::Auto,
            show_players: true,
            show_fps: true,
            run_ahead: true,
            nerd: false,
            nerd_compact: false,
            pad_mappings: BTreeMap::new(),
            key_bindings: BTreeMap::new(),
            filters: BTreeMap::new(),
            others: serde_json::Map::new(),
            wiimote_style: crate::wiimote::Style::default(),
        }
    }
}

impl Settings {
    /// The settings in `path`, or the defaults when there are none (or
    /// they cannot be read).
    pub(crate) fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes).map_or_else(
                |error| {
                    tracing::warn!(%error, "the settings are damaged: using the defaults");
                    Self::default()
                },
                Self::clamped,
            ),
            Err(_) => Self::default(),
        }
    }

    fn clamped(mut self) -> Self {
        self.volume = self.volume.min(100);
        self
    }

    /// Writes the settings to `path` (through a temporary file, so a crash
    /// never leaves half a file).
    pub(crate) fn store(&self, path: &Path) {
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let temporary: PathBuf = path.with_extension("tmp");
            std::fs::write(
                &temporary,
                serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
            )?;
            std::fs::rename(&temporary, path)
        })();
        if let Err(error) = result {
            tracing::warn!(%error, "the settings could not be saved");
        }
    }

    /// The filter for the console (or viewer) of `key`.
    pub(crate) fn filter(&self, key: &str) -> Filter {
        self.filters
            .get(key)
            .copied()
            .unwrap_or_else(|| Filter::default_for(key))
    }

    /// The volume as a gain, 0.0 to 1.0.
    pub(crate) fn gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            f32::from(self.volume.min(100)) / 100.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_damage() {
        let dir = std::env::temp_dir().join(format!("overlan-play-settings-{}", std::process::id()));
        let path = dir.join("play.json");
        let settings = Settings {
            volume: 40,
            muted: true,
            quality: Quality::Low,
            watch_quality: Preference::Saver,
            show_players: false,
            show_fps: false,
            run_ahead: false,
            nerd: true,
            nerd_compact: true,
            pad_mappings: BTreeMap::from([(
                "0300aaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                "0300aaaaaaaaaaaaaaaaaaaaaaaaaaaa,Pad,a:b1".to_owned(),
            )]),
            key_bindings: BTreeMap::from([("East".to_owned(), vec!["KeyC".to_owned()])]),
            filters: BTreeMap::from([("nes".to_owned(), Filter::Crt)]),
            others: serde_json::Map::from_iter([(
                "game_players".to_owned(),
                serde_json::json!({"nes/contra": 3}),
            )]),
            wiimote_style: crate::wiimote::Style::Sideways,
        };
        settings.store(&path);
        assert_eq!(Settings::load(Some(&path)), settings);
        std::fs::write(&path, b"{ not json").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(Settings::load(Some(&path)), Settings::default());
        std::fs::write(&path, br#"{"volume": 250}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(Settings::load(Some(&path)).volume, 100);
        assert!(
            Settings::load(Some(&path)).show_fps,
            "older settings show the speeds"
        );
        assert_eq!(
            Settings::load(Some(&path)).watch_quality,
            Preference::Auto,
            "older settings let the host decide"
        );
        assert!(
            Settings::load(Some(&path)).run_ahead,
            "older settings keep run-ahead on"
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Settings::load(Some(&path)).filter("n64"), Filter::Smooth);
        assert_eq!(Settings::default().filter("nes"), Filter::Original);
        assert!((Settings::default().gain() - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn what_only_the_app_keeps_survives_a_save() {
        let dir = std::env::temp_dir().join(format!("overlan-play-settings-app-{}", std::process::id()));
        let path = dir.join("play.json");
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(&path, br#"{"volume":30,"game_players":{"nes/contra":3}}"#)
            .unwrap_or_else(|e| panic!("{e}"));
        let mut settings = Settings::load(Some(&path));
        settings.volume = 80;
        settings.store(&path);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.contains("nes/contra"), "{text}");
        assert!(text.contains(r#""volume": 80"#), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
