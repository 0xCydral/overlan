//! Composed, stateless components.
//!
//! Every builder returns an [`iced::Element`] (or a widget convertible into
//! one) generic over the application's `Message` type. Animated components
//! take a time value in seconds, see [`crate::anim`].

pub mod button;
pub mod input;
pub mod power;
pub mod segmented;
pub mod spinner;
pub mod status;
pub mod text;
pub mod toggle;
