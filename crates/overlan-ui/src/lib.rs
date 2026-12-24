//! Reusable iced widgets, theme and design tokens for Overlan.
//!
//! The design is dark and quiet, lit by one light from above: planes are soft
//! gradients with a brighter top edge ([`style::light`]), text carries the
//! hierarchy, and color is kept for people, the route in use and what is
//! live. Everything is derived from a single set of tokens.
//!
//! # Modules
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`theme`] | Color, metric and font tokens, and the iced [`Theme`](iced::Theme) |
//! | [`style`] | Style functions for stock iced widgets (buttons, inputs, containers, scrollables) |
//! | [`widget`] | Composed, stateless components |
//! | [`icon`] | The inline SVG icon set |
//! | [`anim`] | The animation clock and easing functions |
//! | [`fx`] | The subtle GPU effects, and their switch |
//! | [`brand`] | The app icon |
//!
//! A runnable visual reference of every component lives in
//! `examples/gallery.rs`:
//!
//! ```text
//! cargo run -p overlan-ui --example gallery
//! ```
//!
//! # Using the theme
//!
//! Hand [`theme::overlan`] to the application so stock widgets (and the
//! window background) match the design system:
//!
//! ```no_run
//! use overlan_ui::theme;
//!
//! fn main() -> iced::Result {
//!     iced::application(State::default, update, view)
//!         .theme(|_state: &State| theme::overlan())
//!         .window_size(iced::Size::new(400.0, 660.0))
//!         .run()
//! }
//!
//! #[derive(Default)]
//! struct State;
//!
//! #[derive(Debug, Clone)]
//! enum Message {}
//!
//! fn update(_state: &mut State, _message: Message) {}
//!
//! fn view(_state: &State) -> iced::Element<'_, Message> {
//!     iced::widget::text("hello").into()
//! }
//! ```
//!
//! Colors, sizes and fonts are plain constants in [`theme::color`],
//! [`theme::metrics`] and [`theme::font`]; never hard-code values in a view.
//!
//! # Using components
//!
//! Components are free functions or small builders that return
//! [`iced::Element`]s generic over the application's `Message` type. They own
//! no state: the application keeps the state (selected member, toggle value,
//! dialog open) and passes it in on every `view`.
//!
//! ```
//! use overlan_ui::icon::Icon;
//! use overlan_ui::widget::button::{self, Variant};
//! use overlan_ui::theme::metrics::Metrics;
//! use overlan_ui::widget::section::section;
//!
//! #[derive(Clone)]
//! enum Message {
//!     Connect,
//! }
//!
//! fn view<'a>() -> iced::Element<'a, Message> {
//!     let m = Metrics::default();
//!     section(
//!         &m,
//!         "Network",
//!         button::button("Connect")
//!             .icon(Icon::Power)
//!             .variant(Variant::Primary)
//!             .metrics(&m)
//!             .on_press(Message::Connect),
//!     )
//! }
//! ```
//!
//! ## Conventions
//!
//! - A button, toggle or row without a message is disabled and drawn as such.
//! - Overlays ([`widget::modal::modal`], [`widget::toast::toast_layer`]) take an
//!   `Option` and always return a stack whose first child is the page, so
//!   the page keeps its widget state (scroll offset, focus) while an overlay
//!   comes and goes.
//! - Widgets that take [`Metrics`](theme::metrics::Metrics) grow with the
//!   window; build it once per view.
//! - Text that must stay on one line uses [`widget::truncate::truncate`],
//!   which measures its room: iced 0.14 has no native ellipsis. Text that may be long wraps at word or
//!   glyph level and never overflows its card.
//!
//! # Animation
//!
//! Animated components ([`widget::spinner::spinner`],
//! [`widget::skeleton::skeleton`] and the `loading` state of
//! [`widget::button::Button`]) take a time in seconds from the caller. Keep an
//! [`anim::Clock`] in the application state and tick it from
//! [`anim::frames`], but only subscribe while something animated is visible.
//!
//! # Icons
//!
//! [`icon::Icon`] values are small SVG documents embedded as strings. They are
//! painted with black strokes and recolored at draw time through iced's SVG
//! color filter, so one source serves every color: see [`icon`].

#![warn(missing_docs)]

pub mod anim;
pub mod brand;
pub mod fx;
pub mod icon;
pub mod style;
pub mod theme;
pub mod widget;
