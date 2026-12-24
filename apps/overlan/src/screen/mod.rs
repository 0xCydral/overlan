//! The screens of the application.
//!
//! Each screen module follows the same shape: a `State` for what the user
//! typed or toggled, a `Msg` for its own events, an `update` returning an
//! optional [`Action`](crate::action::Action), and a `view`.
//!
//! A joined network is shown as a sidebar next to an inset sheet
//! ([`shell`]); each section draws the inside of the sheet: a list, and the
//! inspector at its right about what is chosen in it.

pub(crate) mod admin;
pub(crate) mod chat;
pub(crate) mod loading;
pub(crate) mod members;
mod network;
pub(crate) mod onboarding;
pub(crate) mod palette;
pub(crate) mod play;
pub(crate) mod removed;
pub(crate) mod reports;
pub(crate) mod settings;
pub(crate) mod shell;
pub(crate) mod unavailable;

use iced::{Color, Size};

use crate::action::Purpose;
use crate::i18n::Lang;
use crate::ipc::Tracker;

/// What every view needs to know about the application.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx<'a> {
    /// The interface language.
    pub(crate) lang: Lang,
    /// Animation time in seconds, see [`overlan_ui::anim`].
    pub(crate) seconds: f32,
    /// Requests in flight.
    pub(crate) pending: &'a Tracker<Purpose>,
    /// The room the page has. For the sidebar and what covers the window it
    /// is the size of the window.
    pub(crate) window: Size,
    /// How the window is divided, and the sizes that follow it.
    pub(crate) frame: shell::Frame,
}

impl Ctx<'_> {
    /// The animation time while a request matching `matches` is in flight,
    /// for the `loading` state of buttons.
    pub(crate) fn loading(&self, matches: impl Fn(&Purpose) -> bool) -> Option<f32> {
        self.pending.any(matches).then_some(self.seconds)
    }
}

/// The color of the cover of the game called `title`, when the library has
/// both. Give it to [`Plane::tint`](overlan_ui::widget::plane::Plane::tint)
/// for the card of a game: `card(..).tint(tint_of(library, title))`.
pub(crate) fn tint_of(library: &play::State, title: &str) -> Option<Color> {
    let game = library.game_titled(title)?;
    let [r, g, b] = library.covers.get(&game.path)?.tint;
    Some(Color::from_rgb8(r, g, b))
}
