//! Calls into a core that draws with OpenGL.

#![allow(unsafe_code)]

use super::ffi::HwRenderCallback;
use super::host;

/// What the core asked for, if it draws with OpenGL.
pub(crate) fn request() -> Option<HwRenderCallback> {
    host::with(|h| h.hw)
}

/// Tells the core its OpenGL context is ready (also after it was lost).
pub(crate) fn context_reset() {
    if let Some(reset) = request().and_then(|hw| hw.context_reset) {
        // SAFETY: the core's callback, called with its context current.
        unsafe { reset() };
    }
}

/// Tells the core its OpenGL context is about to go.
pub(crate) fn context_destroy() {
    if let Some(destroy) = request().and_then(|hw| hw.context_destroy) {
        // SAFETY: the core's callback, called with its context current.
        unsafe { destroy() };
    }
}
