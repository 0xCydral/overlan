//! Typed translation catalog of Overlan Play.
//!
//! Same idea as the app's catalog (`apps/overlan/src/i18n.rs`): every
//! user-visible string is a [`Key`] declared once by `catalog!` with an
//! English and a Spanish text, so a missing translation does not compile.
//! Texts may contain `{name}` placeholders that [`tf`] fills in; the tests
//! check that both languages use the same ones.
//!
//! The language is chosen once at start ([`init`]): the `--lang` option
//! (`OVERLAN_LANG` in the environment when Overlan starts the player), then
//! the system's locale, then English. [`t`] gives static text without
//! allocating.

use std::sync::OnceLock;

/// A language the player is available in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub(crate) enum Lang {
    /// English.
    #[default]
    En,
    /// Spanish.
    Es,
}

impl Lang {
    /// Maps a locale tag such as `es-MX`, `es_ES.UTF-8` or `en-US` to a
    /// supported language.
    pub(crate) fn from_locale(tag: &str) -> Option<Self> {
        let primary = tag.split(['-', '_', '.']).next()?.to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            _ => None,
        }
    }

    /// The language when none was asked for: the `OVERLAN_LANG` variable
    /// (set by the Overlan app, which knows the user's choice), then the
    /// system's locale, then English.
    fn detect() -> Self {
        std::env::var("OVERLAN_LANG")
            .ok()
            .and_then(|tag| Self::from_locale(&tag))
            .or_else(|| sys_locale::get_locale().and_then(|tag| Self::from_locale(&tag)))
            .unwrap_or_default()
    }

    /// The text of `key` in this language.
    pub(crate) const fn text(self, key: Key) -> &'static str {
        match self {
            Self::En => key.en(),
            Self::Es => key.es(),
        }
    }
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Fixes the language for the whole run: `chosen` (the command line), else
/// what [`Lang::detect`] finds.
pub(crate) fn init(chosen: Option<Lang>) {
    let lang = chosen.unwrap_or_else(Lang::detect);
    // A second call keeps the first choice.
    let _ = LANG.set(lang);
}

/// The language in use. Before [`init`] (and in tests, unless a test picks
/// one with [`with_lang`]) it is Spanish, the player's original language.
pub(crate) fn lang() -> Lang {
    #[cfg(test)]
    if let Some(lang) = TEST_LANG.with(std::cell::Cell::get) {
        return lang;
    }
    LANG.get().copied().unwrap_or(Lang::Es)
}

#[cfg(test)]
thread_local! {
    static TEST_LANG: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with `lang` as the language of this thread (tests only).
#[cfg(test)]
pub(crate) fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    let before = TEST_LANG.with(|cell| cell.replace(Some(lang)));
    let result = f();
    TEST_LANG.with(|cell| cell.set(before));
    result
}

/// The text of `key` in the language in use.
pub(crate) fn t(key: Key) -> &'static str {
    lang().text(key)
}

/// The text of `key` with every `{name}` replaced by the value paired with
/// `name` in `args`.
pub(crate) fn tf(key: Key, args: &[(&str, &str)]) -> String {
    fill(t(key), args)
}

/// [`tf`] with one number, as `{n}`.
pub(crate) fn tn(key: Key, n: impl std::fmt::Display) -> String {
    tf(key, &[("n", &n.to_string())])
}

fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

macro_rules! catalog {
    ($($key:ident => ($en:expr, $es:expr),)+) => {
        /// A translatable string; each variant documents its English text.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    // Messages in the middle of the screen (title, then text).
    ConnectingTitle => ("Connecting", "Conectando"),
    ConnectingBody => ("Bringing the players together\u{2026}", "Uniendo a los jugadores\u{2026}"),
    WaitingTitle => ("Waiting for friends", "Esperando amigos"),
    WaitingBody => (
        "Your friends will see your game in Overlan and can join.",
        "Tus amigos ver\u{e1}n tu partida en Overlan y podr\u{e1}n unirse."
    ),
    UnstableTitle => ("Unstable connection", "Conexi\u{f3}n inestable"),
    UnstableBody => (
        "Waiting for the connection to recover\u{2026}",
        "Esperando a que la conexi\u{f3}n se recupere\u{2026}"
    ),
    StalledTitle => ("Waiting for {name}", "Esperando a {name}"),
    StalledBody => (
        "Their connection dropped. The game goes on without them in {n} s.",
        "Se cort\u{f3} su conexi\u{f3}n. La partida sigue sin esa persona en {n} s."
    ),
    StalledBodySoon => (
        "Their connection dropped. The game goes on without them.",
        "Se cort\u{f3} su conexi\u{f3}n. La partida sigue sin esa persona."
    ),
    LeftTitle => ("Everyone left", "Todos salieron"),
    LeftBody => (
        "You can keep playing or close the window.",
        "Puedes seguir jugando o cerrar la ventana."
    ),
    ClosedTitle => ("The room was closed", "La sala se cerr\u{f3}"),
    ClosedBody => (
        "The host closed the game before it started.",
        "El anfitri\u{f3}n cerr\u{f3} la partida antes de empezar."
    ),
    HostLeftTitle => ("The host left", "El anfitri\u{f3}n sali\u{f3}"),
    HostLeftBody => (
        "The game is over: you can close the window.",
        "La partida termin\u{f3}: ya puedes cerrar la ventana."
    ),
    DroppedTitle => ("You were disconnected", "Te desconectaste"),
    DroppedBody => (
        "The others went on without you. You can close the window.",
        "Los dem\u{e1}s siguieron sin ti. Ya puedes cerrar la ventana."
    ),
    DesyncedTitle => ("The games went out of sync", "Las partidas dejaron de coincidir"),
    DesyncedBody => (
        "Close the game and start again.",
        "Cierren y vuelvan a empezar la partida."
    ),
    PausedTitle => ("Waiting for {names}\u{2026}", "Esperando a {names}\u{2026}"),
    PausedBodyHost => (
        "Press Start (Enter) to go on without them.",
        "Pulsa Start (Enter) para seguir sin ellos."
    ),
    PausedBodyGuest => (
        "The game goes on when they are back, or when the host decides to go on without them.",
        "El juego sigue cuando regresen, o cuando el anfitri\u{f3}n decida seguir sin ellos."
    ),
    PausedCountdown => ("It goes on by itself in {time}.", "Sigue solo en {time}."),
    ReconnectingTitle => ("Reconnecting\u{2026}", "Reconectando\u{2026}"),
    ReconnectingBody => (
        "Taking your place in the game again ({secs} s).",
        "Volviendo a tu lugar en la partida ({secs} s)."
    ),
    ResumingTitle => ("One moment", "Un momento"),
    ResumingBody => (
        "Getting everyone back to the same point of the game\u{2026}",
        "Poniendo a todos en el mismo punto de la partida\u{2026}"
    ),

    // Menu entries and their values.
    MenuResume => ("Back to game", "Volver al juego"),
    MenuContinue => ("Continue", "Continuar"),
    MenuVolume => ("Volume", "Volumen"),
    MenuSound => ("Sound", "Sonido"),
    SoundMuted => ("Muted", "Silenciado"),
    SoundOn => ("On", "Activado"),
    MenuPictureQuality => ("Picture quality", "Calidad de imagen"),
    MenuPictureFilter => ("Picture filter", "Filtro de imagen"),
    FilterOriginal => ("Original", "Original"),
    FilterSmooth => ("Smooth", "Suave"),
    FilterCrt => ("CRT", "CRT"),
    FilterLcd => ("LCD", "LCD"),
    Unavailable => ("Unavailable", "No disponible"),
    MenuShowPlayers => ("Show players and ping", "Mostrar jugadores y ping"),
    MenuShowFps => ("Show each player's FPS", "Mostrar FPS de cada jugador"),
    MenuAdvancedStats => ("Advanced stats", "Estad\u{ed}sticas avanzadas"),
    StatsCompact => ("Compact", "Compactas"),
    StatsFull => ("Full", "Completas"),
    MenuRunAhead => ("Fast response (run-ahead)", "Respuesta r\u{e1}pida (run-ahead)"),
    RunAheadAutomatic => ("Automatic", "Autom\u{e1}tica"),
    MenuFullscreen => ("Fullscreen", "Pantalla completa"),
    MenuControls => ("Controls", "Controles"),
    MenuPadSetup => ("Set up controller", "Configurar mando"),
    MenuSeats => ("Who plays where", "Qui\u{e9}n juega d\u{f3}nde"),
    SeatsCount => ("{n} players", "{n} jugadores"),
    SeatsTitle => ("Who plays where", "Qui\u{e9}n juega d\u{f3}nde"),
    SeatPlayer => ("Player {n}", "Jugador {n}"),
    SeatWatching => ("Watching", "Mirando"),
    SeatsHint => (
        "\u{2190}\u{2192} change controller   Esc back",
        "\u{2190}\u{2192} cambiar mando   Esc volver"
    ),
    SeatsBack => ("Back", "Volver"),
    MenuReport => ("Report a problem", "Reportar problema"),
    ReportHelp => ("Say in one line what went wrong.", "Cuenta en una l\u{ed}nea qu\u{e9} fall\u{f3}."),
    ReportHelpMore => (
        "The game's numbers and the end of the log go with it.",
        "Se adjuntan los n\u{fa}meros de la partida y el final del registro."
    ),
    ReportHint => ("Enter sends \u{b7} Esc cancels", "Enter env\u{ed}a \u{b7} Esc cancela"),
    ToastReportSent => (
        "Report ready for your network's owner",
        "Informe listo para el due\u{f1}o de tu red"
    ),
    MenuWiimote => ("Wii remote", "Control Wii"),
    WiiPointer => ("Pointer", "Puntero"),
    WiiSideways => ("Sideways", "De lado"),
    WiiNunchuk => ("Nunchuk", "Nunchuk"),
    WiiClassic => ("Classic Controller", "Control cl\u{e1}sico"),
    PadsNone => ("None connected", "Ninguno conectado"),
    PadsOne => ("1 connected", "1 conectado"),
    PadsMany => ("{n} connected", "{n} conectados"),
    MenuQuit => ("Quit game", "Salir del juego"),
    Yes => ("Yes", "S\u{ed}"),
    No => ("No", "No"),
    HeadingPause => ("Pause", "Pausa"),
    HeadingMenu => ("Menu", "Men\u{fa}"),
    GameKeepsRunning => ("The game keeps running for the others", "El juego sigue para los dem\u{e1}s"),
    MenuHint => (
        "\u{2191}\u{2193} select   \u{2190}\u{2192} change   Enter confirm   Esc close",
        "\u{2191}\u{2193} elegir   \u{2190}\u{2192} cambiar   Enter aceptar   Esc cerrar"
    ),

    // The controls page.
    KeyboardControls => ("Keyboard controls", "Controles del teclado"),
    ControlsBack => ("Esc or B to go back", "Esc o B para volver"),
    ArrowsRow => ("Arrows", "Flechas"),
    ActionDpad => ("D-pad / left stick", "Cruceta / stick izquierdo"),
    EnterBackspaceKeys => ("Enter  \u{b7}  Backspace", "Enter  \u{b7}  Retroceso"),
    ActionRightStick => ("Right stick", "Stick derecho"),
    ActionToggleFps => ("Show or hide the FPS", "Mostrar u ocultar los FPS"),
    ActionStatsView => ("Advanced stats  \u{b7}  view", "Estad\u{ed}sticas avanzadas  \u{b7}  vista"),
    ControllerRow => ("Controller", "Mando"),
    ActionGuide => ("Guide, or Select + Start: menu", "Guide, o Select + Start: men\u{fa}"),
    ControllersUnavailable => (
        "Controllers unavailable: keyboard only",
        "Mandos no disponibles: solo teclado"
    ),
    ControllersNone => ("No controller connected", "Ning\u{fa}n mando conectado"),
    ControllerConnectedLine => ("Controller connected: {name}", "Mando conectado: {name}"),
    AndNMore => ("and {n} more", "y {n} m\u{e1}s"),

    // The waiting room and the players' panels.
    WaitingRoom => ("Waiting room", "Sala de espera"),
    YouTag => ("(you)", "(t\u{fa})"),
    HostTag => ("Host", "Anfitri\u{f3}n"),
    SlotFree => ("Open", "Libre"),
    LobbyStart => ("Press Start (Enter) to begin", "Pulsa Start (Enter) para empezar"),
    LobbyInvite => (
        "Your friends can join from Overlan",
        "Tus amigos pueden unirse desde Overlan"
    ),
    LobbyWaitingFor => ("Waiting for {host} to start\u{2026}", "Esperando a que {host} empiece\u{2026}"),
    TheHost => ("the host", "el anfitri\u{f3}n"),
    PingInRoom => ("in the room", "en la sala"),
    PingConnecting => ("connecting\u{2026}", "conectando\u{2026}"),
    PingUnstable => ("unstable", "inestable"),
    PingLeft => ("left", "sali\u{f3}"),
    DefaultHostName => ("Host", "Anfitri\u{f3}n"),
    DefaultPlayerName => ("Player {n}", "Jugador {n}"),
    // A friend who plays by watching the host's screen, in the player lists.
    ScreenPlayer => ("{name} (screen)", "{name} (pantalla)"),

    // Window titles ({game} is the game's name).
    TitleSolo => ("{game} \u{b7} Overlan Play", "{game} \u{b7} Overlan Play"),
    TitleConnecting => ("Connecting\u{2026} \u{b7} {game}", "Conectando\u{2026} \u{b7} {game}"),
    TitleLobby => ("Waiting room ({n}) \u{b7} {game}", "Sala de espera ({n}) \u{b7} {game}"),
    TitleWaiting => ("Waiting for your friends \u{b7} {game}", "Esperando a tus amigos \u{b7} {game}"),
    TitlePlayingPing => (
        "{game} \u{b7} Playing together \u{b7} {ms} ms",
        "{game} \u{b7} Jugando juntos \u{b7} {ms} ms"
    ),
    TitlePlaying => ("{game} \u{b7} Playing together", "{game} \u{b7} Jugando juntos"),
    TitleSharingOne => ("{game} \u{b7} Sharing with 1 friend", "{game} \u{b7} Compartiendo con 1 amigo"),
    TitleSharingMany => (
        "{game} \u{b7} Sharing with {n} friends",
        "{game} \u{b7} Compartiendo con {n} amigos"
    ),
    TitleUnstable => ("{game} \u{b7} Unstable connection\u{2026}", "{game} \u{b7} Conexi\u{f3}n inestable\u{2026}"),
    TitlePaused => (
        "{game} \u{b7} Waiting for {names}\u{2026}",
        "{game} \u{b7} Esperando a {names}\u{2026}"
    ),
    TitleReconnecting => ("{game} \u{b7} Reconnecting\u{2026}", "{game} \u{b7} Reconectando\u{2026}"),
    TitleResuming => (
        "{game} \u{b7} Getting back into the game\u{2026}",
        "{game} \u{b7} Volviendo a la partida\u{2026}"
    ),
    TitleStalled => (
        "{game} \u{b7} Waiting for {name}\u{2026}",
        "{game} \u{b7} Esperando a {name}\u{2026}"
    ),
    TitleLeft => ("{game} \u{b7} Everyone left the game", "{game} \u{b7} Todos salieron de la partida"),
    TitleClosed => ("{game} \u{b7} The host closed the room", "{game} \u{b7} El anfitri\u{f3}n cerr\u{f3} la sala"),
    TitleHostLeft => ("{game} \u{b7} The host left the game", "{game} \u{b7} El anfitri\u{f3}n sali\u{f3} de la partida"),
    TitleDropped => (
        "{game} \u{b7} You were disconnected from the game",
        "{game} \u{b7} Te desconectaste de la partida"
    ),
    TitleDesynced => (
        "{game} \u{b7} The games went out of sync: start again",
        "{game} \u{b7} Las partidas dejaron de coincidir: vuelvan a empezar"
    ),

    // Notices.
    ToastJoined => ("{name} joined", "{name} entr\u{f3}"),
    ToastLeft => ("{name} left the game", "{name} sali\u{f3} de la partida"),
    ToastSeatPlays => ("{name} now plays as Player {n}", "{name} ahora juega como Jugador {n}"),
    ToastSeatPlaysYou => ("You now play as Player {n}", "Ahora juegas como Jugador {n}"),
    ToastSeatWatches => ("{name} is now watching", "{name} ahora solo mira"),
    ToastSeatWatchesYou => ("You are now watching", "Ahora solo est\u{e1}s mirando"),
    ToastLeftIdle => (
        "{name} left the game: their console stays idle",
        "{name} sali\u{f3} de la partida: su consola queda inactiva"
    ),
    ToastHostClosed => ("The host closed the room", "El anfitri\u{f3}n cerr\u{f3} la sala"),
    ToastGo => ("Let's play!", "\u{a1}A jugar!"),
    ToastSlowLink => (
        "The game runs at {fps} fps: the connection is too slow to play linked",
        "El juego va a {fps} fps: la conexi\u{f3}n es lenta para jugar enlazados"
    ),
    ToastSlowPc => (
        "The game runs at {fps} fps: this PC cannot reach full speed",
        "El juego va a {fps} fps: esta PC no alcanza la velocidad normal"
    ),
    ToastPadConnected => ("Controller connected: {name}", "Mando conectado: {name}"),
    ToastPadDisconnected => ("Controller disconnected: {name}", "Mando desconectado: {name}"),
    ToastPadConfigured => ("Controller set up: {name}", "Mando configurado: {name}"),
    ToastPadReset => ("Controller reset: {name}", "Mando restablecido: {name}"),
    ToastPadNoButton => (
        "No button detected: setup cancelled",
        "No se detect\u{f3} ning\u{fa}n bot\u{f3}n: configuraci\u{f3}n cancelada"
    ),
    ToastPadUnchanged => ("Controller unchanged: {name}", "Sin cambios en el mando: {name}"),
    ToastQuality => ("Quality: {quality}", "Calidad: {quality}"),
    ToastFilter => ("Filter: {filter}", "Filtro: {filter}"),
    ToastHostOld => ("The host runs an older version", "El anfitri\u{f3}n usa una versi\u{f3}n anterior"),
    ToastHostChangedQuality => (
        "The host changed the quality: {quality}",
        "El anfitri\u{f3}n cambi\u{f3} la calidad: {quality}"
    ),
    ToastNoLightStream => (
        "The host cannot send the light stream right now",
        "El anfitri\u{f3}n no puede enviar el flujo ligero ahora"
    ),
    ToastQualityLowered => ("Quality adjusted to your connection", "Calidad ajustada a tu conexi\u{f3}n"),
    ToastQualityRestored => ("Full quality again", "Calidad completa de nuevo"),

    // Picture quality.
    QualityAuto => ("Automatic", "Autom\u{e1}tica"),
    QualityHigh => ("High", "Alta"),
    QualityMedium => ("Medium", "Media"),
    QualityLow => ("Low", "Baja"),
    PrefMax => ("Maximum", "M\u{e1}xima"),
    PrefSaver => ("Data saver", "Ahorro de datos"),
    StreamLight => ("light stream", "flujo ligero"),
    StreamMain => ("main stream", "flujo principal"),
    StreamWaiting => ("waiting", "esperando"),
    QualityHostOldShort => ("unavailable (older host)", "no disponible (anfitri\u{f3}n anterior)"),
    YouReceive => ("You receive {what}", "Recibes {what}"),
    WaitingPicture => ("waiting for the picture\u{2026}", "esperando la imagen\u{2026}"),
    WhyHostOld => ("The host runs an older version", "El anfitri\u{f3}n usa una versi\u{f3}n anterior"),
    WhyHostLimited => (
        "The host cannot send the light stream right now",
        "El anfitri\u{f3}n no puede enviar el flujo ligero ahora"
    ),
    WhyNotifying => ("Notifying the host\u{2026}", "Avisando al anfitri\u{f3}n\u{2026}"),
    WhyAlwaysMain => ("Always the main stream", "Siempre el flujo principal"),
    WhySaver => (
        "Light stream: less data, the same frames per second",
        "Flujo ligero: menos datos, las mismas im\u{e1}genes por segundo"
    ),
    WhyTight => (
        "Your connection is tight: light stream for now",
        "Tu conexi\u{f3}n va justa: flujo ligero por ahora"
    ),
    WhyAdapts => ("Adapts to your connection", "Se ajusta a tu conexi\u{f3}n"),
    ViewerOld => ("{name}: older version, no choice", "{name}: versi\u{f3}n anterior, sin elecci\u{f3}n"),

    // Controllers.
    PadGeneric => ("Generic controller", "Mando gen\u{e9}rico"),
    JoyConLeft => ("Joy-Con (left)", "Joy-Con (izquierdo)"),
    JoyConRight => ("Joy-Con (right)", "Joy-Con (derecho)"),

    // The controller list and the setup wizard.
    PadsPageNone => ("No controller connected", "Ning\u{fa}n mando conectado"),
    PadsPagePlugIn => (
        "Connect one and it will appear here right away.",
        "Conecta uno y aparecer\u{e1} aqu\u{ed} al instante."
    ),
    PadActionReset => ("\u{2039}  Reset  \u{203a}", "\u{2039}  Restablecer  \u{203a}"),
    PadActionSetup => ("\u{2039}  Set up  \u{203a}", "\u{2039}  Configurar  \u{203a}"),
    PadSetupPlain => ("Set up", "Configurar"),
    PadCustom => ("Custom", "Personalizado"),
    Back => ("Back", "Volver"),
    PadsHintCustom => (
        "\u{2191}\u{2193} select   \u{2190}\u{2192} action   Enter confirm   Esc back",
        "\u{2191}\u{2193} elegir   \u{2190}\u{2192} acci\u{f3}n   Enter aceptar   Esc volver"
    ),
    PadsHint => (
        "\u{2191}\u{2193} select   Enter confirm   Esc back",
        "\u{2191}\u{2193} elegir   Enter aceptar   Esc volver"
    ),
    WizardStep => ("Step {n} of {total}", "Paso {n} de {total}"),
    WizardCountdown => ("Skips in {n} s", "Se omite en {n} s"),
    WizardHint => (
        "\u{2190}\u{2192} select   Enter confirm   Esc cancel",
        "\u{2190}\u{2192} elegir   Enter aceptar   Esc cancelar"
    ),
    ActionSkip => ("Skip", "Omitir"),
    ActionFinish => ("Finish and save", "Terminar y guardar"),
    ActionCancel => ("Cancel", "Cancelar"),
    PressA => ("Press A", "Pulsa A"),
    PressB => ("Press B", "Pulsa B"),
    PressX => ("Press X", "Pulsa X"),
    PressY => ("Press Y", "Pulsa Y"),
    PressL => ("Press L", "Pulsa L"),
    PressR => ("Press R", "Pulsa R"),
    PressZl => ("Press ZL", "Pulsa ZL"),
    PressZr => ("Press ZR", "Pulsa ZR"),
    PressSelect => ("Press Select", "Pulsa Select"),
    PressStart => ("Press Start", "Pulsa Start"),
    HintEast => ("The button on the right", "El bot\u{f3}n de la derecha"),
    HintSouth => ("The bottom button", "El bot\u{f3}n de abajo"),
    HintNorth => ("The top button", "El bot\u{f3}n de arriba"),
    HintWest => ("The button on the left", "El bot\u{f3}n de la izquierda"),
    HintLeftShoulder => ("The left shoulder button", "El bot\u{f3}n de hombro izquierdo"),
    HintRightShoulder => ("The right shoulder button", "El bot\u{f3}n de hombro derecho"),
    HintLeftTrigger => (
        "The left trigger (skip it if there is none)",
        "El gatillo izquierdo (si no tiene, omite)"
    ),
    HintRightTrigger => (
        "The right trigger (skip it if there is none)",
        "El gatillo derecho (si no tiene, omite)"
    ),
    HintBack => ("The button left of the centre", "El bot\u{f3}n de la izquierda del centro"),
    HintStart => ("The button right of the centre", "El bot\u{f3}n de la derecha del centro"),
    DpadUp => ("D-pad: up", "Cruceta: arriba"),
    DpadRight => ("D-pad: right", "Cruceta: derecha"),
    DpadDown => ("D-pad: down", "Cruceta: abajo"),
    DpadLeft => ("D-pad: left", "Cruceta: izquierda"),
    HintDpadUp => ("Press the D-pad up", "Pulsa la cruceta hacia arriba"),
    HintDpadRight => ("Press the D-pad right", "Pulsa la cruceta hacia la derecha"),
    HintDpadDown => ("Press the D-pad down", "Pulsa la cruceta hacia abajo"),
    HintDpadLeft => ("Press the D-pad left", "Pulsa la cruceta hacia la izquierda"),
    StickLeftX => ("Left stick \u{2192}", "Stick izquierdo \u{2192}"),
    StickLeftY => ("Left stick \u{2193}", "Stick izquierdo \u{2193}"),
    StickRightX => ("Right stick \u{2192}", "Stick derecho \u{2192}"),
    StickRightY => ("Right stick \u{2193}", "Stick derecho \u{2193}"),
    HintPushRight => ("Push it all the way to the right", "Mu\u{e9}velo hasta el fondo a la derecha"),
    HintPushDown => ("Push it all the way down", "Mu\u{e9}velo hasta el fondo hacia abajo"),
    PressLeftStick => ("Press the left stick", "Pulsa el stick izquierdo"),
    PressRightStick => ("Press the right stick", "Pulsa el stick derecho"),
    HintClickL3 => ("Click it like a button (L3)", "Presi\u{f3}nalo como un bot\u{f3}n (L3)"),
    HintClickR3 => ("Click it like a button (R3)", "Presi\u{f3}nalo como un bot\u{f3}n (R3)"),

    // The advanced stats panel.
    StatsTitle => ("Stats", "Estad\u{ed}sticas"),
    StatsFooterFull => ("Ctrl+F3 hide \u{b7} F4 compact view", "Ctrl+F3 ocultar \u{b7} F4 vista compacta"),
    StatsFooterCompact => ("Ctrl+F3 hide \u{b7} F4 full view", "Ctrl+F3 ocultar \u{b7} F4 vista completa"),
    KindSolo => ("Solo", "Solo"),
    KindLink => ("Link", "Enlace"),
    KindHost => ("Host", "Anfitri\u{f3}n"),
    KindViewer => ("Viewer", "Espectador"),
    SecGame => ("Game", "Juego"),
    SecSound => ("Sound", "Sonido"),
    SecNetGgrs => ("Network \u{b7} GGRS", "Red \u{b7} GGRS"),
    SecNetCable => ("Network \u{b7} cable", "Red \u{b7} cable"),
    SecNetShare => ("Network \u{b7} sharing", "Red \u{b7} compartir"),
    SecNetWatch => ("Network \u{b7} watching", "Red \u{b7} ver"),
    RowLateStart => ("Late start", "Inicio tarde"),
    RowGame => ("Game", "Juego"),
    RowResolution => ("Resolution", "Resoluci\u{f3}n"),
    RowWork => ("Work", "Trabajo"),
    RowInputAge => ("Input age", "Edad entrada"),
    SharedScreen => ("shared screen", "pantalla compartida"),
    CpuOfCore => ("{n} % of 1 core", "{n} % de 1 n\u{fa}cleo"),
    RowOutput => ("Output", "Salida"),
    NoDevice => ("no device", "sin dispositivo"),
    RowQueue => ("Queue", "Cola"),
    QueueTarget => ("{ms} ms \u{b7} target {target}", "{ms} ms \u{b7} obj {target}"),
    RowDropouts => ("Dropouts", "Cortes"),
    DropoutsValue => ("{n} \u{b7} pauses {breaks}", "{n} \u{b7} pausas {breaks}"),
    RowCorrection => ("Correction", "Correcci\u{f3}n"),
    RowRoute => ("Route", "Ruta"),
    PartLoss => ("loss {n} %", "p\u{e9}rd {n} %"),
    PartQueue => ("queue {n}", "cola {n}"),
    RowLoss => ("Loss", "P\u{e9}rdida"),
    RowInputDelay => ("Input delay", "Retardo entrada"),
    RowWaits => ("Waits", "Esperas"),
    RowConsoles => ("Consoles", "Consolas"),
    RowStalls => ("Stalls", "Paradas"),
    RewindsValue => (
        "{rate}/s \u{b7} {replayed} f/s \u{b7} max {deepest} f",
        "{rate}/s \u{b7} {replayed} f/s \u{b7} m\u{e1}x {deepest} f"
    ),
    Detected => ("DETECTED", "DETECTADO"),
    DesyncOk => ("ok \u{b7} {n} checks", "ok \u{b7} {n} chequeos"),
    CableConnected => ("connected", "conectado"),
    CableDisconnected => ("not connected", "sin conectar"),
    RowPackets => ("Packets", "Paquetes"),
    RowBeats => ("Heartbeats", "Latidos"),
    RowLastHeard => ("Last heard", "\u{da}ltimo o\u{ed}do"),
    HeardAgo => ("{n} ms ago", "hace {n} ms"),
    RowEncoder => ("Encoder", "Codificador"),
    RowEncode => ("Encode", "Codificar"),
    BitrateScale => ("{mbps} Mbps \u{b7} scale {scale}", "{mbps} Mbps \u{b7} escala {scale}"),
    RowPictures => ("Frames", "Im\u{e1}genes"),
    PicturesValue => ("{n}/s \u{b7} keys {keys}/s", "{n}/s \u{b7} claves {keys}/s"),
    RowRepair => ("Repair", "Reparaci\u{f3}n"),
    RepairValue => (
        "resent {resent} \u{b7} NACK {nacks} \u{b7} key req. {keys}",
        "reenv {resent} \u{b7} NACK {nacks} \u{b7} pet. clave {keys}"
    ),
    RowShown => ("Shown", "Mostradas"),
    PacketsViewerValue => (
        "missed {missed} \u{b7} rebuilt {rebuilt} \u{b7} repaired {repaired} \u{b7} lost {lost}",
        "perd {missed} \u{b7} rec {rebuilt} \u{b7} rep {repaired} \u{b7} ca\u{ed}das {lost}"
    ),
    RowNackKeys => ("NACK / keys", "NACK / claves"),
    RowQuality => ("Quality", "Calidad"),
    RowLatency => ("Latency", "Latencia"),
    LatencyValue => ("{avg} \u{b7} max {max} ms", "{avg} \u{b7} m\u{e1}x {max} ms"),
    RowDecoder => ("Decoder", "Decodificador"),
    RowDecode => ("Decode", "Decodificar"),
    GraphFrames => (
        "bars 0\u{2013}{top} ms \u{b7} line {line} ms",
        "barras 0\u{2013}{top} ms \u{b7} l\u{ed}nea {line} ms"
    ),
    RunAheadOffWhy => ("off \u{b7} {why}", "no \u{b7} {why}"),
    OffSetting => ("disabled", "desactivado"),
    OffUnsupported => ("unavailable", "no disponible"),
    OffWarmUp => ("starting up", "arrancando"),
    OffLoading => ("loading", "cargando"),
    OffInexact => ("inexact core", "core inexacto"),
    OffNoRoom => ("no headroom", "sin margen"),

    // The way to a player.
    RouteDirect => ("direct", "directa"),
    RouteServer => ("server", "servidor"),
    RouteServerTcp => ("server (TCP)", "servidor (TCP)"),
    RouteVia => ("via {name}", "v\u{ed}a {name}"),
    RouteViaOther => ("via another player", "v\u{ed}a otro jugador"),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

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
            for lang in [Lang::En, Lang::Es] {
                assert!(!lang.text(key).trim().is_empty(), "{key:?} is empty in {lang:?}");
            }
        }
    }

    #[test]
    fn languages_use_the_same_placeholders() {
        for &key in Key::ALL {
            assert_eq!(
                placeholders(Lang::En.text(key)),
                placeholders(Lang::Es.text(key)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn english_is_actually_translated() {
        // Texts that are the same in both languages are short names.
        for &key in Key::ALL {
            let text = Lang::En.text(key);
            if text == Lang::Es.text(key) {
                assert!(text.chars().count() < 30, "{key:?} looks untranslated: {text}");
            }
        }
    }

    #[test]
    fn spanish_has_no_english_leftovers() {
        for &key in Key::ALL {
            let text = Lang::Es.text(key);
            assert!(!text.contains(" the "), "{key:?}: {text}");
        }
    }

    #[test]
    fn placeholders_are_filled() {
        with_lang(Lang::En, || {
            assert_eq!(tn(Key::AndNMore, 3), "and 3 more");
            assert_eq!(tf(Key::ToastJoined, &[("name", "Ana")]), "Ana joined");
        });
        with_lang(Lang::Es, || {
            assert_eq!(tf(Key::ToastJoined, &[("name", "Ana")]), "Ana entró");
        });
    }

    #[test]
    fn locale_tags_map_to_languages() {
        assert_eq!(Lang::from_locale("es-MX"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("es_ES.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_locale("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_locale("fr-FR"), None);
        assert_eq!(Lang::from_locale(""), None);
    }

    #[test]
    fn tests_default_to_spanish_and_can_switch() {
        assert_eq!(lang(), Lang::Es);
        assert_eq!(with_lang(Lang::En, lang), Lang::En);
        assert_eq!(lang(), Lang::Es);
    }
}
