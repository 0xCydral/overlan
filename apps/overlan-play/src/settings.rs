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
    /// A shared screen's pictures are enlarged by the graphics card's own AI
    /// where it has one.
    pub(crate) enhance: bool,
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
    /// The player's own fields as last read or written: a save writes only
    /// those that changed since (see [`Self::store`]).
    #[serde(skip)]
    pub(crate) saved: Saved,
}

/// See [`Settings::saved`]. Not a setting itself: it never makes two
/// settings differ.
#[derive(Debug, Clone, Default)]
pub(crate) struct Saved(serde_json::Map<String, serde_json::Value>);

impl PartialEq for Saved {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Saved {}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            quality: Quality::Auto,
            watch_quality: Preference::Auto,
            enhance: true,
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
            saved: Saved::default(),
        }
    }
}

impl Settings {
    /// The settings in `path`, or the defaults when there are none. In a
    /// damaged file only what cannot be read takes its default, and a copy
    /// of the file stays beside it (`.damaged`).
    pub(crate) fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let mut settings = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "the settings are damaged: using the defaults for what cannot be read");
                let mut copy = path.as_os_str().to_owned();
                copy.push(".damaged");
                if let Err(error) = std::fs::write(&copy, &bytes) {
                    tracing::warn!(%error, "the damaged settings could not be copied");
                }
                Self::readable(&bytes)
            }),
            Err(_) => Self::default(),
        }
        .clamped();
        settings.saved = Saved(settings.own().unwrap_or_default());
        settings
    }

    /// The settings of a damaged file, field by field: the defaults for the
    /// ones that cannot be read.
    fn readable(bytes: &[u8]) -> Self {
        type Fields = serde_json::Map<String, serde_json::Value>;
        let read = |fields: &Fields| serde_json::from_value::<Self>(fields.clone().into()).ok();
        let mut fields = serde_json::from_slice::<Fields>(bytes).unwrap_or_default();
        fields.retain(|name, value| read(&Fields::from_iter([(name.clone(), value.clone())])).is_some());
        read(&fields).unwrap_or_default()
    }

    /// The fields that are this player's (not the app's), as in the file.
    fn own(&self) -> std::io::Result<serde_json::Map<String, serde_json::Value>> {
        let own = Self {
            others: serde_json::Map::new(),
            ..self.clone()
        };
        match serde_json::to_value(&own).map_err(std::io::Error::other)? {
            serde_json::Value::Object(fields) => Ok(fields),
            _ => Err(std::io::Error::other("the settings are not an object")),
        }
    }

    fn clamped(mut self) -> Self {
        self.volume = self.volume.min(100);
        self
    }

    /// Writes the settings to `path` (through a temporary file, so a crash
    /// never leaves half a file). Only what changed here is written: the rest
    /// is taken from the file as it is now, since the app may have changed it
    /// meanwhile.
    pub(crate) fn store(&mut self, path: &Path) {
        let result = (|| -> std::io::Result<_> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let own = self.own()?;
            let now = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Map<_, _>>(&bytes).ok());
            let file = if let Some(mut file) = now {
                let changed = own
                    .iter()
                    .filter(|(name, value)| self.saved.0.get(*name) != Some(*value));
                file.extend(changed.map(|(name, value)| (name.clone(), value.clone())));
                file
            } else {
                let mut file = self.others.clone();
                file.extend(own.clone());
                file
            };
            let temporary: PathBuf = path.with_extension("tmp");
            std::fs::write(
                &temporary,
                serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?,
            )?;
            std::fs::rename(&temporary, path)?;
            Ok(own)
        })();
        match result {
            Ok(own) => self.saved = Saved(own),
            Err(error) => tracing::warn!(%error, "the settings could not be saved"),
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
        let mut settings = Settings {
            volume: 40,
            muted: true,
            quality: Quality::Low,
            watch_quality: Preference::Saver,
            enhance: false,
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
            saved: Saved::default(),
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
        assert!(
            Settings::load(Some(&path)).enhance,
            "older settings enhance a friend's game"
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

    /// A file of its own for one test, holding `text`.
    fn file(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("overlan-play-settings-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let path = dir.join("play.json");
        std::fs::write(&path, text).unwrap_or_else(|e| panic!("{e}"));
        path
    }

    fn json(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap_or_default()).unwrap_or_default()
    }

    #[test]
    fn a_save_keeps_what_the_app_changed_meanwhile() {
        let path = file(
            "meanwhile",
            r#"{"volume":30,"show_players":true,"game_players":{"nes/contra":3}}"#,
        );
        let mut settings = Settings::load(Some(&path));
        // The app, while the game runs.
        std::fs::write(
            &path,
            r#"{"volume":30,"show_players":false,"filters":{"nes":"crt"},"game_players":{"nes/contra":4},"disabled_dlc":["01"]}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        settings.volume = 80;
        settings.store(&path);
        let saved = json(&path);
        assert_eq!(saved["volume"], 80);
        assert_eq!(saved["game_players"]["nes/contra"], 4);
        assert_eq!(saved["disabled_dlc"][0], "01");
        assert_eq!(saved["show_players"], false, "not changed in the game");
        assert_eq!(saved["filters"]["nes"], "crt");
        // A change taken back later is a change too.
        settings.volume = 30;
        settings.store(&path);
        assert_eq!(json(&path)["volume"], 30);
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn one_wrong_value_costs_only_itself() {
        let text = r#"{"volume":30,"quality":"from the future","pad_mappings":{"03":"03,Pad,a:b1"},"key_bindings":{"south":"KeyN"},"game_players":{"nes/contra":3}}"#;
        let path = file("wrong", text);
        let mut settings = Settings::load(Some(&path));
        assert_eq!(settings.volume, 30);
        assert_eq!(settings.pad_mappings.len(), 1);
        assert_eq!(settings.quality, Quality::Auto);
        assert!(settings.key_bindings.is_empty());
        settings.volume = 80;
        settings.store(&path);
        let saved = json(&path);
        assert_eq!(saved["pad_mappings"]["03"], "03,Pad,a:b1");
        assert_eq!(saved["game_players"]["nes/contra"], 3);
        assert_eq!(saved["volume"], 80);
        // The file as it was stays beside it.
        let copy = path.with_extension("json.damaged");
        assert_eq!(std::fs::read_to_string(copy).unwrap_or_default(), text);
        let _ = path.parent().map(std::fs::remove_dir_all);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_put_aside_before_it_is_replaced() {
        let text = r#"{"volume":30 "pad_mappings":{"03":"03,Pad,a:b1"}}"#;
        let path = file("broken", text);
        let mut settings = Settings::load(Some(&path));
        settings.volume = 80;
        settings.store(&path);
        assert_eq!(Settings::load(Some(&path)).volume, 80);
        let copy = path.with_extension("json.damaged");
        assert_eq!(std::fs::read_to_string(copy).unwrap_or_default(), text);
        let _ = path.parent().map(std::fs::remove_dir_all);
    }
}
