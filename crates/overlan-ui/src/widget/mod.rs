//! Composed, stateless components.
//!
//! Every builder returns an [`iced::Element`] (or a widget convertible into
//! one) generic over the application's `Message` type. Animated components
//! take a time value in seconds, see [`crate::anim`].

pub mod anchor;
pub mod avatar;
pub mod badge;
pub mod button;
pub mod choice;
pub mod copy;
pub mod field;
pub mod game;
pub mod input;
pub mod kit;
pub mod list;
pub mod member;
pub mod menu;
pub mod modal;
pub mod notice;
pub mod power;
pub mod property;
pub mod scroll;
pub mod section;
pub mod segmented;
pub mod skeleton;
pub mod spinner;
pub mod status;
pub mod tag;
pub mod text;
pub mod toast;
pub mod toggle;
pub mod toolbar;
pub mod tooltip;
