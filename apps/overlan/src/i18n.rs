//! Typed translation catalog.
//!
//! Every user-visible string is a [`Key`]. The catalog is declared once by
//! the `catalog!` macro with an English and a Spanish text per key, so a
//! missing translation is a compile error. Texts may contain `{name}`
//! placeholders that [`Lang::tf`] fills in; the tests verify that both
//! languages use the same placeholders.

use overlan_ipc::FailureCode;
use serde::{Deserialize, Serialize};

/// A language the interface is available in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Lang {
    /// English.
    #[default]
    En,
    /// Spanish.
    Es,
}

impl Lang {
    /// Every language, in the order shown in the language picker.
    pub(crate) const ALL: [Self; 2] = [Self::En, Self::Es];

    /// The name of the language in that language.
    #[must_use]
    pub(crate) const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Espa\u{f1}ol",
        }
    }

    /// Maps a locale tag such as `es-MX`, `es_ES.UTF-8` or `en-US` to a
    /// supported language.
    #[must_use]
    pub(crate) fn from_locale(tag: &str) -> Option<Self> {
        let primary = tag.split(['-', '_', '.']).next()?.to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            _ => None,
        }
    }

    /// The language to use when the user has not chosen one: the
    /// `OVERLAN_LANG` environment variable (development override), then the
    /// operating system locale, then English.
    #[must_use]
    pub(crate) fn detect() -> Self {
        std::env::var("OVERLAN_LANG")
            .ok()
            .and_then(|tag| Self::from_locale(&tag))
            .or_else(|| sys_locale::get_locale().and_then(|tag| Self::from_locale(&tag)))
            .unwrap_or_default()
    }

    /// The text of `key` in this language.
    #[must_use]
    pub(crate) const fn t(self, key: Key) -> &'static str {
        match self {
            Self::En => key.en(),
            Self::Es => key.es(),
        }
    }

    /// The text of `key` with every `{name}` placeholder replaced by the
    /// value paired with `name` in `args`.
    #[must_use]
    pub(crate) fn tf(self, key: Key, args: &[(&str, &str)]) -> String {
        fill(self.t(key), args)
    }

    /// The user-facing explanation of a failure code.
    #[must_use]
    pub(crate) const fn failure(self, code: FailureCode) -> &'static str {
        self.t(failure_key(code))
    }
}

/// Replaces `{name}` placeholders in `template`. Unknown placeholders are
/// left untouched.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// The catalog entry that explains `code`.
#[must_use]
pub(crate) const fn failure_key(code: FailureCode) -> Key {
    match code {
        FailureCode::InvalidCode => Key::FailInvalidCode,
        FailureCode::CodeRejected => Key::FailCodeRejected,
        FailureCode::Unreachable => Key::FailUnreachable,
        FailureCode::NotJoined => Key::FailNotJoined,
        FailureCode::Offline => Key::FailOffline,
        FailureCode::Forbidden => Key::FailForbidden,
        FailureCode::NotFound => Key::FailNotFound,
        FailureCode::InvalidInput => Key::FailInvalidInput,
        FailureCode::AdapterFailed => Key::FailAdapterFailed,
        FailureCode::UpdateCheckFailed => Key::FailUpdateCheck,
        FailureCode::NoUpdate => Key::FailNoUpdate,
        FailureCode::UpdateFailed => Key::FailUpdateFailed,
        FailureCode::Busy => Key::FailBusy,
        FailureCode::Internal => Key::FailInternal,
    }
}

macro_rules! catalog {
    ($($key:ident => ($en:expr, $es:expr),)+) => {
        /// A translatable string. Each variant is documented with its
        /// English text, which is prose, not code.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[allow(clippy::doc_markdown)]
        pub(crate) enum Key {
            $(
                #[doc = $en]
                $key,
            )+
        }

        impl Key {
            /// Every key, for completeness tests.
            #[cfg(test)]
            pub(crate) const ALL: &'static [Self] = &[$(Self::$key),+];

            const fn en(self) -> &'static str {
                match self {
                    $(Self::$key => $en,)+
                }
            }

            const fn es(self) -> &'static str {
                match self {
                    $(Self::$key => $es,)+
                }
            }
        }
    };
}

catalog! {
    // General
    Cancel => ("Cancel", "Cancelar"),
    Save => ("Save", "Guardar"),
    Copied => ("Copied", "Copiado"),
    Dismiss => ("Dismiss", "Cerrar"),
    Refresh => ("Refresh", "Actualizar"),
    LanguageLabel => ("Language", "Idioma"),
    ServiceLost => (
        "Lost contact with the Overlan service.",
        "Se perdi\u{f3} el contacto con el servicio de Overlan."
    ),

    // Service unavailable
    UnavailableTitle => (
        "The Overlan service is not running",
        "El servicio de Overlan no est\u{e1} en ejecuci\u{f3}n"
    ),
    UnavailableBody => (
        "Overlan uses a small background service to manage your virtual network. It starts with your computer. If this message stays, restart your computer or reinstall Overlan.",
        "Overlan usa un peque\u{f1}o servicio en segundo plano para gestionar tu red virtual. Se inicia junto con el equipo. Si este mensaje no desaparece, reinicia el equipo o reinstala Overlan."
    ),
    IncompatibleTitle => ("Incompatible versions", "Versiones incompatibles"),
    IncompatibleBody => (
        "The Overlan service and this app are different versions. Update Overlan to the latest version.",
        "El servicio y la aplicaci\u{f3}n de Overlan son de versiones distintas. Actualiza Overlan a la \u{fa}ltima versi\u{f3}n."
    ),
    LinkFailedTitle => (
        "Cannot talk to the service",
        "No se puede hablar con el servicio"
    ),
    LinkFailedBody => (
        "The connection to the background service failed unexpectedly. Overlan keeps trying automatically.",
        "La conexi\u{f3}n con el servicio en segundo plano fall\u{f3} de forma inesperada. Overlan sigue intent\u{e1}ndolo autom\u{e1}ticamente."
    ),
    Reconnecting => ("Trying to reconnect\u{2026}", "Reintentando la conexi\u{f3}n\u{2026}"),

    // Onboarding
    OnboardTitle => ("Join your network", "\u{da}nete a tu red"),
    OnboardLead => (
        "Play LAN games with your friends, wherever they are. Paste the invite code the network owner sent you.",
        "Juega en red local con tus amigos, est\u{e9}n donde est\u{e9}n. Pega el c\u{f3}digo de invitaci\u{f3}n que te envi\u{f3} el propietario de la red."
    ),
    OnboardCodeLabel => ("Invite code", "C\u{f3}digo de invitaci\u{f3}n"),
    OnboardCodeHint => ("It starts with OVL1-", "Empieza por OVL1-"),
    OnboardCodePlaceholder => ("OVL1-\u{2026}", "OVL1-\u{2026}"),
    OnboardNameLabel => ("Your name", "Tu nombre"),
    OnboardNameHint => (
        "How your friends will see you (up to 32 characters).",
        "As\u{ed} te ver\u{e1}n tus amigos (hasta 32 caracteres)."
    ),
    OnboardNamePlaceholder => ("For example: Ana", "Por ejemplo: Ana"),
    OnboardJoin => ("Join", "Unirme"),
    OnboardJoining => ("Joining\u{2026}", "Conectando\u{2026}"),
    OnboardOwnerToggle => (
        "I'm creating this network (owner code)",
        "Estoy creando esta red (c\u{f3}digo de propietario)"
    ),
    OnboardOwnerHint => (
        "Use this only with the setup code you got when installing the server.",
        "Util\u{ed}zalo solo con el c\u{f3}digo de configuraci\u{f3}n que obtuviste al instalar el servidor."
    ),
    ErrCodeEmpty => ("Paste your invite code.", "Pega tu c\u{f3}digo de invitaci\u{f3}n."),
    ErrCodeFormat => (
        "That doesn't look like an Overlan invite code. It starts with OVL1-.",
        "Eso no parece un c\u{f3}digo de invitaci\u{f3}n de Overlan. Empieza por OVL1-."
    ),
    ErrNameEmpty => ("Enter a name.", "Escribe un nombre."),
    ErrNameTooLong => ("Use 32 characters at most.", "Usa 32 caracteres como m\u{e1}ximo."),

    // Status and header
    StatusOnline => ("Online", "En l\u{ed}nea"),
    StatusConnecting => ("Connecting\u{2026}", "Conectando\u{2026}"),
    StatusOffline => ("Offline", "Desconectado"),
    PowerConnect => ("Connect", "Conectar"),
    PowerDisconnect => ("Disconnect", "Desconectar"),
    PowerCancel => ("Cancel connecting", "Cancelar la conexi\u{f3}n"),
    RoleOwner => ("Owner", "Propietario"),
    RoleMember => ("Member", "Miembro"),
    CopyAddress => ("Copy your address", "Copiar tu direcci\u{f3}n"),
    ServerLabel => ("Server", "Servidor"),
    Measuring => ("Measuring\u{2026}", "Midiendo\u{2026}"),
    QualityTip => (
        "Latency and packet loss between your computer and the server. Lag in a game is roughly your ping plus the host's.",
        "Latencia y p\u{e9}rdida de paquetes entre tu equipo y el servidor. El lag en una partida es m\u{e1}s o menos tu ping m\u{e1}s el de quien hostea."
    ),
    TransportUdp => ("UDP", "UDP"),
    TransportUdpTip => (
        "Fast connection: your traffic uses UDP, the best option for games.",
        "Conexi\u{f3}n r\u{e1}pida: tu tr\u{e1}fico usa UDP, lo ideal para jugar."
    ),
    TransportTcp => ("TCP fallback", "TCP de respaldo"),
    TransportTcpTip => (
        "Your network blocks UDP, so Overlan falls back to TCP. It works, with a bit more lag.",
        "Tu red bloquea UDP, as\u{ed} que Overlan usa TCP. Funciona, con algo m\u{e1}s de lag."
    ),
    ProblemTitle => ("Something needs attention", "Algo requiere tu atenci\u{f3}n"),

    // Members
    MembersOnline => ("Online", "En l\u{ed}nea"),
    MembersOffline => ("Offline", "Desconectados"),
    PathDirect => ("Direct", "Directo"),
    PathDirectTip => (
        "Connected straight to this player: the fastest path right now.",
        "Conectado directamente con este jugador: el camino m\u{e1}s r\u{e1}pido ahora."
    ),
    PathRelay => ("Relay", "Relay"),
    PathRelayTip => (
        "Traffic goes through the server: it is the fastest path right now, or no direct one is available.",
        "El tr\u{e1}fico pasa por el servidor: es el camino m\u{e1}s r\u{e1}pido ahora, o no hay uno directo."
    ),
    PathShortcut => ("Shortcut", "Atajo"),
    PathShortcutTip => (
        "Traffic goes through another member's connection, which reaches this player faster than the other paths.",
        "El tr\u{e1}fico pasa por la conexi\u{f3}n de otro miembro, que llega a este jugador m\u{e1}s r\u{e1}pido que los otros caminos."
    ),
    LastSeen => ("seen {ago}", "visto {ago}"),
    PathVia => ("Shortcut via {name}", "Atajo por {name}"),
    PathRelayLong => ("Relay (server)", "Relay (servidor)"),
    ReasonMeasuring => ("Measuring every path to pick the fastest.", "Midiendo cada camino para elegir el m\u{e1}s r\u{e1}pido."),
    ReasonOnly => ("The only path that works right now.", "Es el \u{fa}nico camino que funciona ahora."),
    ReasonFastest => ("The fastest path: no other one is clearly faster.", "El camino m\u{e1}s r\u{e1}pido: ning\u{fa}n otro es claramente mejor."),
    ReasonSwitched => ("Moved here because it was clearly faster.", "Se cambi\u{f3} aqu\u{ed} porque era claramente m\u{e1}s r\u{e1}pido."),
    ReasonReplaced => ("Moved here because the previous path stopped working.", "Se cambi\u{f3} aqu\u{ed} porque el camino anterior dej\u{f3} de funcionar."),
    ReasonConfirming => ("{path} looks faster. Confirming: {count} of {needed} checks.", "{path} parece m\u{e1}s r\u{e1}pido. Confirmando: {count} de {needed} pruebas."),
    ReasonHolding => ("{path} is faster. Switching in {secs} s, so the connection does not jump back and forth.", "{path} es m\u{e1}s r\u{e1}pido. Cambia en {secs} s, para que la conexi\u{f3}n no salte de un camino a otro."),
    RacingNote => ("Game packets also travel the second path; the first copy to arrive is used.", "Los paquetes del juego tambi\u{e9}n viajan por el segundo camino; se usa la primera copia en llegar."),
    DetailPaths => ("Paths", "Caminos"),
    DetailDirect => ("Direct connection", "Conexi\u{f3}n directa"),
    RoleInUse => ("In use", "En uso"),
    RoleCopies => ("Copies", "Copias"),
    RoleStandby => ("Standby", "En espera"),
    PathDead => ("Not responding", "No responde"),
    DirectOpen => ("Open", "Abierta"),
    DirectPunching => ("Opening\u{2026}", "Abriendo\u{2026}"),
    DirectManyDoors => ("Opening through a strict router (attempt {n})", "Abriendo a trav\u{e9}s de un router estricto (intento {n})"),
    DirectRetrying => ("Not open. Next try in {secs} s", "No abierta. Pr\u{f3}ximo intento en {secs} s"),
    DirectBothStrict => ("Not possible: both routers are strict", "No es posible: ambos routers son estrictos"),
    DirectUnavailable => ("Not available", "No disponible"),
    StatLoss => ("Loss", "P\u{e9}rdida"),
    StatTransport => ("Connection", "Conexi\u{f3}n"),
    StatJitter => ("Jitter", "Variaci\u{f3}n"),
    StatScore => ("Score", "Puntaje"),
    TheirRouter => ("Their router", "Su router"),
    YourRouter => ("Your router", "Tu router"),
    NatStrict => ("Strict", "Estricto"),
    NatEasy => ("Normal", "Normal"),
    NatChecking => ("Checking\u{2026}", "Comprobando\u{2026}"),
    TheirServerPing => ("Their ping to the server", "Su ping al servidor"),
    PathChanges => ("Path changes (5 min)", "Cambios de camino (5 min)"),
    NextSwitch => ("Next switch allowed in", "Pr\u{f3}ximo cambio permitido en"),
    NextSwitchNow => ("now", "ya"),
    OnPathFor => ("On this path for", "En este camino desde hace"),
    TheirApp => ("Their app", "Su app"),
    AppCurrent => ("Current", "Al d\u{ed}a"),
    AppOlder => ("Older version", "Versi\u{f3}n anterior"),
    AppOlderTip => ("Their app does not support shortcuts or faster-path switching yet. It updates itself.", "Su app a\u{fa}n no admite atajos ni el cambio al camino m\u{e1}s r\u{e1}pido. Se actualiza sola."),
    Seconds => ("{n} s", "{n} s"),
    PublicAddress => ("Public address", "Direcci\u{f3}n p\u{fa}blica"),
    ServerAddress => ("Server address", "Direcci\u{f3}n del servidor"),
    AdvancedTitle => ("Advanced details", "Detalles avanzados"),
    AdvancedText => ("Show loss, jitter, path scores, router types and every route decision.", "Muestra p\u{e9}rdida, variaci\u{f3}n, puntajes de los caminos, tipos de router y cada decisi\u{f3}n de ruta."),
    DiagnosticsSection => ("Diagnostics", "Diagn\u{f3}stico"),
    DiagnosticsText => ("A plain-text summary of this device, the server and every path. Paste it when something goes wrong.", "Un resumen en texto de este equipo, el servidor y cada camino. P\u{e9}galo cuando algo falle."),
    DiagnosticsCopy => ("Copy report", "Copiar informe"),
    AgoNow => ("just now", "hace un momento"),
    AgoMinutes => ("{n} min ago", "hace {n} min"),
    AgoHours => ("{n} h ago", "hace {n} h"),
    AgoDays => ("{n} d ago", "hace {n} d"),
    EmptyAloneTitle => ("Nobody else is online", "No hay nadie m\u{e1}s conectado"),
    EmptyAloneText => (
        "Your friends will show up here when they open Overlan.",
        "Tus amigos aparecer\u{e1}n aqu\u{ed} cuando abran Overlan."
    ),
    EmptyOfflineTitle => ("You are offline", "Est\u{e1}s desconectado"),
    EmptyOfflineText => (
        "Press the power button to join the network.",
        "Pulsa el bot\u{f3}n de encendido para entrar a la red."
    ),

    // Hosting
    HostCta => ("Host a game", "Hostear una partida"),
    HostCtaTip => (
        "Let the network know you have a game open",
        "Avisa a la red de que tienes una partida abierta"
    ),
    HostNeedsConnection => (
        "Connect to announce a game",
        "Con\u{e9}ctate para anunciar una partida"
    ),
    HostGame => ("Game", "Juego"),
    HostGamePlaceholder => ("For example: Minecraft", "Por ejemplo: Minecraft"),
    HostPort => ("Port", "Puerto"),
    HostPortPlaceholder => ("Optional", "Opcional"),
    HostPortHint => (
        "Only if the game asks for a port to join.",
        "Solo si el juego pide un puerto para unirse."
    ),
    HostAnnounce => ("Announce", "Anunciar"),
    HostStop => ("Stop", "Terminar"),
    HostStopTip => ("Stop announcing the game", "Dejar de anunciar la partida"),
    HostingNow => ("Hosting {game}", "Hosteando {game}"),
    HostingShare => (
        "Friends can join at {address}",
        "Tus amigos pueden unirse en {address}"
    ),
    ErrGameEmpty => ("Enter the name of the game.", "Escribe el nombre del juego."),
    ErrGameTooLong => ("Use 40 characters at most.", "Usa 40 caracteres como m\u{e1}ximo."),
    ErrPortInvalid => (
        "The port must be a number from 1 to 65535.",
        "El puerto debe ser un n\u{fa}mero del 1 al 65535."
    ),

    // Play
    NavPlay => ("Play", "Jugar"),
    PlayIntroTitle => ("Play with your friends", "Juega con tus amigos"),
    PlayIntroText => ("Choose the folder where you keep your games. Overlan finds them and sorts them by console.", "Elige la carpeta donde guardas tus juegos. Overlan los encuentra y los ordena por consola."),
    PlayChooseFolder => ("Choose folder", "Elegir carpeta"),
    PlayScanning => ("Looking for games\u{2026}", "Buscando juegos\u{2026}"),
    PlayNoGamesTitle => ("No games found", "No se encontraron juegos"),
    PlayNoGamesText => ("Overlan looks for NES, Super Nintendo, Genesis, Game Boy, Game Boy Advance, PlayStation, PlayStation 2 and Nintendo 64 games in that folder and its sub-folders.", "Overlan busca juegos de NES, Super Nintendo, Genesis, Game Boy, Game Boy Advance, PlayStation, PlayStation 2 y Nintendo 64 en esa carpeta y sus subcarpetas."),
    PlayYourGames => ("Your games", "Tus juegos"),
    PlaySearch => ("Search your games", "Busca en tus juegos"),
    PlayChangeFolder => ("Change folder", "Cambiar carpeta"),
    PlayRescan => ("Look again", "Buscar de nuevo"),
    PlayPickerTitle => ("Which consoles do you want to play?", "\u{bf}Con qu\u{e9} consolas quieres jugar?"),
    PlayPickerText => ("Each one is downloaded once. You can change this later in Settings.", "Cada una se descarga una sola vez. Puedes cambiarlo despu\u{e9}s en Ajustes."),
    PlayPickerGames => ("{n} games", "{n} juegos"),
    PlayPickerDownload => ("Download {size}", "Descargar {size}"),
    PlayPickerSkip => ("Not now", "Ahora no"),
    PlayTogetherRollback => ("Up to {n} players. Your friends join from Overlan and each plays on their own PC, as if in the same room.", "Hasta {n} jugadores. Tus amigos se unen desde Overlan y cada uno juega en su PC, como en la misma sala."),
    PlayTogetherGba => ("Up to {n} linked GBAs. Each player brings their own save, for trades and battles too.", "Hasta {n} GBA enlazadas. Cada jugador usa su propia partida guardada, tambi\u{e9}n para intercambios y combates."),
    PlayTogetherShare => ("Up to {n} players on your screen, each with their own controller. Your friends do not need the game.", "Hasta {n} jugadores en tu pantalla, cada uno con su mando. Tus amigos no necesitan el juego."),
    PlayChoiceTogether => ("Play together", "Jugar juntos"),
    PlayChoiceShare => ("Share screen", "Compartir pantalla"),
    PlayChoiceShareText => ("Up to {n} friends see your screen and play with their own controller. They do not need the game.", "Hasta {n} amigos ven tu pantalla y juegan con su propio mando. No necesitan el juego."),
    PlayChoiceSoloText => ("Just you, without a game room.", "Solo t\u{fa}, sin abrir una sala."),
    PlaySolo => ("Play alone", "Jugar solo"),
    PlayInstall => ("Install {console} \u{b7} {size}", "Instalar {console} \u{b7} {size}"),
    PlayInstallShort => ("Install \u{b7} {size}", "Instalar \u{b7} {size}"),
    PlayInstalling => ("Installing\u{2026}", "Instalando\u{2026}"),
    PlayInstallNote => ("Downloaded once; after that it starts right away.", "Se descarga una sola vez; despu\u{e9}s abre al instante."),
    PlayCaptionTogether => ("Play together", "Jugar juntos"),
    PlayCaptionShared => ("Shared screen", "Pantalla compartida"),
    PlayCaptionAlone => ("One player", "Un jugador"),
    PlayRunning => ("Playing {game}", "Jugando {game}"),
    PlayRunningHost => ("Your friends see it under \u{201c}Your friends' games\u{201d} and join from there.", "Tus amigos la ven en \u{ab}Partidas de tus amigos\u{bb} y se unen desde ah\u{ed}."),
    PlayRunningSolo => ("Close the game window when you are done.", "Cierra la ventana del juego cuando termines."),
    PlayClose => ("Close game", "Cerrar juego"),
    PlayBusy => ("Close the game that is open first.", "Primero cierra el juego que est\u{e1} abierto."),
    PlayRooms => ("Your friends' games", "Partidas de tus amigos"),
    PlayRoomBy => ("Created by {name}", "Creada por {name}"),
    PlayJoin => ("Join", "Unirse"),
    PlayJoinGame => ("Join {game}", "Unirse a {game}"),
    PlayJoinFull => ("That game already has all its players.", "Esa partida ya tiene a todos sus jugadores."),
    PlayJoinGone => ("That game is no longer open.", "Esa partida ya no est\u{e1} abierta."),
    PlayUnpacking => ("A game is being unpacked: wait a moment.", "Se est\u{e1} descomprimiendo un juego: espera un momento."),
    PlayUnpackingGame => ("Unpacking {game}\u{2026} Only the first time; it opens by itself.", "Descomprimiendo {game}\u{2026} Solo la primera vez; se abre solo al terminar."),
    PlayUnpackFailed => ("The game could not be unpacked. Check there is free space on the disk.", "No se pudo descomprimir el juego. Revisa que haya espacio libre en el disco."),
    PlayJoinStarted => ("That game has already started. Ask your friend to create a new one.", "Esa partida ya empez\u{f3}. P\u{ed}dele a tu amigo que cree una nueva."),
    PlayJoinDifferent => ("Your copy of the game is not the same as your friend's.", "Tu copia del juego no es la misma que la de tu amigo."),
    PlayJoinNoCopy => ("\u{201c}{game}\u{201d} is not in your games folder. Both players need the very same file.", "\u{ab}{game}\u{bb} no est\u{e1} en tu carpeta de juegos. Los dos necesitan exactamente el mismo archivo."),
    PlayJoinNoFolder => ("Choose your games folder in Play first.", "Primero elige tu carpeta de juegos en Jugar."),
    PlayJoinVersion => ("Your friend has another version of Overlan. Update both and try again.", "Tu amigo tiene otra versi\u{f3}n de Overlan. Actualicen los dos y prueben de nuevo."),
    PlayInstallFailedNetwork => ("The download failed. Check your connection and try again.", "La descarga fall\u{f3}. Revisa tu conexi\u{f3}n y prueba de nuevo."),
    PlayInstallFailedDamaged => ("The download arrived damaged. Try again.", "La descarga lleg\u{f3} da\u{f1}ada. Prueba de nuevo."),
    PlayInstallFailedDisk => ("It could not be saved on this PC.", "No se pudo guardar en esta PC."),
    PlayInstalled => ("{console} is ready.", "{console} est\u{e1} listo."),
    PlayMissingPlayer => ("Overlan Play is missing. Install Overlan again.", "Falta Overlan Play. Instala Overlan de nuevo."),
    PlayCrashed => ("The game closed because of an error.", "El juego se cerr\u{f3} por un error."),
    PlayPickerOneGame => ("1 game", "1 juego"),
    PlayStartFailed => ("The game could not start.", "No se pudo abrir el juego."),
    SettingsComponents => ("Consoles", "Consolas"),
    SettingsComponentsText => ("The emulator Overlan downloads for each console.", "El emulador que Overlan descarga para cada consola."),
    ComponentInstall => ("Install", "Instalar"),
    ComponentRemove => ("Remove", "Quitar"),
    BiosNeededTitle => ("This console needs its BIOS", "Esta consola necesita su BIOS"),
    BiosNeededText => ("The BIOS is the software inside your {console}. Choose the file you copied from it: a .bin, or the .zip that holds it. It stays on this PC.", "La BIOS es el software que trae tu {console}. Elige el archivo que copiaste de ella: un .bin, o el .zip que lo contiene. Se queda solo en esta PC."),
    BiosPick => ("Choose the BIOS file\u{2026}", "Elegir el archivo de BIOS\u{2026}"),
    BiosPickShort => ("Choose BIOS\u{2026}", "Elegir BIOS\u{2026}"),
    BiosPickTitle => ("The BIOS of your {console}", "La BIOS de tu {console}"),
    BiosReady => ("BIOS ready ({name})", "BIOS lista ({name})"),
    BiosReadyPlain => ("BIOS ready", "BIOS lista"),
    BiosMissing => ("The BIOS is missing", "Falta la BIOS"),
    BiosAdded => ("BIOS added: you can play {console} now.", "BIOS a\u{f1}adida: ya puedes jugar {console}."),
    BiosNotBios => ("That file is not a {console} BIOS.", "Ese archivo no es una BIOS de {console}."),
    GamesFolder => ("Games folder", "Carpeta de juegos"),
    GamesFolderNone => ("Not chosen yet", "A\u{fa}n sin elegir"),
    CreditsPlay => ("Overlan Play (GPL-3.0) and the emulators it uses:", "Overlan Play (GPL-3.0) y los emuladores que usa:"),

    // Chat
    NavMembers => ("Members", "Miembros"),
    NavChat => ("Chat", "Chat"),
    NavManage => ("Manage", "Administrar"),
    NavSettings => ("Settings", "Ajustes"),
    ChatYou => ("You", "T\u{fa}"),
    ChatEmptyTitle => ("No messages yet", "A\u{fa}n no hay mensajes"),
    ChatEmptyText => (
        "Messages sent while you are online show up here.",
        "Aqu\u{ed} aparecen los mensajes enviados mientras est\u{e1}s conectado."
    ),
    ChatPlaceholder => ("Type a message", "Escribe un mensaje"),
    ChatOfflinePlaceholder => ("Connect to send messages", "Con\u{e9}ctate para escribir"),
    ChatSend => ("Send", "Enviar"),

    // Removed
    RemovedTitle => (
        "You were removed from the network",
        "Te han quitado de la red"
    ),
    RemovedBody => (
        "The network owner removed this device and its access no longer works. To play again, ask the owner for a new invite.",
        "El propietario de la red ha quitado este equipo y su acceso ya no es v\u{e1}lido. Para volver a jugar, p\u{ed}dele una invitaci\u{f3}n nueva."
    ),
    RemovedAction => ("Join another network", "Unirme a otra red"),

    // Owner tools
    InviteSection => ("Invite a friend", "Invitar a un amigo"),
    InviteLabelPlaceholder => ("Friend's name", "Nombre del amigo"),
    InviteCreate => ("Create invite", "Crear invitaci\u{f3}n"),
    InviteHint => (
        "Each code works once and expires after 7 days.",
        "Cada c\u{f3}digo sirve una sola vez y caduca a los 7 d\u{ed}as."
    ),
    InviteReady => ("Invite for {label}", "Invitaci\u{f3}n para {label}"),
    InviteCopyCode => ("Copy code", "Copiar c\u{f3}digo"),
    InviteCopyMessage => ("Copy message", "Copiar mensaje"),
    InviteMessage => (
        "I'm inviting you to our game network on Overlan.\n1. Install Overlan.\n2. Open it, enter your name and paste this code:\n{code}",
        "Te invito a nuestra red de juegos en Overlan.\n1. Instala Overlan.\n2. \u{c1}brelo, escribe tu nombre y pega este c\u{f3}digo:\n{code}"
    ),
    PendingSection => ("Pending invites", "Invitaciones pendientes"),
    PendingEmpty => ("No pending invites", "No hay invitaciones pendientes"),
    ExpiresIn => ("Expires in {span}", "Caduca en {span}"),
    Expired => ("Expired", "Caducada"),
    RevokeTip => ("Revoke invite", "Revocar invitaci\u{f3}n"),
    MembersSection => ("Members", "Miembros"),
    RemoveTip => ("Remove from network", "Quitar de la red"),
    RemoveTitle => ("Remove {name}?", "\u{bf}Quitar a {name}?"),
    RemoveText => (
        "They will be disconnected right away and lose access. You can invite them again with a new code.",
        "Se desconectar\u{e1} de inmediato y perder\u{e1} el acceso. Puedes volver a invitarle con un c\u{f3}digo nuevo."
    ),
    RemoveConfirm => ("Remove", "Quitar"),
    MemberRemoved => ("{name} was removed", "{name} ya no est\u{e1} en la red"),
    ServerSection => ("Server", "Servidor"),
    StatsUptime => ("Uptime", "Tiempo encendido"),
    StatsOnline => ("Members online", "Miembros en l\u{ed}nea"),
    StatsRelayed => ("Relayed traffic", "Tr\u{e1}fico retransmitido"),
    StatsRelayedTip => (
        "Traffic that went through the server because no direct route was available.",
        "Tr\u{e1}fico que pas\u{f3} por el servidor porque no hab\u{ed}a una ruta directa."
    ),
    NoData => ("No data yet", "Sin datos todav\u{ed}a"),
    MoveSection => ("Server address", "Direcci\u{f3}n del servidor"),
    MoveHint => (
        "Moved the server to another machine? Enter its new address (IP:port). Every member is told and reconnects there. Keep the old server running a few days so members who are offline now also get the notice.",
        "\u{bf}Mudaste el servidor a otra m\u{e1}quina? Escribe su nueva direcci\u{f3}n (IP:puerto). Todos los miembros reciben el aviso y se reconectan all\u{ed}. Deja el servidor anterior encendido unos d\u{ed}as para que tambi\u{e9}n se enteren quienes ahora est\u{e1}n desconectados."
    ),
    MovePlaceholder => ("New address, e.g. 203.0.113.10:443", "Nueva direcci\u{f3}n, p. ej. 203.0.113.10:443"),
    MoveAction => ("Announce", "Anunciar"),
    MoveInvalid => (
        "Use IP:port, separated by commas (up to 4).",
        "Usa IP:puerto, separadas por comas (hasta 4)."
    ),
    MoveConfirmTitle => ("Announce the new server address?", "\u{bf}Anunciar la nueva direcci\u{f3}n del servidor?"),
    MoveConfirmText => (
        "Every member will reconnect to {address}. Make sure the new server is already running there with a copy of this network.",
        "Todos los miembros se reconectar\u{e1}n a {address}. Aseg\u{fa}rate de que el nuevo servidor ya est\u{e9} funcionando all\u{ed} con una copia de esta red."
    ),
    MoveConfirm => ("Announce", "Anunciar"),
    MoveDone => ("New address announced", "Nueva direcci\u{f3}n anunciada"),

    // Settings
    SettingsProfile => ("Profile", "Perfil"),
    SettingsName => ("Name others see", "Nombre que ven los dem\u{e1}s"),
    SettingsNameSaved => ("Name saved", "Nombre guardado"),
    SettingsNetwork => ("Network", "Red"),
    SettingsRole => ("Your role", "Tu rol"),
    SettingsNetworkName => ("Network name", "Nombre de la red"),
    SettingsNetworkNameHint => (
        "Everyone in the network sees it, and new invites use it.",
        "Lo ven todos los miembros y aparece en las invitaciones nuevas."
    ),
    NetworkNameRule => (
        "Between 1 and 32 characters.",
        "Entre 1 y 32 caracteres."
    ),
    NetworkRenamed => ("Network renamed", "Red renombrada"),
    SettingsGeneral => ("General", "General"),
    SettingsTroubleshooting => ("Troubleshooting", "Soluci\u{f3}n de problemas"),
    RepairTitle => ("Repair network", "Reparar la red"),
    RepairText => (
        "Use this if games can't see each other. It reapplies the network settings on this computer.",
        "\u{da}salo si los juegos no se ven entre s\u{ed}. Vuelve a aplicar la configuraci\u{f3}n de red de este equipo."
    ),
    RepairButton => ("Repair", "Reparar"),
    RepairDone => ("Network repaired", "Red reparada"),
    LeaveTitle => ("Leave network", "Salir de la red"),
    LeaveText => (
        "This device will disconnect and forget the network. To come back you will need a new invite.",
        "Este equipo se desconectar\u{e1} y olvidar\u{e1} la red. Para volver necesitar\u{e1}s una invitaci\u{f3}n nueva."
    ),
    LeaveButton => ("Leave network", "Salir de la red"),
    LeaveConfirmTitle => ("Leave the network?", "\u{bf}Salir de la red?"),
    LeaveConfirmText => (
        "This device will disconnect and forget {network}. To come back you will need a new invite.",
        "Este equipo se desconectar\u{e1} y olvidar\u{e1} {network}. Para volver necesitar\u{e1}s una invitaci\u{f3}n nueva."
    ),
    LeaveConfirm => ("Leave", "Salir"),
    UpdatesSection => ("Updates", "Actualizaciones"),
    UpdatesVersion => ("Installed version", "Versi\u{f3}n instalada"),
    UpdatesAutomatic => (
        "Overlan looks for updates by itself and installs them when nobody is playing.",
        "Overlan busca actualizaciones solo y las instala cuando nadie est\u{e1} jugando."
    ),
    UpdatesManual => (
        "On Linux, update Overlan from a terminal: sudo overlan-linux update",
        "En Linux, actualiza Overlan desde una terminal: sudo overlan-linux update"
    ),
    UpdatesDownloading => (
        "Downloading Overlan {version}\u{2026}",
        "Descargando Overlan {version}\u{2026}"
    ),
    UpdatesReady => (
        "Overlan {version} is ready to install.",
        "Overlan {version} est\u{e1} listo para instalar."
    ),
    UpdatesCheck => ("Check for updates", "Buscar actualizaciones"),
    UpdatesUpToDate => ("Overlan is up to date", "Overlan est\u{e1} al d\u{ed}a"),
    UpdatesFound => (
        "Overlan {version} found. It downloads in the background.",
        "Overlan {version} encontrado. Se descarga en segundo plano."
    ),
    UpdateReadyTitle => ("Overlan {version} is ready", "Overlan {version} est\u{e1} listo"),
    UpdateReadyText => (
        "Updating restarts the app. Your connection drops for a few seconds.",
        "Actualizar reinicia la app. Tu conexi\u{f3}n se corta unos segundos."
    ),
    UpdateNow => ("Update now", "Actualizar ahora"),
    UpdateLater => ("Later", "M\u{e1}s tarde"),
    UpdateStarting => (
        "Updating\u{2026} the app will reopen in a moment.",
        "Actualizando\u{2026} la app se abrir\u{e1} de nuevo en un momento."
    ),
    AboutSection => ("About", "Acerca de"),
    AboutApp => ("App version", "Versi\u{f3}n de la app"),
    AboutService => ("Service version", "Versi\u{f3}n del servicio"),

    // Failures
    FailInvalidCode => (
        "That invite code isn't valid. Check that you pasted all of it.",
        "Ese c\u{f3}digo de invitaci\u{f3}n no es v\u{e1}lido. Comprueba que lo pegaste completo."
    ),
    FailCodeRejected => (
        "The server rejected this code. It may have been used already, expired or revoked. Ask the owner for a new one.",
        "El servidor rechaz\u{f3} este c\u{f3}digo. Puede que ya se haya usado, haya caducado o lo hayan revocado. Pide uno nuevo al propietario."
    ),
    FailUnreachable => (
        "Can't reach the server. Check your internet connection.",
        "No se puede llegar al servidor. Revisa tu conexi\u{f3}n a internet."
    ),
    FailNotJoined => (
        "This device isn't part of a network yet.",
        "Este equipo todav\u{ed}a no forma parte de ninguna red."
    ),
    FailOffline => (
        "You're not connected. Press the power button first.",
        "No est\u{e1}s conectado. Pulsa antes el bot\u{f3}n de encendido."
    ),
    FailForbidden => (
        "Only the network owner can do that.",
        "Solo el propietario de la red puede hacer eso."
    ),
    FailNotFound => (
        "That no longer exists. Refresh and try again.",
        "Eso ya no existe. Actualiza e int\u{e9}ntalo de nuevo."
    ),
    FailInvalidInput => (
        "Some of the information isn't valid. Check it and try again.",
        "Alg\u{fa}n dato no es v\u{e1}lido. Rev\u{ed}salo e int\u{e9}ntalo de nuevo."
    ),
    FailAdapterFailed => (
        "The virtual network adapter couldn't be started. Try Repair network in Settings, or restart your computer.",
        "No se pudo iniciar el adaptador de red virtual. Prueba \u{ab}Reparar la red\u{bb} en Ajustes o reinicia el equipo."
    ),
    FailUpdateCheck => (
        "Couldn't check for updates. Check your internet connection and try again.",
        "No se pudo buscar actualizaciones. Revisa tu conexi\u{f3}n a internet e int\u{e9}ntalo de nuevo."
    ),
    FailNoUpdate => (
        "There is no update to install.",
        "No hay ninguna actualizaci\u{f3}n para instalar."
    ),
    FailUpdateFailed => (
        "The update couldn't be started. Try again in a moment.",
        "No se pudo iniciar la actualizaci\u{f3}n. Int\u{e9}ntalo de nuevo en un momento."
    ),
    FailBusy => (
        "Overlan is busy right now. Try again in a moment.",
        "Overlan est\u{e1} ocupado ahora mismo. Int\u{e9}ntalo de nuevo en un momento."
    ),
    FailInternal => (
        "Something went wrong inside Overlan. Try again.",
        "Algo fall\u{f3} dentro de Overlan. Int\u{e9}ntalo de nuevo."
    ),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const FAILURES: [FailureCode; 14] = [
        FailureCode::InvalidCode,
        FailureCode::CodeRejected,
        FailureCode::Unreachable,
        FailureCode::NotJoined,
        FailureCode::Offline,
        FailureCode::Forbidden,
        FailureCode::NotFound,
        FailureCode::InvalidInput,
        FailureCode::AdapterFailed,
        FailureCode::UpdateCheckFailed,
        FailureCode::NoUpdate,
        FailureCode::UpdateFailed,
        FailureCode::Busy,
        FailureCode::Internal,
    ];

    fn placeholders(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some(end) = rest[start..].find('}') else { break };
            found.insert(rest[start + 1..start + end].to_owned());
            rest = &rest[start + end + 1..];
        }
        found
    }

    #[test]
    fn every_key_has_text_in_every_language() {
        for &key in Key::ALL {
            for lang in Lang::ALL {
                assert!(!lang.t(key).trim().is_empty(), "{key:?} is empty in {lang:?}");
            }
        }
    }

    #[test]
    fn languages_use_the_same_placeholders() {
        for &key in Key::ALL {
            assert_eq!(
                placeholders(Lang::En.t(key)),
                placeholders(Lang::Es.t(key)),
                "{key:?} differs in its placeholders"
            );
        }
    }

    #[test]
    fn spanish_is_actually_translated() {
        // Names and symbols that legitimately read the same in both languages.
        let shared = [
            Key::TransportUdp,
            Key::OnboardCodePlaceholder,
            Key::NavChat,
            Key::SettingsGeneral,
            Key::PathRelay,
            Key::NatEasy,
            Key::Seconds,
        ];
        for &key in Key::ALL {
            if !shared.contains(&key) {
                assert_ne!(Lang::En.t(key), Lang::Es.t(key), "{key:?} was left untranslated");
            }
        }
    }

    #[test]
    fn every_failure_code_has_a_distinct_text() {
        for lang in Lang::ALL {
            let texts: BTreeSet<_> = FAILURES.iter().map(|&code| lang.failure(code)).collect();
            assert_eq!(texts.len(), FAILURES.len(), "{lang:?}");
        }
    }

    #[test]
    fn placeholders_are_filled() {
        let text = Lang::Es.tf(Key::RemoveTitle, &[("name", "Luis")]);
        assert_eq!(text, "\u{bf}Quitar a Luis?");
        let text = Lang::En.tf(Key::AgoMinutes, &[("n", "5")]);
        assert_eq!(text, "5 min ago");
    }

    #[test]
    fn locale_tags_map_to_languages() {
        assert_eq!(Lang::from_locale("es-MX"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("es_ES.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("EN-us"), Some(Lang::En));
        assert_eq!(Lang::from_locale("fr-FR"), None);
        assert_eq!(Lang::from_locale(""), None);
    }

    #[test]
    fn language_is_stored_as_a_short_code() {
        let json = serde_json::to_string(&Lang::Es).unwrap_or_default();
        assert_eq!(json, r#""es""#);
    }
}
