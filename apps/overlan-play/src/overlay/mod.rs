//! What Overlan Play draws over the game: who plays and their ping, how
//! fast each player's game runs, short notices, the waiting room,
//! connection messages and the menu.
//!
//! The overlay is a picture the size of the window with a few opaque
//! panels (flat, Overlan's colours). It is drawn on the CPU only when
//! something on it changes; the presenters then copy just the panels over
//! the game picture (see [`Layer::rects`]).

pub(crate) mod nerd;
mod seats;
mod setup;
mod silhouette;
#[cfg(test)]
mod snapshots;
mod text;
mod widgets;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use self::text::{Fonts, Weight};
use self::widgets::Look;
use crate::filter::Filter;
use crate::i18n::{Key, t, tf, tn};
use crate::keymap::{self, Action, KeyMap};
use crate::session::speed::{Pace, SpeedView};
use crate::session::{PlayerView, SeatRow, Signal, Status};
use crate::settings::Settings;
use crate::share::preference::Preference;
use crate::share::quality::Quality;
use crate::share::stream::Which;
use crate::share::{QualityView, ViewerQuality, Why, light_stream};

/// Overlan's colours (`overlan-ui`'s theme).
mod color {
    pub(super) const PANEL: u32 = 0x16_191E;
    pub(super) const RAISED: u32 = 0x1C_1F25;
    pub(super) const BORDER: u32 = 0x25_2930;
    pub(super) const SELECT: u32 = 0x1F_2B40;
    pub(super) const TEXT: u32 = 0xE6_E8EB;
    pub(super) const TEXT_2: u32 = 0xA9_AFB9;
    pub(super) const MUTED: u32 = 0x73_7A85;
    pub(super) const ACCENT: u32 = 0x3D_7EFF;
    pub(super) const SUCCESS: u32 = 0x2F_B37A;
    pub(super) const WARN: u32 = 0xD6_A23D;
    pub(super) const DANGER: u32 = 0xE5_484D;
}

/// How long a notice stays.
const TOAST_FOR: Duration = Duration::from_secs(4);
/// Notices shown at once.
const MAX_TOASTS: usize = 3;

/// A rectangle in window pixels (top-left origin).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) w: i32,
    pub(crate) h: i32,
}

/// What the pointer reaches on the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// The "Menu" button in the corner.
    MenuButton,
    /// Part of a dialog that does nothing: it takes the click so it does not
    /// count as "outside".
    Panel,
    /// The X of a dialog.
    Close,
    /// "‹ Back" of a page of the menu.
    Back,
    /// A row of the page that is open (an entry, a player).
    Row(usize),
    /// An arrow of a row: the row and whether it goes forward.
    Step(usize, bool),
    /// The volume slider of a row.
    Slider(usize),
    /// A part of "Configurar mando".
    Setup(setup::Hit),
    /// "Start" of the waiting room, or going on without the missing players.
    Begin,
    /// "Leave" of the waiting room.
    Leave,
    /// "Send" of the report page.
    Send,
}

/// The drawn overlay: window-sized pixels (`0x00RRGGBB`) of which only
/// `rects` are meant to be shown.
#[derive(Debug, Default)]
pub(crate) struct Layer {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<u32>,
    pub(crate) rects: Vec<Rect>,
    /// What the pointer reaches, in drawing order: the last region that
    /// contains a point wins.
    pub(crate) hits: Vec<(Rect, Target)>,
    /// Changes every time the pixels do (presenters upload it again).
    pub(crate) version: u64,
}

/// An entry of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Resume,
    Volume,
    Mute,
    Quality,
    /// The quality a viewer gets from the host.
    WatchQuality,
    /// Shared pictures enlarged by the graphics card's own AI.
    Enhance,
    /// How the picture is scaled to the window.
    Filter,
    ShowPlayers,
    ShowFps,
    Nerd,
    RunAhead,
    Fullscreen,
    Controls,
    /// "Report a problem" (only when diagnostics are on).
    Report,
    /// "Configurar mando".
    PadSetup,
    /// Who plays on which controller (the host's).
    Seats,
    /// How the Wii remote of port `.0` (0-based) is held.
    Wiimote(u8),
    Quit,
}

/// What the menu shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    /// The entries.
    Entries,
    /// The keyboard layout and the connected pads.
    Controls,
    /// "Configurar mando": testing and changing a controller or the keyboard.
    Setup,
    /// Who plays on which controller.
    Seats,
    /// One line about a problem, to send to the network's owner.
    Report,
}

/// The open menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) selected: usize,
    pub(crate) page: Page,
}

/// Everything the overlay shows, gathered by the app every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // independent flags of one picture
pub(crate) struct Facts {
    pub(crate) title: String,
    pub(crate) status: Status,
    pub(crate) players: Vec<PlayerView>,
    /// How fast each player's game runs (empty when playing alone).
    pub(crate) speeds: Vec<SpeedView>,
    pub(crate) settings: Settings,
    /// The picture filter in use.
    pub(crate) filter: Filter,
    /// The menu's entries (they depend on the session).
    pub(crate) items: Vec<Item>,
    pub(crate) menu: Option<Menu>,
    pub(crate) fullscreen: bool,
    /// The game is paused (the menu is open while playing alone).
    pub(crate) paused: bool,
    /// The status changed only a moment ago (passing messages show only
    /// then).
    pub(crate) fresh: bool,
    /// What to call each connected controller, or `None` when gamepads
    /// are unavailable (the controls page lists them).
    pub(crate) controllers: Option<Vec<String>>,
    /// Who plays on which controller (the host's menu).
    pub(crate) seats: Vec<SeatRow>,
    /// "Configurar mando", while it is open.
    pub(crate) setup: Option<crate::remap::View>,
    /// The keys of the keyboard, for the controls page.
    pub(crate) keys: crate::keymap::KeyMap,
    /// The advanced panel, when it is on (refreshed a few times a second).
    pub(crate) nerd: Option<std::sync::Arc<nerd::View>>,
    /// What the menu says about the picture quality (only while it is open).
    pub(crate) quality: QualityNote,
    /// What the player has written on the report page.
    pub(crate) report: String,
    /// How each player holds the Wii remote (empty unless this is a Wii game).
    pub(crate) styles: Vec<crate::wiimote::Style>,
    /// What the pointer is over, while the overlay can be clicked.
    pub(crate) hover: Option<Target>,
    /// The mouse moved a moment ago: show the "Menu" button.
    pub(crate) menu_button: bool,
}

/// The lines under the menu's entries about the shared picture: what a
/// viewer gets, or what each viewer gets when sharing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct QualityNote {
    /// A viewer's entry that cannot be used (the host is too old).
    pub(crate) unavailable: bool,
    pub(crate) lines: Vec<String>,
}

/// What was drawn last, to redraw only on change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scene {
    size: (u32, u32),
    scale_milli: u32,
    facts: Facts,
    toasts: Vec<String>,
}

/// The overlay.
#[derive(Debug)]
pub(crate) struct Overlay {
    fonts: Fonts,
    bodies: silhouette::Bodies,
    layer: Layer,
    scene: Option<Scene>,
    toasts: VecDeque<(String, Instant)>,
}

impl Overlay {
    pub(crate) fn new() -> Self {
        Self {
            fonts: Fonts::new(),
            bodies: silhouette::Bodies::default(),
            layer: Layer::default(),
            scene: None,
            toasts: VecDeque::new(),
        }
    }

    /// Shows a short notice.
    pub(crate) fn toast(&mut self, text: String) {
        self.toasts.push_back((text, Instant::now()));
        while self.toasts.len() > MAX_TOASTS {
            self.toasts.pop_front();
        }
    }

    /// Redraws when anything changed; returns whether it did.
    pub(crate) fn update(&mut self, facts: &Facts, size: (u32, u32), scale: f64, now: Instant) -> bool {
        self.toasts
            .retain(|(_, since)| now.duration_since(*since) < TOAST_FOR);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small positive factor
        let scene = Scene {
            size,
            scale_milli: (scale.clamp(0.5, 4.0) * 1000.0) as u32,
            facts: facts.clone(),
            toasts: self.toasts.iter().map(|(t, _)| t.clone()).collect(),
        };
        if self.scene.as_ref() == Some(&scene) {
            return false;
        }
        self.draw(&scene);
        self.scene = Some(scene);
        true
    }

    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }

    /// What the pointer reaches at a point of the window (in pixels): the
    /// last thing drawn there.
    pub(crate) fn target_at(&self, x: i32, y: i32) -> Option<Target> {
        self.layer
            .hits
            .iter()
            .rev()
            .find(|(rect, _)| x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h)
            .map(|&(_, target)| target)
    }

    /// Where a target was drawn (a slider being dragged follows it).
    pub(crate) fn rect_of(&self, target: Target) -> Option<Rect> {
        self.layer
            .hits
            .iter()
            .rev()
            .find(|&&(_, t)| t == target)
            .map(|&(rect, _)| rect)
    }

    fn draw(&mut self, scene: &Scene) {
        let (width, height) = scene.size;
        let layer = &mut self.layer;
        layer.width = width;
        layer.height = height;
        layer.pixels.clear();
        layer.pixels.resize(width as usize * height as usize, 0);
        layer.rects.clear();
        layer.hits.clear();
        layer.version = layer.version.wrapping_add(1);
        if width < 64 || height < 64 {
            return;
        }
        let mut painter = Painter {
            fonts: &mut self.fonts,
            bodies: &mut self.bodies,
            layer,
            scale: f64::from(scene.scale_milli) / 1000.0,
            hover: scene.facts.hover,
        };
        let facts = &scene.facts;
        let lobby = matches!(facts.status, Status::Lobby { .. });
        if let Some(menu) = facts.menu {
            painter.menu(facts, menu, scene.toasts.last().map(String::as_str));
        } else if lobby {
            painter.lobby(facts);
        } else if facts.status == Status::Unstable {
            // The game still runs: a small notice in a corner, not a message
            // over its middle.
            painter.pill(color::WARN, t(Key::UnstableTitle), t(Key::UnstableBody));
        } else if let Some((title, lines, tone)) = banner(&facts.status)
            && (facts.fresh || !matches!(facts.status, Status::Left))
        {
            let action = matches!(facts.status, Status::Paused { decides: true, .. })
                .then(|| (t(Key::PausedGoOn), Target::Begin));
            painter.banner(&title, &lines, tone, action);
        }
        if !lobby && facts.menu.is_none() && facts.settings.show_players && facts.players.len() > 1 {
            painter.players(&facts.players);
        }
        if !lobby && facts.menu.is_none() && facts.settings.show_fps && facts.speeds.len() > 1 {
            painter.speeds(&facts.speeds);
        }
        if !lobby
            && facts.menu.is_none()
            && let Some(view) = &facts.nerd
        {
            painter.nerd(view);
        }
        if facts.menu.is_none() && facts.menu_button {
            painter.menu_button();
        }
        // With the menu open the newest notice takes the menu's hint line
        // instead of covering its last rows.
        if facts.menu.is_none() {
            painter.toasts(&scene.toasts);
        }
    }
}

/// The message for a status that needs one: title, lines of text and colour.
fn banner(status: &Status) -> Option<(String, Vec<String>, u32)> {
    let plain = |title: Key, body: Key, tone| Some((t(title).to_owned(), vec![t(body).to_owned()], tone));
    match status {
        Status::Connecting => plain(Key::ConnectingTitle, Key::ConnectingBody, color::ACCENT),
        Status::Waiting => plain(Key::WaitingTitle, Key::WaitingBody, color::ACCENT),
        Status::Stalled { name, seconds } => Some((
            tf(Key::StalledTitle, &[("name", name)]),
            vec![seconds.map_or_else(|| t(Key::StalledBodySoon).to_owned(), |n| tn(Key::StalledBody, n))],
            color::WARN,
        )),
        Status::Left => plain(Key::LeftTitle, Key::LeftBody, color::MUTED),
        Status::Closed => plain(Key::ClosedTitle, Key::ClosedBody, color::DANGER),
        Status::HostLeft => plain(Key::HostLeftTitle, Key::HostLeftBody, color::MUTED),
        Status::Dropped => plain(Key::DroppedTitle, Key::DroppedBody, color::MUTED),
        Status::Desynced => plain(Key::DesyncedTitle, Key::DesyncedBody, color::DANGER),
        Status::Resuming => plain(Key::ResumingTitle, Key::ResumingBody, color::ACCENT),
        Status::Reconnecting { secs } => Some((
            t(Key::ReconnectingTitle).to_owned(),
            vec![tf(Key::ReconnectingBody, &[("secs", &secs.to_string())])],
            color::WARN,
        )),
        Status::Paused {
            waiting,
            secs,
            decides,
        } => Some((
            tf(Key::PausedTitle, &[("names", &elide(&waiting.join(", "), 40))]),
            vec![
                t(if *decides {
                    Key::PausedBodyHost
                } else {
                    Key::PausedBodyGuest
                })
                .to_owned(),
                tf(
                    Key::PausedCountdown,
                    &[("time", &format!("{}:{:02}", secs / 60, secs % 60))],
                ),
            ],
            color::WARN,
        )),
        _ => None,
    }
}

/// How a menu entry shows its value, and so how the mouse changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    /// An action: nothing to show.
    Action,
    /// Opens a page: its value, if any, and a `›`.
    Page,
    /// A value that cannot be changed here.
    Value,
    /// A value with `‹` and `›` to choose another.
    Choice,
    /// A volume between 0 and 100.
    Slider(u8),
    /// Yes or no.
    Switch(bool),
}

impl Item {
    /// Whether the left and right keys (and the wheel) change the entry.
    pub(crate) fn adjustable(self) -> bool {
        matches!(
            self,
            Self::Volume | Self::Quality | Self::WatchQuality | Self::Filter | Self::Nerd | Self::Wiimote(_)
        )
    }
}

/// How an entry looks and is changed.
fn item_control(item: Item, facts: &Facts) -> Control {
    let settings = &facts.settings;
    match item {
        Item::Resume | Item::Quit => Control::Action,
        Item::Volume => Control::Slider(settings.volume),
        Item::Mute => Control::Switch(!settings.muted),
        Item::ShowPlayers => Control::Switch(settings.show_players),
        Item::ShowFps => Control::Switch(settings.show_fps),
        Item::RunAhead => Control::Switch(settings.run_ahead),
        Item::Enhance => Control::Switch(settings.enhance),
        Item::Fullscreen => Control::Switch(facts.fullscreen),
        Item::WatchQuality if facts.quality.unavailable => Control::Value,
        Item::Quality | Item::WatchQuality | Item::Filter | Item::Nerd | Item::Wiimote(_) => Control::Choice,
        Item::Controls | Item::Report | Item::PadSetup | Item::Seats => Control::Page,
    }
}

/// The text of a menu entry: its name and its value (switches and sliders
/// are drawn, not written; a slider has its percentage).
fn item_text(item: Item, facts: &Facts) -> (&'static str, String) {
    let settings = &facts.settings;
    match item {
        Item::Resume => (
            t(if facts.paused {
                Key::MenuContinue
            } else {
                Key::MenuResume
            }),
            String::new(),
        ),
        Item::Volume => (t(Key::MenuVolume), format!("{} %", settings.volume)),
        Item::Mute => (t(Key::MenuSound), String::new()),
        Item::Quality => (t(Key::MenuPictureQuality), settings.quality.label().to_owned()),
        Item::Filter => (t(Key::MenuPictureFilter), facts.filter.label().to_owned()),
        Item::WatchQuality => (
            t(Key::MenuPictureQuality),
            if facts.quality.unavailable {
                t(Key::Unavailable).to_owned()
            } else {
                settings.watch_quality.label().to_owned()
            },
        ),
        Item::Enhance => (t(Key::MenuEnhance), String::new()),
        Item::ShowPlayers => (t(Key::MenuShowPlayers), String::new()),
        Item::ShowFps => (t(Key::MenuShowFps), String::new()),
        Item::Nerd => (
            t(Key::MenuAdvancedStats),
            t(if !settings.nerd {
                Key::No
            } else if settings.nerd_compact {
                Key::StatsCompact
            } else {
                Key::StatsFull
            })
            .to_owned(),
        ),
        Item::RunAhead => (t(Key::MenuRunAhead), String::new()),
        Item::Fullscreen => (t(Key::MenuFullscreen), String::new()),
        Item::Controls => (t(Key::MenuControls), String::new()),
        Item::Report => (t(Key::MenuReport), String::new()),
        Item::PadSetup => (
            t(Key::MenuPadSetup),
            match facts.controllers.as_ref().map_or(0, Vec::len) {
                // With no controller the screen sets up the keyboard.
                0 => t(Key::Keyboard).to_owned(),
                1 => t(Key::PadsOne).to_owned(),
                n => tn(Key::PadsMany, n),
            },
        ),
        Item::Seats => (t(Key::MenuSeats), tn(Key::SeatsCount, facts.seats.len())),
        Item::Wiimote(port) => {
            let style = facts.styles.get(usize::from(port)).copied().unwrap_or_default();
            let value = t(style.key()).to_owned();
            // Everyone at a shared screen has a remote: say whose it is.
            let value = if facts.styles.len() > 1 {
                format!(
                    "{} \u{b7} {value}",
                    tn(Key::DefaultPlayerName, u32::from(port) + 1)
                )
            } else {
                value
            };
            (t(Key::MenuWiimote), value)
        }
        Item::Quit => (t(Key::MenuQuit), String::new()),
    }
}

/// The keys of some actions, as the controls page writes them.
fn key_row(keys: &KeyMap, actions: &[Action], separator: &str) -> String {
    actions
        .iter()
        .map(|action| keys.key(*action).map_or("\u{2013}", keymap::label))
        .collect::<Vec<_>>()
        .join(separator)
}

/// The keyboard layout, for the controls page: keys and what they do. The
/// first rows follow what the player set in "Configurar mando".
fn controls(keys: &KeyMap) -> Vec<(String, &'static str)> {
    let arrows = [Action::Up, Action::Right, Action::Down, Action::Left];
    let default = KeyMap::default();
    let arrows_row = if arrows.iter().all(|a| keys.key(*a) == default.key(*a)) {
        t(Key::ArrowsRow).to_owned()
    } else {
        key_row(keys, &arrows, "  ")
    };
    let pair = |a: Action, b: Action| key_row(keys, &[a, b], "  \u{b7}  ");
    vec![
        (arrows_row, t(Key::ActionDpad)),
        (pair(Action::East, Action::South), "A  ·  B"),
        (pair(Action::North, Action::West), "X  ·  Y"),
        (pair(Action::LeftShoulder, Action::RightShoulder), "L  ·  R"),
        (pair(Action::LeftTrigger, Action::RightTrigger), "L2  ·  R2"),
        (pair(Action::Start, Action::Select), "Start  ·  Select"),
        (
            key_row(
                keys,
                &[
                    Action::StickUp,
                    Action::StickLeft,
                    Action::StickDown,
                    Action::StickRight,
                ],
                "  ",
            ),
            t(Key::ActionRightStick),
        ),
        ("F11".to_owned(), t(Key::MenuFullscreen)),
        ("F3".to_owned(), t(Key::ActionToggleFps)),
        ("Ctrl+F3  ·  F4".to_owned(), t(Key::ActionStatsView)),
        ("Esc".to_owned(), t(Key::HeadingMenu)),
        (t(Key::ControllerRow).to_owned(), t(Key::ActionGuide)),
    ]
}

/// The controllers lines of the controls page (at most four pads).
fn controller_lines(controllers: Option<&[String]>) -> Vec<String> {
    const MAX: usize = 4;
    match controllers {
        None => vec![t(Key::ControllersUnavailable).to_owned()],
        Some([]) => vec![t(Key::ControllersNone).to_owned()],
        Some(names) => {
            let mut lines: Vec<String> = names
                .iter()
                .take(MAX)
                .map(|name| tf(Key::ControllerConnectedLine, &[("name", &elide(name, 32))]))
                .collect();
            if names.len() > MAX {
                lines.push(tn(Key::AndNMore, names.len() - MAX));
            }
            lines
        }
    }
}

/// Draws panels and text onto the layer.
struct Painter<'a> {
    fonts: &'a mut Fonts,
    bodies: &'a mut silhouette::Bodies,
    layer: &'a mut Layer,
    scale: f64,
    /// What the pointer is over (drawn highlighted).
    hover: Option<Target>,
}

impl Painter<'_> {
    /// `value` logical pixels in window pixels.
    #[allow(clippy::cast_possible_truncation)] // on-screen sizes
    fn px(&self, value: f64) -> i32 {
        (value * self.scale).round() as i32
    }

    fn font(&self, size: f64) -> u32 {
        u32::try_from(self.px(size)).unwrap_or(12).max(8)
    }

    fn fill(&mut self, rect: Rect, colour: u32) {
        let (w, h) = (
            i32::try_from(self.layer.width).unwrap_or(0),
            i32::try_from(self.layer.height).unwrap_or(0),
        );
        let (x0, y0) = (rect.x.clamp(0, w), rect.y.clamp(0, h));
        let (x1, y1) = ((rect.x + rect.w).clamp(0, w), (rect.y + rect.h).clamp(0, h));
        for y in y0..y1 {
            #[allow(clippy::cast_sign_loss)] // clamped above
            let row = (y * w) as usize;
            #[allow(clippy::cast_sign_loss)]
            self.layer.pixels[row + x0 as usize..row + x1 as usize].fill(colour);
        }
    }

    /// Makes `rect` something the pointer reaches.
    fn hit(&mut self, rect: Rect, target: Target) {
        self.layer.hits.push((rect, target));
    }

    /// A panel that takes the clicks inside it (the menu and its pages).
    fn dialog(&mut self, rect: Rect) {
        self.panel(rect);
        self.hit(rect, Target::Panel);
    }

    /// The highlight of the selected row: its colour and a blue bar.
    fn select(&mut self, line: Rect) {
        self.fill(line, color::SELECT);
        self.fill(
            Rect {
                x: line.x,
                y: line.y,
                w: self.px(3.0),
                h: line.h,
            },
            color::ACCENT,
        );
    }

    /// An opaque panel with a thin border, shown over the game.
    fn panel(&mut self, rect: Rect) {
        let (w, h) = (
            i32::try_from(self.layer.width).unwrap_or(0),
            i32::try_from(self.layer.height).unwrap_or(0),
        );
        let rect = Rect {
            x: rect.x.max(0),
            y: rect.y.max(0),
            w: rect.w.min(w - rect.x.max(0)),
            h: rect.h.min(h - rect.y.max(0)),
        };
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        self.fill(rect, color::BORDER);
        let border = self.px(1.0).max(1);
        self.fill(
            Rect {
                x: rect.x + border,
                y: rect.y + border,
                w: rect.w - 2 * border,
                h: rect.h - 2 * border,
            },
            color::PANEL,
        );
        self.layer.rects.push(rect);
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: i32, baseline: i32, text: &str, size: f64, weight: Weight, colour: u32) {
        let px = self.font(size);
        let stride = self.layer.width as usize;
        self.fonts.draw(
            &mut self.layer.pixels,
            stride,
            x,
            baseline,
            text,
            px,
            weight,
            colour,
        );
    }

    fn width(&mut self, text: &str, size: f64, weight: Weight) -> i32 {
        let px = self.font(size);
        self.fonts.width(text, px, weight)
    }

    /// `text` in lines of regular type no wider than `max`, broken at spaces.
    fn wrap(&mut self, text: &str, size: f64, max: i32) -> Vec<String> {
        let mut lines = vec![String::new()];
        for word in text.split(' ') {
            let line = lines.last().map_or("", String::as_str);
            let longer = format!("{line} {word}");
            if line.is_empty() {
                lines.pop();
                lines.push(word.to_owned());
            } else if self.width(&longer, size, Weight::Regular) > max {
                lines.push(word.to_owned());
            } else {
                lines.pop();
                lines.push(longer);
            }
        }
        lines
    }

    /// A filled dot of `colour` centred on (`cx`, `cy`).
    fn dot(&mut self, cx: i32, cy: i32, radius: i32, colour: u32) {
        let stride = i32::try_from(self.layer.width).unwrap_or(0);
        let height = i32::try_from(self.layer.height).unwrap_or(0);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (x, y) = (cx + dx, cy + dy);
                if dx * dx + dy * dy <= radius * radius
                    && (0..stride).contains(&x)
                    && (0..height).contains(&y)
                {
                    #[allow(clippy::cast_sign_loss)] // checked to be inside
                    let at = (y * stride + x) as usize;
                    self.layer.pixels[at] = colour;
                }
            }
        }
    }

    fn window(&self) -> (i32, i32) {
        (
            i32::try_from(self.layer.width).unwrap_or(0),
            i32::try_from(self.layer.height).unwrap_or(0),
        )
    }

    /// The players and their ping, in the top-left corner.
    fn players(&mut self, players: &[PlayerView]) {
        let (pad, row, size) = (self.px(10.0), self.px(24.0), 13.0);
        let lines: Vec<(String, String, u32)> = players.iter().map(player_line).collect();
        let name_w = lines
            .iter()
            .map(|(name, _, _)| self.width(name, size, Weight::Regular))
            .max()
            .unwrap_or(0);
        let ping_w = lines
            .iter()
            .map(|(_, ping, _)| self.width(ping, size, Weight::Regular))
            .max()
            .unwrap_or(0);
        let dot = self.px(4.0);
        let width = pad * 2 + dot * 2 + self.px(10.0) + name_w + self.px(16.0) + ping_w;
        let rows = i32::try_from(lines.len()).unwrap_or(0);
        let rect = Rect {
            x: self.px(12.0),
            y: self.px(12.0),
            w: width,
            h: pad * 2 + row * rows - self.px(4.0),
        };
        self.panel(rect);
        for (index, (name, ping, colour)) in lines.iter().enumerate() {
            let top = rect.y + pad + row * i32::try_from(index).unwrap_or(0);
            let middle = top + self.px(9.0);
            self.dot(rect.x + pad + dot, middle, dot, *colour);
            let baseline = top + self.px(14.0);
            let x = rect.x + pad + dot * 2 + self.px(10.0);
            self.text(x, baseline, name, size, Weight::Regular, color::TEXT);
            let ping_x = rect.x + rect.w - pad - self.width(ping, size, Weight::Regular);
            self.text(ping_x, baseline, ping, size, Weight::Regular, color::TEXT_2);
        }
    }

    /// Every player's frames per second, small, in the top-right corner:
    /// the speed in the player's colour when it falls behind.
    fn speeds(&mut self, speeds: &[SpeedView]) {
        let (w, _) = self.window();
        let (pad, row, size) = (self.px(8.0), self.px(20.0), 12.0);
        let lines: Vec<(String, String, u32)> = speeds.iter().map(speed_line).collect();
        let name_w = lines
            .iter()
            .map(|(name, _, _)| self.width(name, size, Weight::Regular))
            .max()
            .unwrap_or(0);
        let fps_w = lines
            .iter()
            .map(|(_, fps, _)| self.width(fps, size, Weight::Bold))
            .max()
            .unwrap_or(0);
        let width = pad * 2 + name_w + self.px(14.0) + fps_w;
        let rows = i32::try_from(lines.len()).unwrap_or(0);
        let mut rect = Rect {
            x: w - self.px(12.0) - width,
            y: self.px(12.0),
            w: width,
            h: pad * 2 + row * rows - self.px(4.0),
        };
        // A narrow window with long names: below the players, not over them.
        let gap = self.px(8.0);
        if let Some(below) = self
            .layer
            .rects
            .iter()
            .filter(|r| r.x < rect.x + rect.w + gap && rect.x < r.x + r.w + gap && r.y < rect.y + rect.h)
            .map(|r| r.y + r.h + gap)
            .max()
        {
            rect.y = below;
        }
        self.panel(rect);
        for (index, (name, fps, colour)) in lines.iter().enumerate() {
            let top = rect.y + pad + row * i32::try_from(index).unwrap_or(0);
            let baseline = top + self.px(12.0);
            self.text(rect.x + pad, baseline, name, size, Weight::Regular, color::TEXT_2);
            let fps_x = rect.x + rect.w - pad - self.width(fps, size, Weight::Bold);
            self.text(fps_x, baseline, fps, size, Weight::Bold, *colour);
        }
    }

    /// Short notices, bottom centre.
    fn toasts(&mut self, toasts: &[String]) {
        let (w, h) = self.window();
        let mut bottom = h - self.px(20.0);
        let gap = self.px(8.0);
        for toast in toasts.iter().rev() {
            let text_w = self.width(toast, 14.0, Weight::Regular);
            let mut rect = Rect {
                x: (w - text_w) / 2 - self.px(16.0),
                y: bottom - self.px(36.0),
                w: text_w + self.px(32.0),
                h: self.px(36.0),
            };
            // In a narrow window a corner notice (unstable connection, the
            // Menu button) is in the way: the toast goes above it.
            let blocker = self
                .layer
                .rects
                .iter()
                .filter(|r| {
                    r.y > h / 2
                        && widgets::overlaps(
                            **r,
                            Rect {
                                y: rect.y - gap,
                                h: rect.h + 2 * gap,
                                ..rect
                            },
                        )
                })
                .map(|r| r.y - gap)
                .min();
            if let Some(top) = blocker {
                rect.y = top - rect.h;
            }
            self.panel(rect);
            self.text(
                rect.x + self.px(16.0),
                rect.y + self.px(23.0),
                toast,
                14.0,
                Weight::Regular,
                color::TEXT,
            );
            bottom = rect.y - self.px(8.0);
        }
    }

    /// A centred message: a title and lines of text, and a button when the
    /// player has something to decide.
    fn banner(&mut self, title: &str, lines: &[String], tone: u32, action: Option<(&str, Target)>) {
        let (w, h) = self.window();
        let room = w - self.px(72.0);
        // A narrow window cuts a title with long names and wraps the lines.
        let mut chars = title.chars().count();
        let mut title = title.to_owned();
        while chars > 1 && self.width(&title, 17.0, Weight::Bold) > room {
            chars -= 1;
            title = elide(&title, chars);
        }
        let lines: Vec<String> = lines
            .iter()
            .flat_map(|line| self.wrap(line, 14.0, room))
            .collect();
        let mut text_w = self.width(&title, 17.0, Weight::Bold);
        for line in &lines {
            text_w = text_w.max(self.width(line, 14.0, Weight::Regular));
        }
        let text_w = text_w.min(room);
        let rows = i32::try_from(lines.len()).unwrap_or(1).max(1);
        let button_room = if action.is_some() { self.px(44.0) } else { 0 };
        let height = self.px(60.0) + self.px(28.0) * rows + button_room;
        let rect = Rect {
            x: (w - text_w) / 2 - self.px(24.0),
            y: h / 2 - height / 2,
            w: text_w + self.px(48.0),
            h: height,
        };
        self.panel(rect);
        self.fill(
            Rect {
                x: rect.x,
                y: rect.y,
                w: self.px(3.0),
                h: rect.h,
            },
            tone,
        );
        self.text(
            rect.x + self.px(24.0),
            rect.y + self.px(36.0),
            &title,
            17.0,
            Weight::Bold,
            color::TEXT,
        );
        for (index, line) in lines.iter().enumerate() {
            let baseline = rect.y + self.px(64.0) + self.px(26.0) * i32::try_from(index).unwrap_or(0);
            self.text(
                rect.x + self.px(24.0),
                baseline,
                line,
                14.0,
                Weight::Regular,
                color::TEXT_2,
            );
        }
        if let Some((label, target)) = action {
            let width = self.button_width(label);
            let last = rect.y + self.px(64.0) + self.px(26.0) * (rows - 1);
            self.button(
                Rect {
                    x: rect.x + self.px(24.0),
                    y: last + self.px(14.0),
                    w: width,
                    h: self.px(30.0),
                },
                label,
                Look::Primary,
                target,
            );
        }
    }

    /// The waiting room.
    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    fn lobby(&mut self, facts: &Facts) {
        let Status::Lobby {
            players,
            max,
            hosting,
        } = facts.status
        else {
            return;
        };
        let (w, h) = self.window();
        let row = self.px(34.0);
        let slots = i32::try_from(max.max(players)).unwrap_or(0);
        let width = self.px(440.0).min(w - self.px(24.0));
        let height = self.px(84.0) + row * slots + self.px(100.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: (h - height) / 2,
            w: width,
            h: height,
        };
        self.panel(rect);
        let left = rect.x + self.px(24.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::WaitingRoom),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        let title = elide(&facts.title, 44);
        self.text(
            left,
            rect.y + self.px(62.0),
            &title,
            13.0,
            Weight::Regular,
            color::TEXT_2,
        );
        let count = format!("{players}/{max}");
        let count_w = self.width(&count, 15.0, Weight::Bold);
        self.text(
            rect.x + rect.w - self.px(24.0) - count_w,
            rect.y + self.px(38.0),
            &count,
            15.0,
            Weight::Bold,
            color::TEXT_2,
        );

        let mut top = rect.y + self.px(84.0);
        for slot in 0..max.max(players) {
            let line = Rect {
                x: left,
                y: top,
                w: rect.w - self.px(48.0),
                h: row - self.px(6.0),
            };
            self.fill(line, color::RAISED);
            let baseline = line.y + self.px(19.0);
            let number = format!("{}", slot + 1);
            self.text(
                line.x + self.px(12.0),
                baseline,
                &number,
                13.0,
                Weight::Bold,
                color::MUTED,
            );
            match facts.players.get(slot) {
                Some(player) => {
                    let mut name = elide(&player.name, 28);
                    if player.me {
                        name = format!("{name}  {}", t(Key::YouTag));
                    }
                    self.text(
                        line.x + self.px(36.0),
                        baseline,
                        &name,
                        14.0,
                        Weight::Regular,
                        color::TEXT,
                    );
                    if slot == 0 {
                        let tag = t(Key::HostTag);
                        let tag_w = self.width(tag, 12.0, Weight::Regular);
                        self.text(
                            line.x + line.w - self.px(12.0) - tag_w,
                            baseline,
                            tag,
                            12.0,
                            Weight::Regular,
                            color::MUTED,
                        );
                    } else {
                        self.dot(
                            line.x + line.w - self.px(16.0),
                            line.y + line.h / 2,
                            self.px(4.0),
                            color::SUCCESS,
                        );
                    }
                }
                None => {
                    self.text(
                        line.x + self.px(36.0),
                        baseline,
                        t(Key::SlotFree),
                        14.0,
                        Weight::Regular,
                        color::MUTED,
                    );
                }
            }
            top += row;
        }
        let hint = match (hosting, players >= 2) {
            (true, true) => t(Key::LobbyStart).to_owned(),
            (true, false) => t(Key::LobbyInvite).to_owned(),
            (false, _) => {
                let host = facts.players.first().map_or(t(Key::TheHost), |p| p.name.as_str());
                tf(Key::LobbyWaitingFor, &[("host", &elide(host, 24))])
            }
        };
        let colour = if hosting && players >= 2 {
            color::ACCENT
        } else {
            color::TEXT_2
        };
        self.text(left, top + self.px(24.0), &hint, 14.0, Weight::Bold, colour);
        // Everyone can leave; the host starts once there are enough players.
        let (leave, begin) = (t(Key::LobbyLeaveButton), t(Key::LobbyStartButton));
        let (y, h) = (top + self.px(44.0), self.px(32.0));
        let mut right = rect.x + rect.w - self.px(24.0);
        let w = self.button_width(leave);
        right -= w;
        self.button(Rect { x: right, y, w, h }, leave, Look::Plain, Target::Leave);
        if hosting {
            let w = self.button_width(begin);
            right -= self.px(8.0) + w;
            let look = if players >= 2 {
                Look::Primary
            } else {
                Look::Disabled
            };
            self.button(Rect { x: right, y, w, h }, begin, look, Target::Begin);
        }
    }

    /// "Report a problem": one line of the player's words, sent with the
    /// numbers of this game to the network's owner.
    /// A notice (it could not be saved) takes the second line for a moment.
    fn report_page(&mut self, facts: &Facts, notice: Option<&str>) {
        let (w, h) = self.window();
        let width = self.px(480.0).min(w - self.px(24.0));
        let height = self.px(216.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: ((h - height) / 2).max(0),
            w: width,
            h: height,
        };
        self.dialog(rect);
        self.header(rect, false);
        let left = rect.x + self.px(24.0);
        let inner = rect.w - self.px(48.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::MenuReport),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        self.text(
            left,
            rect.y + self.px(62.0),
            t(Key::ReportHelp),
            13.0,
            Weight::Regular,
            color::TEXT_2,
        );
        let (more, tone) = notice.map_or((t(Key::ReportHelpMore), color::TEXT_2), |n| (n, color::TEXT));
        self.text(left, rect.y + self.px(80.0), more, 13.0, Weight::Regular, tone);
        let field = Rect {
            x: left,
            y: rect.y + self.px(100.0),
            w: inner,
            h: self.px(40.0),
        };
        self.fill(field, color::RAISED);
        // The end of what was written is what shows, with a caret.
        let mut shown = format!("{}|", facts.report);
        while self.width(&shown, 14.0, Weight::Regular) > field.w - self.px(24.0) {
            shown.remove(0);
        }
        self.text(
            field.x + self.px(12.0),
            field.y + self.px(25.0),
            &shown,
            14.0,
            Weight::Regular,
            color::TEXT,
        );
        let (cancel, send) = (t(Key::ActionCancel), t(Key::ReportSend));
        let (y, h) = (rect.y + rect.h - self.px(20.0) - self.px(32.0), self.px(32.0));
        let mut right = rect.x + rect.w - self.px(24.0);
        let w = self.button_width(send);
        right -= w;
        let look = if facts.report.trim().is_empty() {
            Look::Plain
        } else {
            Look::Primary
        };
        self.button(Rect { x: right, y, w, h }, send, look, Target::Send);
        let w = self.button_width(cancel);
        right -= self.px(8.0) + w;
        self.button(Rect { x: right, y, w, h }, cancel, Look::Plain, Target::Back);
        self.text(
            left,
            y + h / 2 + self.px(5.0),
            t(Key::ReportHint),
            13.0,
            Weight::Regular,
            color::MUTED,
        );
    }

    /// The menu (or one of its pages).
    #[allow(clippy::too_many_lines)] // one panel, drawn top to bottom
    fn menu(&mut self, facts: &Facts, menu: Menu, notice: Option<&str>) {
        let (w, h) = self.window();
        match menu.page {
            Page::Setup => return self.setup_page(facts),
            Page::Seats => return self.seats_page(facts, menu),
            Page::Report => return self.report_page(facts, notice),
            Page::Controls => return self.controls_page(facts),
            Page::Entries => {}
        }
        let items = i32::try_from(facts.items.len()).unwrap_or(0);
        let notes = i32::try_from(facts.quality.lines.len()).unwrap_or(0);
        let full_notes = if notes > 0 {
            self.px(18.0) * notes + self.px(16.0)
        } else {
            0
        };
        // A small window closes the rows up so every entry still fits; when
        // that is not enough the lines about the quality give way first, so
        // the title and the close button never leave the window.
        let fit = |note_h: i32| (h - self.px(16.0) - self.px(120.0) - note_h) / items.max(1);
        let note_h = if fit(full_notes) >= self.px(26.0) {
            full_notes
        } else {
            0
        };
        let row = self.px(40.0).min(fit(note_h)).max(self.px(15.0));
        let width = self.px(420.0).min(w - self.px(24.0));
        let height = self.px(84.0) + row * items + note_h + self.px(36.0);
        let rect = Rect {
            x: (w - width) / 2,
            y: ((h - height) / 2).max(0),
            w: width,
            h: height,
        };
        self.dialog(rect);
        self.header(rect, false);
        let left = rect.x + self.px(24.0);
        let heading = t(if facts.paused {
            Key::HeadingPause
        } else {
            Key::HeadingMenu
        });
        self.text(
            left,
            rect.y + self.px(38.0),
            heading,
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        if !facts.paused {
            let note = t(Key::GameKeepsRunning);
            let note_w = self.width(note, 12.0, Weight::Regular);
            self.text(
                rect.x + rect.w - self.px(52.0) - note_w,
                rect.y + self.px(37.0),
                note,
                12.0,
                Weight::Regular,
                color::MUTED,
            );
        }
        let mut top = rect.y + self.px(60.0);
        for (index, &item) in facts.items.iter().enumerate() {
            let line = Rect {
                x: rect.x + self.px(12.0),
                y: top,
                w: rect.w - self.px(24.0),
                h: row - self.px(4.0),
            };
            self.hit(line, Target::Row(index));
            if index == menu.selected {
                self.select(line);
            }
            let (name, value) = item_text(item, facts);
            let colour = if item == Item::Quit {
                color::DANGER
            } else {
                color::TEXT
            };
            let baseline = line.y + line.h / 2 + self.px(5.0);
            self.text(
                line.x + self.px(14.0),
                baseline,
                name,
                14.0,
                Weight::Regular,
                colour,
            );
            self.entry_control(line, index, item_control(item, facts), &value);
            top += row;
        }
        if note_h > 0 {
            // What the quality entry gives, below the entries.
            self.fill(
                Rect {
                    x: left,
                    y: top + self.px(2.0),
                    w: rect.w - self.px(48.0),
                    h: self.px(1.0).max(1),
                },
                color::BORDER,
            );
            let mut baseline = top + self.px(24.0);
            for line in &facts.quality.lines {
                self.text(left, baseline, line, 12.5, Weight::Regular, color::TEXT_2);
                baseline += self.px(18.0);
            }
        }
        let (footer, tone) = notice.map_or((t(Key::MenuHint), color::MUTED), |n| (n, color::TEXT));
        self.text(
            left,
            rect.y + rect.h - self.px(16.0),
            footer,
            12.0,
            Weight::Regular,
            tone,
        );
    }

    /// The right end of a menu row: its value and what changes it.
    fn entry_control(&mut self, line: Rect, index: usize, control: Control, value: &str) {
        let right = line.x + line.w - self.px(14.0);
        let middle = line.y + line.h / 2;
        let baseline = middle + self.px(5.0);
        match control {
            Control::Action => {}
            Control::Value => {
                let value_w = self.width(value, 14.0, Weight::Regular);
                self.text(
                    right - value_w,
                    baseline,
                    value,
                    14.0,
                    Weight::Regular,
                    color::TEXT_2,
                );
            }
            Control::Page => {
                let chevron_w = self.width("\u{203a}", 16.0, Weight::Bold);
                self.text(
                    right - chevron_w,
                    baseline,
                    "\u{203a}",
                    16.0,
                    Weight::Bold,
                    color::MUTED,
                );
                if !value.is_empty() {
                    let value_w = self.width(value, 14.0, Weight::Regular);
                    self.text(
                        right - chevron_w - self.px(10.0) - value_w,
                        baseline,
                        value,
                        14.0,
                        Weight::Regular,
                        color::TEXT_2,
                    );
                }
            }
            Control::Choice => {
                let side = self.px(22.0).min(line.h - self.px(4.0));
                let arrow = |x| Rect {
                    x,
                    y: middle - side / 2,
                    w: side,
                    h: side,
                };
                self.arrow(arrow(right - side), true, index);
                let value_w = self.width(value, 14.0, Weight::Regular);
                let text_right = right - side - self.px(8.0);
                self.text(
                    text_right - value_w,
                    baseline,
                    value,
                    14.0,
                    Weight::Regular,
                    color::TEXT_2,
                );
                self.arrow(arrow(text_right - value_w - self.px(8.0) - side), false, index);
            }
            Control::Slider(percent) => {
                let reserved = self.width("100 %", 14.0, Weight::Regular);
                let value_w = self.width(value, 14.0, Weight::Regular);
                self.text(
                    right - value_w,
                    baseline,
                    value,
                    14.0,
                    Weight::Regular,
                    color::TEXT_2,
                );
                let track_w = self.px(110.0);
                let track = Rect {
                    x: right - reserved - self.px(14.0) - track_w,
                    y: line.y,
                    w: track_w,
                    h: line.h,
                };
                self.slider(track, percent, Target::Slider(index));
            }
            Control::Switch(on) => self.switch(right, middle, on),
        }
    }

    /// The keyboard layout and the controllers connected.
    fn controls_page(&mut self, facts: &Facts) {
        let (w, h) = self.window();
        let width = self.px(420.0).min(w - self.px(24.0));
        let pads = controller_lines(facts.controllers.as_deref());
        let rows = controls(&facts.keys);
        let lines = i32::try_from(rows.len()).unwrap_or(0);
        let pad_lines = i32::try_from(pads.len()).unwrap_or(0);
        // On a small window the rows close up so the page still fits.
        let fixed = self.px(104.0) + self.px(22.0) * pad_lines;
        let step = self
            .px(28.0)
            .min((h - self.px(16.0) - fixed) / lines.max(1))
            .max(self.px(18.0));
        let height = fixed + step * lines;
        let rect = Rect {
            x: (w - width) / 2,
            y: (h - height) / 2,
            w: width,
            h: height,
        };
        self.dialog(rect);
        self.header(rect, true);
        let left = rect.x + self.px(24.0);
        self.text(
            left,
            rect.y + self.px(38.0),
            t(Key::KeyboardControls),
            18.0,
            Weight::Bold,
            color::TEXT,
        );
        let mut baseline = rect.y + self.px(72.0);
        for (keys, action) in &rows {
            self.text(left, baseline, keys, 13.0, Weight::Bold, color::TEXT);
            self.text(
                left + self.px(150.0),
                baseline,
                action,
                13.0,
                Weight::Regular,
                color::TEXT_2,
            );
            baseline += step;
        }
        baseline += self.px(8.0);
        for line in &pads {
            self.text(left, baseline, line, 13.0, Weight::Regular, color::TEXT_2);
            baseline += self.px(22.0);
        }
        self.text(
            left,
            rect.y + rect.h - self.px(14.0),
            t(Key::ControlsBack),
            12.0,
            Weight::Regular,
            color::MUTED,
        );
    }
}

/// A player's line: name, ping text and the colour of their dot.
fn player_line(player: &PlayerView) -> (String, String, u32) {
    // A player who only watches has no number.
    let number = if player.number == 0 {
        "\u{2013}".to_owned()
    } else {
        player.number.to_string()
    };
    let mut name = format!("{number}  {}", elide(&player.name, 20));
    if player.me {
        name = format!("{name} {}", t(Key::YouTag));
    }
    let (ping, colour) = match player.signal {
        Signal::Me => (String::new(), color::ACCENT),
        Signal::Waiting => (t(Key::PingInRoom).to_owned(), color::MUTED),
        Signal::Connecting => (t(Key::PingConnecting).to_owned(), color::MUTED),
        Signal::Good { ping_ms: Some(ms) } => (format!("{ms} ms"), ping_colour(ms)),
        Signal::Good { ping_ms: None } => ("—".to_owned(), color::SUCCESS),
        Signal::Unstable => (t(Key::PingUnstable).to_owned(), color::WARN),
        Signal::Left => (t(Key::PingLeft).to_owned(), color::DANGER),
    };
    (name, ping, colour)
}

/// A line of the speeds panel: who, their frames per second and its colour
/// (plain at full speed, amber when clearly behind, red when far behind).
fn speed_line(speed: &SpeedView) -> (String, String, u32) {
    let number = if speed.number == 0 {
        "\u{2013}".to_owned()
    } else {
        speed.number.to_string()
    };
    let mut name = format!("{number}  {}", elide(&speed.name, 16));
    if speed.me {
        name = format!("{name} {}", t(Key::YouTag));
    }
    let Some(fps) = speed.fps else {
        return (name, "— fps".to_owned(), color::MUTED);
    };
    let colour = match speed.pace {
        Pace::Full => color::TEXT,
        Pace::Slow => color::WARN,
        Pace::VerySlow => color::DANGER,
    };
    (name, format!("{fps} fps"), colour)
}

/// Green while the ping feels local, yellow when noticeable, red beyond.
fn ping_colour(ms: u32) -> u32 {
    match ms {
        0..=80 => color::SUCCESS,
        81..=150 => color::WARN,
        _ => color::DANGER,
    }
}

/// `text` cut to `max` characters with an ellipsis.
fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Where this PC's picture comes from, which decides the quality entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Screen {
    /// The game runs here and nobody watches it: no quality entry.
    #[default]
    Own,
    /// This PC shares its screen: the picture quality it sends.
    Sharing,
    /// This PC watches a shared screen: the picture quality it asks for.
    Watching,
}

/// What a session adds to the menu beyond the entries every game has.
#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)] // what is there, each on its own
pub(crate) struct Offers {
    pub(crate) screen: Screen,
    /// The host can move players between controllers.
    pub(crate) seats: bool,
    /// This card can enhance a shared picture.
    pub(crate) enhance: bool,
    /// The picture filter can be chosen (OpenGL draws the picture).
    pub(crate) filters: bool,
    /// Problems can be reported to the network's owner.
    pub(crate) reporting: bool,
    /// Players holding a Wii remote, one menu row each to choose how.
    pub(crate) wiimotes: usize,
    /// A viewer's own controller port, when the host lets it choose how its
    /// Wii remote is held.
    pub(crate) my_remote: Option<u8>,
}

/// The menu entries for a session.
pub(crate) fn items(offers: Offers) -> Vec<Item> {
    let Offers {
        screen,
        seats,
        enhance,
        filters,
        reporting,
        wiimotes,
        my_remote,
    } = offers;
    let mut items = vec![Item::Resume, Item::Volume, Item::Mute];
    match screen {
        Screen::Sharing => items.push(Item::Quality),
        Screen::Watching => items.push(Item::WatchQuality),
        Screen::Own => {}
    }
    if enhance && screen == Screen::Watching {
        items.push(Item::Enhance);
    }
    if seats {
        items.push(Item::Seats);
    }
    if filters {
        items.push(Item::Filter);
    }
    items.extend([
        Item::ShowPlayers,
        Item::ShowFps,
        Item::Nerd,
        Item::RunAhead,
        Item::Fullscreen,
        Item::Controls,
    ]);
    if reporting {
        items.push(Item::Report);
    }
    items.push(Item::PadSetup);
    items.extend(
        (0..wiimotes)
            .filter_map(|port| u8::try_from(port).ok())
            .map(Item::Wiimote),
    );
    items.extend(my_remote.map(Item::Wiimote));
    items.push(Item::Quit);
    items
}

/// The lines under the menu for a viewer: what it gets now and why.
pub(crate) fn viewer_note(view: &QualityView) -> QualityNote {
    let received = match view.size {
        Some((_, height)) if view.fps > 0.0 => format!(
            "{height}p \u{b7} {:.0} fps \u{b7} {:.1} Mb/s",
            view.fps, view.mbps
        ),
        _ => t(Key::WaitingPicture).to_owned(),
    };
    let unavailable = view.supported == Some(false);
    let state = view.state;
    let why = t(if unavailable {
        Key::WhyHostOld
    } else if state.is_some_and(|s| s.limited) {
        Key::WhyHostLimited
    } else if view.supported == Some(true) && !view.acked {
        Key::WhyNotifying
    } else {
        match (view.pref, state.map(|s| s.stream)) {
            (Preference::Max, _) => Key::WhyAlwaysMain,
            (Preference::Saver, _) => Key::WhySaver,
            (Preference::Auto, Some(Which::Low)) => match state.and_then(|s| s.why) {
                Some(Why::SlowPc) => Key::WhySlowPc,
                Some(Why::NoHevc) => Key::WhyNoHevc,
                Some(Why::Link) | None => Key::WhyTight,
            },
            (Preference::Auto, _) => Key::WhyAdapts,
        }
    });
    QualityNote {
        unavailable,
        lines: vec![tf(Key::YouReceive, &[("what", &received)]), why.to_owned()],
    }
}

/// The lines under the host's menu: what each viewer gets.
pub(crate) fn host_note(viewers: &[ViewerQuality]) -> QualityNote {
    const SHOWN: usize = 3;
    let mut lines: Vec<String> = viewers
        .iter()
        .take(SHOWN)
        .map(|v| {
            let name = elide(&v.name, 16);
            if !v.supported {
                return tf(Key::ViewerOld, &[("name", &name)]);
            }
            let stream = if v.stream == Which::Low {
                light_stream(v.why)
            } else {
                t(Key::StreamMain)
            };
            format!("{name}: {} \u{b7} {stream}", v.pref.label())
        })
        .collect();
    if viewers.len() > SHOWN {
        lines.push(tn(Key::AndNMore, viewers.len() - SHOWN));
    }
    QualityNote {
        unavailable: false,
        lines,
    }
}

/// The quality after `quality`, going `forward` or back (wrapping).
pub(crate) fn next_quality(quality: Quality, forward: bool) -> Quality {
    let all = Quality::ALL;
    let index = all.iter().position(|q| *q == quality).unwrap_or(0);
    let next = if forward {
        (index + 1) % all.len()
    } else {
        (index + all.len() - 1) % all.len()
    };
    all[next]
}

#[cfg(test)]
mod tests {
    // Panicking is how tests fail.
    #![allow(clippy::expect_used)]

    use super::*;

    fn facts(status: Status) -> Facts {
        Facts {
            title: "Super Bomberman 3".into(),
            status,
            players: vec![
                PlayerView {
                    number: 1,
                    name: "Jean".into(),
                    me: true,
                    signal: Signal::Me,
                },
                PlayerView {
                    number: 2,
                    name: "AkiraRub".into(),
                    me: false,
                    signal: Signal::Good { ping_ms: Some(42) },
                },
            ],
            speeds: Vec::new(),
            settings: Settings::default(),
            items: items(Offers {
                filters: true,
                ..Offers::default()
            }),
            filter: Filter::Original,
            menu: None,
            fullscreen: false,
            seats: Vec::new(),
            paused: false,
            fresh: true,
            controllers: Some(vec!["DualSense".into()]),
            setup: None,
            keys: KeyMap::default(),
            hover: None,
            nerd: None,
            quality: QualityNote::default(),
            report: String::new(),
            styles: Vec::new(),
            menu_button: false,
        }
    }

    #[test]
    fn the_overlay_redraws_only_on_change() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let playing = facts(Status::Playing { ping_ms: Some(42) });
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert_eq!(overlay.layer().rects.len(), 1, "the players panel");
        assert!(!overlay.update(&playing, (800, 600), 1.0, now));
        assert!(overlay.update(&playing, (1024, 768), 1.0, now));
        overlay.toast("AkiraRub entró".into());
        assert!(overlay.update(&playing, (1024, 768), 1.0, now));
        assert_eq!(overlay.layer().rects.len(), 2);
        assert!(overlay.update(
            &playing,
            (1024, 768),
            1.0,
            now + TOAST_FOR + Duration::from_secs(1)
        ));
        assert_eq!(overlay.layer().rects.len(), 1, "the notice went away");
    }

    #[test]
    fn the_waiting_room_and_menu_take_the_screen() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let lobby = facts(Status::Lobby {
            players: 2,
            max: 4,
            hosting: true,
        });
        assert!(overlay.update(&lobby, (800, 600), 1.5, now));
        assert_eq!(overlay.layer().rects.len(), 1);
        let mut menu = facts(Status::Solo);
        menu.menu = Some(Menu {
            selected: 2,
            page: Page::Entries,
        });
        menu.paused = true;
        assert!(overlay.update(&menu, (800, 600), 1.0, now));
        let rect = overlay.layer().rects[0];
        assert!(rect.x > 0 && rect.y > 0 && rect.x + rect.w < 800);
    }

    #[test]
    fn pings_have_colours_and_long_names_are_cut() {
        assert_eq!(ping_colour(30), color::SUCCESS);
        assert_eq!(ping_colour(120), color::WARN);
        assert_eq!(ping_colour(400), color::DANGER);
        assert_eq!(elide("Mario Kart Super Circuit", 10), "Mario Kar…");
        assert_eq!(next_quality(Quality::Auto, false), Quality::Low);
        // A viewer sees what it gets, and why.
        let view = QualityView {
            pref: Preference::Auto,
            supported: Some(true),
            acked: true,
            size: Some((1280, 720)),
            fps: 59.8,
            mbps: 4.14,
            ..QualityView::default()
        };
        let note = viewer_note(&view);
        assert_eq!(note.lines[0], "Recibes 720p · 60 fps · 4.1 Mb/s");
        assert!(!note.unavailable);
        let old = viewer_note(&QualityView {
            supported: Some(false),
            ..view
        });
        assert!(old.unavailable);
        assert_eq!(old.lines[1], "El anfitrión usa una versión anterior");
        assert_eq!(
            viewer_note(&QualityView::default()).lines[0],
            "Recibes esperando la imagen…"
        );
        assert_eq!(
            items(Offers {
                screen: Screen::Watching,
                ..Offers::default()
            })[3],
            Item::WatchQuality
        );
        assert_eq!(
            items(Offers {
                screen: Screen::Sharing,
                ..Offers::default()
            })[3],
            Item::Quality
        );
        assert!(!items(Offers::default()).contains(&Item::WatchQuality));
        // Only a viewer is offered the switch, and only where the card can.
        let enhancing = |screen, enhance| {
            items(Offers {
                screen,
                enhance,
                ..Offers::default()
            })
            .contains(&Item::Enhance)
        };
        assert!(enhancing(Screen::Watching, true));
        assert!(!enhancing(Screen::Watching, false));
        assert!(!enhancing(Screen::Sharing, true));
        assert!(!enhancing(Screen::Own, true));
        let wii = items(Offers {
            wiimotes: 2,
            ..Offers::default()
        });
        assert_eq!(
            wii[wii.len() - 3..],
            [Item::Wiimote(0), Item::Wiimote(1), Item::Quit]
        );
        assert!(
            !items(Offers::default())
                .iter()
                .any(|i| matches!(i, Item::Wiimote(_)))
        );
        let viewer = items(Offers {
            my_remote: Some(2),
            ..Offers::default()
        });
        assert_eq!(viewer[viewer.len() - 2..], [Item::Wiimote(2), Item::Quit]);
        assert_eq!(next_quality(Quality::Low, true), Quality::Auto);
    }

    #[test]
    fn the_speeds_panel_shows_who_falls_behind_and_hides() {
        let line = |fps, me| speed_line(&SpeedView::new(2, "AkiraRub", me, fps, Some(60.0)));
        assert_eq!(
            line(Some(59.6), false),
            ("2  AkiraRub".into(), "60 fps".into(), color::TEXT)
        );
        assert_eq!(line(Some(50.0), true).1, "50 fps");
        assert_eq!(line(Some(50.0), true).0, "2  AkiraRub (tú)");
        assert_eq!(line(Some(50.0), false).2, color::WARN);
        assert_eq!(line(Some(38.0), false).2, color::DANGER);
        assert_eq!(
            line(None, false).1,
            "— fps",
            "an older Overlan Play does not tell"
        );
        assert_eq!(line(None, false).2, color::MUTED);

        let mut overlay = Overlay::new();
        let now = Instant::now();
        let mut playing = facts(Status::Playing { ping_ms: Some(42) });
        playing.speeds = vec![
            SpeedView::new(1, "Jean", true, Some(60.0), Some(60.0)),
            SpeedView::new(2, "AkiraRub", false, Some(41.0), Some(60.0)),
        ];
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        let rects = overlay.layer().rects.clone();
        assert_eq!(rects.len(), 2, "players and speeds");
        assert!(
            rects[1].x + rects[1].w <= 800 && rects[1].x > 400,
            "top right: {:?}",
            rects[1]
        );
        playing.settings.show_fps = false;
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert_eq!(overlay.layer().rects.len(), 1, "hidden");
        playing.settings.show_fps = true;
        playing.speeds.truncate(1);
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert_eq!(overlay.layer().rects.len(), 1, "nothing to compare alone");
    }

    #[test]
    fn the_pointer_reaches_what_is_drawn() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let mut playing = facts(Status::Playing { ping_ms: Some(42) });
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert!(overlay.layer().hits.is_empty(), "nothing to click while playing");
        playing.menu_button = true;
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        let button = overlay.rect_of(Target::MenuButton).expect("the button is drawn");
        assert!(button.x > 400 && button.y > 300, "bottom right: {button:?}");
        assert_eq!(
            overlay.target_at(button.x + button.w / 2, button.y + button.h / 2),
            Some(Target::MenuButton)
        );
        assert_eq!(
            overlay.target_at(400, 300),
            None,
            "the game's middle is the game's"
        );
        // Moving onto it redraws once; resting on it does not.
        playing.hover = Some(Target::MenuButton);
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert!(!overlay.update(&playing, (800, 600), 1.0, now));
        playing.menu_button = false;
        playing.hover = None;
        assert!(overlay.update(&playing, (800, 600), 1.0, now));
        assert_eq!(
            overlay.target_at(button.x + 2, button.y + 2),
            None,
            "it went away"
        );
    }

    #[test]
    fn every_control_of_the_menu_can_be_clicked() {
        let mut overlay = Overlay::new();
        let mut open = facts(Status::Solo);
        open.menu = Some(Menu {
            selected: 0,
            page: Page::Entries,
        });
        assert!(overlay.update(&open, (800, 600), 1.0, Instant::now()));
        let at = |target| overlay.rect_of(target).expect("drawn");
        let middle = |r: Rect| (r.x + r.w / 2, r.y + r.h / 2);
        for index in 0..open.items.len() {
            let (x, y) = middle(at(Target::Row(index)));
            assert!(
                matches!(
                    overlay.target_at(x, y),
                    Some(Target::Row(row) | Target::Step(row, _) | Target::Slider(row)) if row == index
                ),
                "row {index}"
            );
        }
        let volume = open
            .items
            .iter()
            .position(|i| *i == Item::Volume)
            .expect("a volume row");
        let track = at(Target::Slider(volume));
        assert_eq!(
            overlay.target_at(track.x, track.y + 2),
            Some(Target::Slider(volume))
        );
        assert_eq!(
            overlay.target_at(track.x + track.w - 1, track.y + 2),
            Some(Target::Slider(volume))
        );
        let filter = open
            .items
            .iter()
            .position(|i| *i == Item::Filter)
            .expect("a filter row");
        let (back, forward) = (at(Target::Step(filter, false)), at(Target::Step(filter, true)));
        assert!(back.x + back.w <= forward.x, "‹ then ›");
        let switch = open
            .items
            .iter()
            .position(|i| *i == Item::Mute)
            .expect("a sound row");
        let (x, y) = middle(at(Target::Row(switch)));
        assert_eq!(
            overlay.target_at(x + 100, y),
            Some(Target::Row(switch)),
            "the whole row toggles"
        );
        let panel = overlay.layer().rects[0];
        assert_eq!(
            overlay.target_at(panel.x + 3, panel.y + panel.h - 3),
            Some(Target::Panel),
            "inside, between rows"
        );
        let close = at(Target::Close);
        assert!(close.x > panel.x + panel.w / 2 && close.y < panel.y + panel.h / 4);
        assert_eq!(overlay.target_at(2, 2), None, "outside the panel");
        assert_eq!(overlay.target_at(panel.x - 1, panel.y + 40), None);
    }

    #[test]
    fn every_page_can_be_left_with_the_mouse() {
        for (page, back, close) in [
            (Page::Controls, true, true),
            (Page::Seats, true, true),
            (Page::Report, true, true),
        ] {
            let mut overlay = Overlay::new();
            let mut scene = facts(Status::Solo);
            scene.menu = Some(Menu { selected: 0, page });
            scene.seats = vec![SeatRow {
                name: "Jean".into(),
                me: true,
                port: Some(0),
            }];
            assert!(overlay.update(&scene, (800, 600), 1.0, Instant::now()));
            assert_eq!(overlay.rect_of(Target::Back).is_some(), back, "{page:?}");
            assert_eq!(overlay.rect_of(Target::Close).is_some(), close, "{page:?}");
        }
    }

    #[test]
    fn a_message_never_runs_out_of_its_panel_in_a_narrow_window() {
        use crate::i18n::{Lang, with_lang};
        let pause = |name: &str, decides| Status::Paused {
            waiting: vec![name.into()],
            secs: 90,
            decides,
        };
        for lang in [Lang::En, Lang::Es] {
            with_lang(lang, || {
                for status in [
                    Status::Connecting,
                    Status::Waiting,
                    Status::Left,
                    Status::Closed,
                    Status::HostLeft,
                    Status::Dropped,
                    Status::Desynced,
                    Status::Resuming,
                    Status::Reconnecting { secs: 120 },
                    Status::Stalled {
                        name: "Ana".into(),
                        seconds: Some(12),
                    },
                    pause("Ana", true),
                    pause("Ana", false),
                    pause("Maximiliano Alejandro, Wanda Montgomery", false),
                ] {
                    let mut overlay = Overlay::new();
                    let mut scene = facts(status.clone());
                    scene.players.clear();
                    assert!(overlay.update(&scene, (480, 432), 1.0, Instant::now()));
                    let layer = overlay.layer();
                    let panel = layer.rects[0];
                    // The last pixels before the border are the panel's own.
                    let edge = panel.x + panel.w - 6;
                    for y in panel.y + 2..panel.y + panel.h - 2 {
                        let at = usize::try_from(y * 480 + edge).expect("inside the window");
                        assert_eq!(
                            layer.pixels[at],
                            color::PANEL,
                            "{lang:?} {status:?}: text reaches the edge at y {y}"
                        );
                    }
                }
            });
        }
    }

    #[test]
    fn a_failed_report_says_so_on_its_page() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let mut page = facts(Status::Solo);
        page.menu = Some(Menu {
            selected: 0,
            page: Page::Report,
        });
        page.report = "The sound crackles".into();
        assert!(overlay.update(&page, (800, 600), 1.0, now));
        let before = overlay.layer().pixels.clone();
        overlay.toast("It could not be saved".into());
        assert!(overlay.update(&page, (800, 600), 1.0, now));
        assert!(overlay.layer().pixels != before, "the notice shows");
    }

    #[test]
    fn the_waiting_room_and_a_pause_have_buttons() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let room = |players, hosting| {
            facts(Status::Lobby {
                players,
                max: 4,
                hosting,
            })
        };
        assert!(overlay.update(&room(2, true), (800, 600), 1.0, now));
        assert!(overlay.rect_of(Target::Begin).is_some() && overlay.rect_of(Target::Leave).is_some());
        // Alone, the host cannot start yet; a guest only leaves.
        assert!(overlay.update(&room(1, true), (800, 600), 1.0, now));
        assert!(overlay.rect_of(Target::Begin).is_none());
        assert!(overlay.update(&room(2, false), (800, 600), 1.0, now));
        assert!(overlay.rect_of(Target::Begin).is_none() && overlay.rect_of(Target::Leave).is_some());
        let paused = |decides| {
            facts(Status::Paused {
                waiting: vec!["Ana".into()],
                secs: 90,
                decides,
            })
        };
        assert!(overlay.update(&paused(true), (800, 600), 1.0, now));
        assert!(
            overlay.rect_of(Target::Begin).is_some(),
            "the host goes on without them"
        );
        assert!(overlay.update(&paused(false), (800, 600), 1.0, now));
        assert!(overlay.rect_of(Target::Begin).is_none(), "a guest cannot decide");
    }

    #[test]
    fn an_unstable_connection_is_a_corner_pill_but_a_stop_stays_centred() {
        let mut overlay = Overlay::new();
        let now = Instant::now();
        let centre = (400, 300);
        let covers = |overlay: &Overlay, (x, y): (i32, i32)| {
            overlay
                .layer()
                .rects
                .iter()
                .any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
        };
        let mut unstable = facts(Status::Unstable);
        unstable.menu_button = true;
        assert!(overlay.update(&unstable, (800, 600), 1.0, now));
        assert!(!covers(&overlay, centre), "the game stays visible");
        let pill = overlay
            .layer()
            .rects
            .iter()
            .copied()
            .find(|r| r.y > 500 && r.x < 100)
            .expect("a pill at the bottom left");
        assert!(pill.h < 50 && pill.w < 450, "small: {pill:?}");
        assert!(
            overlay
                .layer()
                .hits
                .iter()
                .all(|(r, _)| !widgets::overlaps(*r, pill)),
            "not clickable"
        );
        // A toast in a narrow window goes above it, never over it.
        overlay.toast("AkiraRub entró a la partida".into());
        assert!(overlay.update(&unstable, (512, 448), 1.0, now));
        let rects = &overlay.layer().rects;
        for (index, a) in rects.iter().enumerate() {
            for b in &rects[index + 1..] {
                assert!(!widgets::overlaps(*a, *b), "{a:?} over {b:?}");
            }
        }
        for status in [
            Status::Reconnecting { secs: 4 },
            Status::Desynced,
            Status::Paused {
                waiting: vec!["Ana".into()],
                secs: 30,
                decides: false,
            },
        ] {
            assert!(overlay.update(&facts(status.clone()), (800, 600), 1.0, now));
            assert!(covers(&overlay, centre), "{status:?} is shown in the middle");
        }
    }
    #[test]
    fn the_controls_page_lists_the_connected_pads() {
        assert_eq!(controller_lines(None), ["Mandos no disponibles: solo teclado"]);
        assert_eq!(controller_lines(Some(&[])), ["Ningún mando conectado"]);
        let pads: Vec<String> = ["DualSense", "Xbox", "Switch Pro", "GameCube", "Steam Controller"]
            .map(String::from)
            .to_vec();
        let lines = controller_lines(Some(&pads));
        assert_eq!(lines[0], "Mando conectado: DualSense");
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[4], "y 1 más");

        let mut overlay = Overlay::new();
        let mut page = facts(Status::Solo);
        page.menu = Some(Menu {
            selected: 0,
            page: Page::Controls,
        });
        assert!(overlay.update(&page, (800, 600), 1.0, Instant::now()));
    }
}
