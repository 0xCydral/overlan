//! The mouse on the overlay: the "Menu" button, clicking and dragging in the
//! menu and the other screens, the wheel, and the cursor going away when it
//! rests.
//!
//! With the menu (or another screen with buttons) closed, a click that hits
//! nothing of the overlay is the game's: it goes to [`Mouse`] as before (the
//! DS touch screen, a light gun, the Wii pointer).

use std::time::{Duration, Instant};

use winit::event::MouseScrollDelta;
use winit::event_loop::ActiveEventLoop;

use super::{App, Nav, shown_aspect};
use crate::libretro::host;
use crate::overlay::{Item, Page, Rect, Target};
use crate::session::Status;

/// How long the mouse can rest before the "Menu" button and the cursor go
/// away while playing.
pub(super) const POINTER_IDLE: Duration = Duration::from_secs(3);

/// Wheel notches a single event may turn into steps (a flood is a bug of the
/// mouse driver, not a wish).
const MAX_WHEEL_STEPS: i32 = 5;

/// Pixels of a touchpad's scroll that count as one notch of a wheel.
const PIXELS_PER_NOTCH: f64 = 40.0;

impl App {
    /// A screen with buttons is up: the cursor stays and clicks are for it.
    pub(super) fn interactive(&self) -> bool {
        self.menu.is_some()
            || matches!(
                self.last_status,
                Some(Status::Lobby { .. } | Status::Paused { decides: true, .. })
            )
    }

    /// The mouse moved a moment ago.
    pub(super) fn pointer_awake(&self, now: Instant) -> bool {
        self.pointer_moved
            .is_some_and(|moved| now.duration_since(moved) < POINTER_IDLE)
    }

    /// Whether the "Menu" button has a place in a window of `width` x
    /// `height` pixels, with the cursor where it is.
    pub(super) fn menu_button_fits(&self, width: u32, height: u32) -> bool {
        let playing = self.core.is_some() && !self.interactive();
        let console = self.console.as_deref().filter(|_| playing);
        let aspect = host::with(|h| shown_aspect(self.av.geometry, &h.frame));
        offers_menu_button(console, self.mouse.position(width, height, aspect).is_some())
    }

    /// What the cursor is over on the overlay (nothing for a plain panel).
    pub(super) fn hovered(&self) -> Option<Target> {
        let (x, y) = self.cursor_pixel()?;
        self.overlay
            .target_at(x, y)
            .filter(|target| *target != Target::Panel)
    }

    /// The cursor's window pixel.
    fn cursor_pixel(&self) -> Option<(i32, i32)> {
        #[allow(clippy::cast_possible_truncation)] // a position inside a window
        self.mouse
            .cursor()
            .map(|(x, y)| (x.floor() as i32, y.floor() as i32))
    }

    /// Hides the cursor while the mouse aims in the game (which draws its
    /// own pointer) and while it rests over the game; shows it again for the
    /// screens with buttons and when the mouse moves.
    pub(super) fn sync_cursor(&mut self) {
        let aiming = self.wii_pointer() && self.menu.is_none() && self.aim.mouse_aims();
        let resting = !self.interactive()
            && !self.mouse.buttons().left
            && self
                .pointer_moved
                .is_some_and(|moved| moved.elapsed() >= POINTER_IDLE);
        let hide = aiming || resting;
        if hide != self.cursor_hidden
            && let Some(window) = &self.window
        {
            window.set_cursor_visible(!hide);
            self.cursor_hidden = hide;
        }
    }

    /// The cursor moved to a window pixel.
    pub(super) fn cursor_moved(&mut self, x: f64, y: f64) {
        self.mouse.moved(x, y);
        self.pointer_moved = Some(Instant::now());
        if let Some(track) = self.drag {
            self.drag_volume(track, x);
        } else if self.menu.is_some() {
            self.select_under_cursor();
        }
    }

    /// Hovering a row selects it, as the keyboard would: the two never
    /// disagree about which row is the current one.
    fn select_under_cursor(&mut self) {
        let target = self.hovered();
        let Some(menu) = &mut self.menu else { return };
        if !matches!(menu.page, Page::Entries | Page::Seats) {
            return;
        }
        if let Some(Target::Row(row) | Target::Step(row, _) | Target::Slider(row)) = target {
            menu.selected = row;
        }
    }

    /// The left button went down or up.
    pub(super) fn left_button(&mut self, pressed: bool, event_loop: &ActiveEventLoop) {
        if pressed {
            if self.press(event_loop) {
                return;
            }
        } else if self.drag.take().is_some() {
            // The volume was applied as it moved; now it is kept.
            self.settings_changed();
        }
        self.mouse.button(pressed);
    }

    /// A press on the overlay; `false` when the game gets it.
    fn press(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let Some((x, y)) = self.cursor_pixel() else {
            return false;
        };
        let target = self.overlay.target_at(x, y);
        match route(target, self.menu.map(|menu| menu.page)) {
            Press::Overlay(target) => self.activate(target, f64::from(x), event_loop),
            Press::CloseMenu => self.menu = None,
            Press::Absorbed => {}
            Press::Game => return false,
        }
        true
    }

    /// Does what clicking `target` means.
    fn activate(&mut self, target: Target, x: f64, event_loop: &ActiveEventLoop) {
        match target {
            Target::Panel => {}
            Target::MenuButton => self.navigate(Nav::Toggle, event_loop),
            Target::Close => self.menu = None,
            Target::Back => self.navigate(Nav::Back, event_loop),
            Target::Row(row) => self.click_row(row, event_loop),
            Target::Step(row, forward) => {
                self.select_row(row);
                self.navigate(if forward { Nav::Right } else { Nav::Left }, event_loop);
            }
            Target::Slider(row) => {
                self.select_row(row);
                if let Some(track) = self.overlay.rect_of(target) {
                    self.drag = Some(track);
                    self.drag_volume(track, x);
                }
            }
            Target::Setup(part) => self.input.setup_click(part),
            // Start is the same press of a button, from the keyboard or here.
            Target::Begin => self.click_start = true,
            Target::Leave => event_loop.exit(),
            Target::Send => self.navigate(Nav::Accept, event_loop),
        }
    }

    fn select_row(&mut self, row: usize) {
        if let Some(menu) = &mut self.menu {
            menu.selected = row;
        }
    }

    /// A click on a row: what pressing Enter on it does. The volume only
    /// moves with its slider, and a player's seat only with its arrows.
    fn click_row(&mut self, row: usize, event_loop: &ActiveEventLoop) {
        self.select_row(row);
        let Some(page) = self.menu.map(|menu| menu.page) else {
            return;
        };
        let accept = match page {
            Page::Entries => self
                .menu_items()
                .get(row)
                .is_some_and(|item| *item != Item::Volume),
            Page::Seats => row >= self.session.seat_rows().len(),
            Page::Controls | Page::Setup | Page::Report => false,
        };
        if accept {
            self.navigate(Nav::Accept, event_loop);
        }
    }

    /// The volume follows the pointer along the slider's track.
    fn drag_volume(&mut self, track: Rect, x: f64) {
        let volume = volume_at(track, x);
        if volume != self.settings.volume || self.settings.muted {
            self.settings.volume = volume;
            self.settings.muted = false;
            self.audio.set_gain(self.settings.gain());
        }
    }

    /// The wheel: changes the value of the row under the cursor, or moves
    /// through a list that scrolls.
    pub(super) fn wheel(&mut self, delta: MouseScrollDelta, event_loop: &ActiveEventLoop) {
        let Some(menu) = self.menu else { return };
        #[allow(clippy::cast_possible_truncation)] // a few notches
        let notches = match delta {
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(position) => (position.y / PIXELS_PER_NOTCH) as f32,
        };
        self.wheel_travel += notches;
        #[allow(clippy::cast_possible_truncation)]
        let steps = (self.wheel_travel.trunc() as i32).clamp(-MAX_WHEEL_STEPS, MAX_WHEEL_STEPS);
        if steps == 0 {
            return;
        }
        self.wheel_travel = 0.0;
        let up = steps > 0;
        let nav = match menu.page {
            Page::Entries
                if self
                    .menu_items()
                    .get(menu.selected)
                    .is_some_and(|item| item.adjustable()) =>
            {
                if up {
                    Nav::Right
                } else {
                    Nav::Left
                }
            }
            Page::Entries | Page::Seats => {
                if up {
                    Nav::Up
                } else {
                    Nav::Down
                }
            }
            Page::Controls | Page::Setup | Page::Report => return,
        };
        for _ in 0..steps.abs() {
            self.navigate(nav, event_loop);
        }
    }
}

/// Whether the "Menu" button is offered while the cursor is (or is not) over
/// the picture of a game that `console` runs on this PC. The DS touch screen
/// and the Wii pointer reach that corner: a button there would take the click.
fn offers_menu_button(console: Option<&str>, over_picture: bool) -> bool {
    !(over_picture && matches!(console, Some("nds" | "wii")))
}

/// Where a press of the left button goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    /// To something drawn on the overlay.
    Overlay(Target),
    /// Outside the menu: it closes.
    CloseMenu,
    /// Taken, and nothing happens (a page that is not ready to be clicked).
    Absorbed,
    /// To the game: the touch screen, the light gun, the Wii pointer.
    Game,
}

/// Decides where a press goes: what is drawn under the cursor first, then
/// the menu (which takes every click while it is open) and only then the
/// game.
fn route(target: Option<Target>, menu: Option<Page>) -> Press {
    match (target, menu) {
        (Some(target), _) => Press::Overlay(target),
        // These keep what is half done: leaving them is their own button.
        (None, Some(Page::Setup | Page::Report)) => Press::Absorbed,
        (None, Some(_)) => Press::CloseMenu,
        (None, None) => Press::Game,
    }
}

/// The volume at window x `x` along a slider whose track is `track`.
fn volume_at(track: Rect, x: f64) -> u8 {
    let along = ((x - f64::from(track.x)) / f64::from(track.w.max(1))).clamp(0.0, 1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=100
    let volume = (along * 100.0).round() as u8;
    volume
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Rect {
        Rect {
            x: 100,
            y: 50,
            w: 200,
            h: 36,
        }
    }

    #[test]
    fn the_menu_button_is_the_overlays_not_the_games() {
        assert_eq!(
            route(Some(Target::MenuButton), None),
            Press::Overlay(Target::MenuButton)
        );
        assert_eq!(route(Some(Target::Begin), None), Press::Overlay(Target::Begin));
    }

    #[test]
    fn the_menu_button_keeps_off_a_picture_the_mouse_plays_on() {
        for console in ["nds", "wii"] {
            assert!(!offers_menu_button(Some(console), true), "{console}");
            assert!(
                offers_menu_button(Some(console), false),
                "{console}: the bars beside the picture are free"
            );
        }
        assert!(offers_menu_button(Some("snes"), true));
        assert!(offers_menu_button(None, true), "a shared screen");
    }

    #[test]
    fn a_click_that_hits_nothing_goes_to_the_game_unless_the_menu_is_open() {
        assert_eq!(route(None, None), Press::Game);
        assert_eq!(route(None, Some(Page::Entries)), Press::CloseMenu);
        assert_eq!(route(None, Some(Page::Setup)), Press::Absorbed);
        assert_eq!(
            route(None, Some(Page::Report)),
            Press::Absorbed,
            "what was written is not lost"
        );
        assert_eq!(
            route(Some(Target::Panel), Some(Page::Entries)),
            Press::Overlay(Target::Panel),
            "inside the panel is not outside"
        );
    }

    #[test]
    fn the_slider_reads_the_volume_from_the_pointer() {
        assert_eq!(volume_at(track(), 100.0), 0);
        assert_eq!(volume_at(track(), 200.0), 50);
        assert_eq!(volume_at(track(), 300.0), 100);
        assert_eq!(volume_at(track(), -40.0), 0, "dragged past the end");
        assert_eq!(volume_at(track(), 900.0), 100);
        assert_eq!(volume_at(track(), 250.0), 75);
    }
}
