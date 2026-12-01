//! Overlan Play's own settings, edited from the app: the same file the
//! player reads and writes from its in-game menu (`play-settings.json`).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// How the shared picture is encoded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Quality {
    /// Adapts to each friend's connection.
    #[default]
    Auto,
    High,
    Medium,
    /// Fewer bits and 30 pictures a second, for weak connections.
    Low,
}

impl Quality {
    pub(crate) const ALL: [Self; 4] = [Self::Auto, Self::High, Self::Medium, Self::Low];
}

/// The player's settings. Unknown fields are kept out; missing ones take
/// their defaults, as in the player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PlaySettings {
    /// 0 to 100.
    pub(crate) volume: u8,
    pub(crate) muted: bool,
    pub(crate) quality: Quality,
    /// The players and their ping stay on screen while playing.
    pub(crate) show_players: bool,
}

impl Default for PlaySettings {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            quality: Quality::Auto,
            show_players: true,
        }
    }
}

impl PlaySettings {
    /// Reads the settings; anything missing or damaged gives the defaults.
    pub(crate) fn load(data: &Path) -> Self {
        std::fs::read(super::launch::settings_file(data))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .map(|mut settings| {
                settings.volume = settings.volume.min(100);
                settings
            })
            .unwrap_or_default()
    }

    /// Writes the settings through a temporary file.
    pub(crate) fn store(&self, data: &Path) -> std::io::Result<()> {
        let path = super::launch::settings_file(data);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temporary = path.with_extension("tmp");
        std::fs::write(
            &temporary,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(&temporary, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_survive_damage() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("overlan-play-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(PlaySettings::load(&dir), PlaySettings::default());
        let settings = PlaySettings {
            volume: 40,
            muted: true,
            quality: Quality::Low,
            show_players: false,
        };
        settings.store(&dir)?;
        assert_eq!(PlaySettings::load(&dir), settings);
        std::fs::write(super::super::launch::settings_file(&dir), b"{ nope")?;
        assert_eq!(PlaySettings::load(&dir), PlaySettings::default());
        std::fs::remove_dir_all(&dir)
    }

    #[test]
    fn the_file_matches_the_players_format() {
        let text = serde_json::to_string(&PlaySettings::default()).unwrap_or_default();
        assert_eq!(
            text,
            r#"{"volume":100,"muted":false,"quality":"auto","show_players":true}"#
        );
    }
}
