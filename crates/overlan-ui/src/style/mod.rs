//! Style functions for iced widgets.
//!
//! Each submodule exposes plain functions (or a small enum plus a function)
//! that can be handed to the `.style(..)` method of the matching stock iced
//! widget. The composed components in [`crate::widget`] are built on them.

pub mod button;
pub mod container;
pub mod input;
pub mod light;
pub mod scrollable;
