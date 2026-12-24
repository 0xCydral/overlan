//! Whether things on screen may move by themselves.

/// What decides it. Nothing moves until the window first gets the focus.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Motion {
    /// The window has the focus.
    pub(crate) focused: bool,
    /// The system shows animations, see [`wanted`].
    pub(crate) wanted: bool,
}

/// Animations are turned on in the system ("Animation effects" in the
/// accessibility settings of Windows). It asks Windows: call it off the
/// thread of the interface.
#[cfg(windows)]
pub(crate) fn wanted() -> bool {
    windows::UI::ViewManagement::UISettings::new()
        .and_then(|settings| settings.AnimationsEnabled())
        .unwrap_or_else(|error| {
            tracing::debug!(%error, "cannot tell whether Windows shows animations");
            true
        })
}

/// Other systems have no common switch for it.
#[cfg(not(windows))]
pub(crate) const fn wanted() -> bool {
    true
}
