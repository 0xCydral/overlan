//! Texts shown to the user, in English and Spanish.
//!
//! The language follows the Windows display language: Spanish for any
//! Spanish locale, English otherwise.

use std::path::Path;

/// Language of the dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// English (the default).
    En,
    /// Spanish.
    Es,
}

/// Primary language identifier of Spanish (`LANG_SPANISH`).
const LANG_SPANISH: u16 = 0x0a;

impl Lang {
    /// Chooses the language from a Windows `LANGID` (as returned by
    /// `GetUserDefaultUILanguage`): the low ten bits are the primary
    /// language, the rest the region.
    pub fn from_langid(langid: u16) -> Self {
        if langid & 0x03ff == LANG_SPANISH {
            Self::Es
        } else {
            Self::En
        }
    }

    /// Title of every dialog.
    pub fn title(self) -> &'static str {
        match self {
            Self::En => "Overlan Setup",
            Self::Es => "Instalador de Overlan",
        }
    }

    /// Asks whether to install or update.
    pub fn confirm_install(self, updating: bool, version: &str) -> String {
        match (self, updating) {
            (Self::En, false) => format!(
                "Install Overlan {version}?\n\nThis installs the app and the background service that \
                 creates your virtual network."
            ),
            (Self::En, true) => {
                format!("Update Overlan to version {version}?\n\nYour network and settings are kept.")
            }
            (Self::Es, false) => format!(
                "¿Instalar Overlan {version}?\n\nSe instalan la aplicación y el servicio en segundo \
                 plano que crea tu red virtual."
            ),
            (Self::Es, true) => {
                format!("¿Actualizar Overlan a la versión {version}?\n\nTu red y tus ajustes se conservan.")
            }
        }
    }

    /// Installation finished.
    pub fn installed(self, updated: bool) -> &'static str {
        match (self, updated) {
            (Self::En, false) => {
                "Overlan was installed.\n\nIt opens now; you will find it in the Start menu."
            }
            (Self::En, true) => "Overlan was updated.\n\nIt opens now.",
            (Self::Es, false) => "Overlan se instaló.\n\nSe abre ahora; lo encontrarás en el menú Inicio.",
            (Self::Es, true) => "Overlan se actualizó.\n\nSe abre ahora.",
        }
    }

    /// Installation failed.
    pub fn install_failed(self, reason: &str, log: &Path) -> String {
        match self {
            Self::En => format!(
                "Overlan could not be installed.\n\n{reason}\n\nDetails: {}",
                log.display()
            ),
            Self::Es => format!(
                "No se pudo instalar Overlan.\n\n{reason}\n\nDetalles: {}",
                log.display()
            ),
        }
    }

    /// Asks whether to remove Overlan.
    pub fn confirm_uninstall(self) -> &'static str {
        match self {
            Self::En => "Uninstall Overlan?",
            Self::Es => "¿Desinstalar Overlan?",
        }
    }

    /// Asks whether to delete the network data too. The default answer is no.
    pub fn confirm_purge(self) -> &'static str {
        match self {
            Self::En => {
                "Also delete your network data (your identity in the network and your settings)?\n\n\
                 Choose No to keep it: installing Overlan again brings you back to your network. \
                 Choose Yes to delete it for good; the network owner would lose the owner key."
            }
            Self::Es => {
                "¿Borrar también los datos de tu red (tu identidad en la red y tus ajustes)?\n\n\
                 Elige No para conservarlos: al instalar Overlan de nuevo vuelves a tu red. \
                 Elige Sí para borrarlos para siempre; el dueño de la red perdería la clave de dueño."
            }
        }
    }

    /// Removal finished.
    pub fn uninstalled(self, purged: bool) -> &'static str {
        match (self, purged) {
            (Self::En, false) => "Overlan was uninstalled. Your network data was kept.",
            (Self::En, true) => "Overlan was uninstalled, including its data.",
            (Self::Es, false) => "Overlan se desinstaló. Los datos de tu red se conservaron.",
            (Self::Es, true) => "Overlan se desinstaló, junto con sus datos.",
        }
    }

    /// Removal failed.
    pub fn uninstall_failed(self, reason: &str, log: &Path) -> String {
        match self {
            Self::En => format!(
                "Overlan could not be uninstalled.\n\n{reason}\n\nDetails: {}",
                log.display()
            ),
            Self::Es => format!(
                "No se pudo desinstalar Overlan.\n\n{reason}\n\nDetalles: {}",
                log.display()
            ),
        }
    }

    /// The installer was built without the files it installs.
    pub fn no_payload(self) -> &'static str {
        match self {
            Self::En => {
                "This installer does not contain the Overlan files. Download Overlan-Setup.exe again."
            }
            Self::Es => {
                "Este instalador no contiene los archivos de Overlan. Descarga Overlan-Setup.exe de nuevo."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows LANGIDs: primary language | (sublanguage << 10).
    const ENGLISH_US: u16 = 0x0409;
    const ENGLISH_UK: u16 = 0x0809;
    const SPANISH_SPAIN: u16 = 0x0c0a;
    const SPANISH_MEXICO: u16 = 0x080a;
    const SPANISH_US: u16 = 0x540a;
    const GERMAN: u16 = 0x0407;
    const CATALAN: u16 = 0x0403;

    #[test]
    fn spanish_in_every_region() {
        for id in [SPANISH_SPAIN, SPANISH_MEXICO, SPANISH_US, 0x000a] {
            assert_eq!(Lang::from_langid(id), Lang::Es, "{id:#06x}");
        }
    }

    #[test]
    fn everything_else_is_english() {
        for id in [ENGLISH_US, ENGLISH_UK, GERMAN, CATALAN, 0] {
            assert_eq!(Lang::from_langid(id), Lang::En, "{id:#06x}");
        }
    }

    #[test]
    fn texts_exist_in_both_languages_and_carry_their_values() {
        for lang in [Lang::En, Lang::Es] {
            assert_ne!(lang.title(), "");
            assert!(lang.confirm_install(false, "1.2.3").contains("1.2.3"));
            assert!(lang.confirm_install(true, "1.2.3").contains("1.2.3"));
            let failure = lang.install_failed("because", Path::new("log.txt"));
            assert!(failure.contains("because") && failure.contains("log.txt"));
            let failure = lang.uninstall_failed("because", Path::new("log.txt"));
            assert!(failure.contains("because") && failure.contains("log.txt"));
            for flag in [false, true] {
                assert_ne!(lang.installed(flag), "");
                assert_ne!(lang.uninstalled(flag), "");
            }
        }
    }

    #[test]
    fn languages_differ() {
        assert_ne!(Lang::En.confirm_uninstall(), Lang::Es.confirm_uninstall());
        assert_eq!(Lang::En.confirm_uninstall(), "Uninstall Overlan?");
    }
}
