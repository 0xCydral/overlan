//! Composed, stateless components.
//!
//! Every builder returns an [`iced::Element`] (or a widget convertible into
//! one) generic over the application's `Message` type. Animated components
//! take a time value in seconds, see [`crate::anim`].

pub mod anchor;
pub mod avatar;
pub mod button;
pub mod cover;
pub mod dropdown;
pub mod field;
pub mod hug;
pub mod input;
pub mod keycap;
pub mod kinds;
pub mod kit;
pub mod list;
pub mod menu;
pub mod modal;
pub mod notice;
pub mod path_map;
pub mod ping;
pub mod plane;
pub mod progress;
pub mod property;
pub mod radio;
pub mod rich;
pub mod route;
pub mod say;
pub mod scroll;
pub mod section;
pub mod segmented;
pub mod shot;
pub mod skeleton;
pub mod spinner;
pub mod stacked;
pub mod status;
pub mod text;
pub mod toast;
pub mod toggle;
pub mod tooltip;
pub mod truncate;

#[cfg(test)]
mod robust;
