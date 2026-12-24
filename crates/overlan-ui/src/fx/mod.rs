//! Subtle effects drawn on the GPU, over an interface that is complete
//! without them.
//!
//! There are four: a faint ambient light on the sheet
//! ([`Plane::ambient`](crate::widget::plane::Plane::ambient)), a pulse on the
//! route in use ([`crate::widget::route`]), light on the edge of the plane
//! under the pointer ([`crate::widget::plane`]), and the colors that drift in
//! the face of someone who plays ([`crate::widget::avatar::playing`]).
//!
//! The application says with [`set`] whether they are wanted and whether
//! the window is in use; until then nothing is drawn. This is kept per
//! thread, for the one that draws the interface, so the widgets need no
//! argument for it. The effects need the `wgpu` renderer. If a shader does
//! not build or the device is lost they go away, with one line in the log.
//!
//! Nothing here runs on its own: a widget asks for its next frame only
//! while the window is in use and something of it moves.

pub(crate) mod face;
mod paint;
pub(crate) mod pulse;

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::advanced::mouse;
use iced::{Color, Event, Point, Rectangle, Vector, window};
use iced_wgpu::primitive::Renderer as _;

pub(crate) use paint::{Kind, Paint, Slot};

use crate::theme::color;

/// Time between two frames of the ambient light and the pulse.
pub(crate) const FRAME: Duration = Duration::from_millis(33);
/// Time between two frames of a face: it moves about a pixel in a second.
pub(crate) const SLOW_FRAME: Duration = Duration::from_millis(100);
/// Time between two frames of the light under the pointer.
const QUICK_FRAME: Duration = Duration::from_millis(16);
/// The longest step of a clock: after a pause things go on, not jump.
const LONGEST_STEP: f32 = 0.12;

/// Whether the effects can still be drawn.
#[derive(Debug, Default)]
pub(crate) struct Health {
    failed: AtomicBool,
}

impl Health {
    pub(crate) fn good(&self) -> bool {
        !self.failed.load(Ordering::Relaxed)
    }

    /// Turns the effects off for good; only the first reason is logged.
    pub(crate) fn fail(&self, reason: &str) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            tracing::warn!(reason, "the effects are off: they cannot be drawn on this PC");
        }
    }
}

thread_local! {
    /// They are wanted.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The window is in use, so they may move.
    static AWAKE: Cell<bool> = const { Cell::new(false) };
    static HEALTH: RefCell<Arc<Health>> = RefCell::default();
}

/// Says whether the effects are wanted (`on`) and whether the window is in
/// use (`awake`: it has the focus). Without the focus they stay still and
/// cost nothing.
pub fn set(on: bool, awake: bool) {
    ON.set(on);
    AWAKE.set(awake);
}

/// The health shared with the painter of this thread.
fn health() -> Arc<Health> {
    HEALTH.with_borrow(Arc::clone)
}

/// The effects can be drawn with `renderer`.
pub(crate) fn shown(renderer: &iced::Renderer) -> bool {
    ON.get() && matches!(renderer, iced::Renderer::Primary(_)) && HEALTH.with_borrow(|health| health.good())
}

/// The effects can be drawn, and may move.
pub(crate) fn moving(renderer: &iced::Renderer) -> bool {
    AWAKE.get() && shown(renderer)
}

/// Draws one patch of an effect.
pub(crate) fn draw(renderer: &mut iced::Renderer, place: Rectangle, paint: Paint) {
    // A patch never needs more; a larger one could be refused by the GPU.
    const LARGEST: f32 = 8192.0;
    if place.width >= 1.0 && place.height >= 1.0 && place.width < LARGEST && place.height < LARGEST {
        renderer.draw_primitive(place, paint);
    }
}

/// When `event` is a new frame, its time.
pub(crate) const fn frame(event: &Event) -> Option<Instant> {
    match event {
        Event::Window(window::Event::RedrawRequested(now)) => Some(*now),
        _ => None,
    }
}

/// Measures the time between the frames of one widget.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Beat {
    last: Option<Instant>,
}

impl Beat {
    /// Seconds since the last frame: none in the first one, and never a
    /// long step after a pause.
    pub(crate) fn step(&mut self, now: Instant) -> f32 {
        let step = self
            .last
            .replace(now)
            .map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32());
        step.min(LONGEST_STEP)
    }

    /// The next frame starts from a standstill.
    pub(crate) const fn rest(&mut self) {
        self.last = None;
    }
}

/// How much of the way to its goal something goes in `step` seconds, if it
/// goes most of it in `time`.
pub(crate) fn ease(step: f32, time: f32) -> f32 {
    1.0 - (-step / time).exp()
}

// ----- the ambient light ---------------------------------------------------

/// How far down the sheet the ambient light reaches.
const AMBIENT_REACH: f32 = 300.0;
/// Its strength where it is strongest; a third of that on average.
const AMBIENT_STRENGTH: f32 = 0.022;
/// The time it takes to turn most of the way to another color.
const AMBIENT_TURN: f32 = 1.6;

/// The color of the ambient light: a cool white, or near the `tint` of the
/// cover of the game this device hosts.
#[must_use]
pub fn light_of(tint: Option<Color>) -> Color {
    let Some(tint) = tint else {
        return color::AMBIENT;
    };
    let top = tint.r.max(tint.g).max(tint.b).max(0.01);
    let near = |channel: f32| 0.35 + 0.65 * channel / top;
    Color::from_rgb(near(tint.r), near(tint.g), near(tint.b))
}

/// The ambient light of a sheet: its color, on the way to another one.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Ambient {
    color: Option<Color>,
    beat: Beat,
}

impl Ambient {
    /// Goes on towards `goal`; returns when it needs the next frame.
    pub(crate) fn turn(&mut self, goal: Color, now: Instant) -> Option<Instant> {
        let color = self.color.get_or_insert(goal);
        let away = (goal.r - color.r)
            .abs()
            .max((goal.g - color.g).abs())
            .max((goal.b - color.b).abs());
        if away < 0.01 {
            *color = goal;
            self.beat.rest();
            return None;
        }
        let part = ease(self.beat.step(now), AMBIENT_TURN);
        color.r += (goal.r - color.r) * part;
        color.g += (goal.g - color.g) * part;
        color.b += (goal.b - color.b) * part;
        Some(now + FRAME)
    }

    /// Draws it on a sheet at `bounds` with corners of `radius`.
    pub(crate) fn draw(&self, renderer: &mut iced::Renderer, bounds: Rectangle, radius: f32, goal: Color) {
        let place = Rectangle {
            height: bounds.height.min(AMBIENT_REACH),
            ..bounds
        };
        let paint = Paint {
            kind: Kind::Ambient,
            body: Rectangle::with_size(bounds.size()),
            radius,
            colors: [
                (self.color.unwrap_or(goal), AMBIENT_STRENGTH),
                (Color::BLACK, 0.0),
                (Color::BLACK, 0.0),
            ],
            points: [0.0; 4],
            extra: 0.0,
            slot: Slot::default(),
        };
        draw(renderer, place, paint);
    }
}

// ----- the light on the edges ----------------------------------------------

/// How far from the pointer an edge is lit.
const EDGE_REACH: f32 = 180.0;
/// The time the light takes to come and go.
const EDGE_TIME: f32 = 0.1;

/// The light on the edge of one plane.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Edge {
    /// The pointer, from the corner of the plane.
    at: Point,
    /// From nothing to all of it.
    strength: f32,
    beat: Beat,
    /// The last frame.
    drawn: Option<Instant>,
}

impl Edge {
    /// Follows the pointer over a plane at `bounds`, of which `seen` is on
    /// screen; returns when it needs the next frame.
    pub(crate) fn follow(
        &mut self,
        event: &Event,
        cursor: mouse::Cursor,
        bounds: Rectangle,
        seen: Option<Rectangle>,
    ) -> Option<Instant> {
        let over = seen.and_then(|seen| cursor.position_over(seen));
        if let Some(now) = frame(event) {
            self.drawn = Some(now);
            if let Some(at) = over {
                self.at = Point::new(at.x - bounds.x, at.y - bounds.y);
            }
            let goal = if over.is_some() { 1.0 } else { 0.0 };
            if (goal - self.strength).abs() < 0.02 {
                self.strength = goal;
                self.beat.rest();
                return None;
            }
            self.strength += (goal - self.strength) * ease(self.beat.step(now), EDGE_TIME);
            return Some(now + QUICK_FRAME);
        }
        let moved = matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        );
        (moved && (over.is_some() || self.strength > 0.0))
            .then(|| self.drawn.map_or_else(Instant::now, |drawn| drawn + QUICK_FRAME))
    }

    /// No light, at once.
    pub(crate) const fn put_out(&mut self) {
        self.strength = 0.0;
        self.beat.rest();
    }

    /// Draws it, `most` strong at the pointer, on a plane at `bounds` with
    /// corners of `radius`.
    pub(crate) fn draw(&self, renderer: &mut iced::Renderer, bounds: Rectangle, radius: f32, most: f32) {
        if self.strength <= 0.0 {
            return;
        }
        let pointer = bounds.position() + Vector::new(self.at.x, self.at.y);
        let around = Rectangle {
            x: pointer.x - EDGE_REACH,
            y: pointer.y - EDGE_REACH,
            width: EDGE_REACH * 2.0,
            height: EDGE_REACH * 2.0,
        };
        let Some(place) = around.intersection(&bounds) else {
            return;
        };
        let paint = Paint {
            kind: Kind::Edge,
            body: Rectangle {
                x: bounds.x - place.x,
                y: bounds.y - place.y,
                ..bounds
            },
            radius,
            colors: [
                (Color::WHITE, most * self.strength),
                (Color::BLACK, 0.0),
                (Color::BLACK, 0.0),
            ],
            points: [pointer.x - place.x, pointer.y - place.y, EDGE_REACH, 0.0],
            extra: 0.0,
            slot: Slot::default(),
        };
        draw(renderer, place, paint);
    }
}

#[cfg(test)]
mod tests;
