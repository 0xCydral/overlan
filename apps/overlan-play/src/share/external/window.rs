//! Finding the shared program's picture on screen: its main window and,
//! inside it, the area the game is drawn in (Ryubing draws into a child
//! window titled `NativeWindow`, below its menu and above its status bar).

#![allow(unsafe_code)] // Windows APIs

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetClientRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::BOOL;

/// The title of the child window Ryubing draws the game in.
const RENDER_TITLE: &str = "NativeWindow";

/// A window handle that may cross threads (only its number is kept).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Handle(isize);

impl Handle {
    fn of(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }

    /// Whether the window still exists.
    pub(crate) fn alive(self) -> bool {
        // SAFETY: only reads the window table.
        unsafe { IsWindow(Some(self.hwnd())) }.as_bool()
    }
}

/// The program's main window and the part of it showing the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) main: Handle,
    pub(crate) render: Handle,
}

/// A rectangle in the captured picture's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The window of process `pid` showing a game, if one is on screen yet.
pub(crate) fn find(pid: u32) -> Option<Target> {
    let mut search = Search { pid, found: None };
    // SAFETY: the callback only runs during the call, with `search` alive.
    unsafe {
        let _ = EnumWindows(Some(each_window), LPARAM(&raw mut search as isize));
    }
    search.found
}

/// Asks the windows of process `pid` to close, as its user would. False
/// while it has none on screen.
pub(crate) fn close(pid: u32) -> bool {
    let mut ask = Ask { pid, heard: false };
    // SAFETY: the callback only runs during the call, with `ask` alive.
    unsafe {
        let _ = EnumWindows(Some(ask_window), LPARAM(&raw mut ask as isize));
    }
    ask.heard
}

struct Ask {
    pid: u32,
    heard: bool,
}

unsafe extern "system" fn ask_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Ask` given to `EnumWindows`.
    let ask = unsafe { &mut *(data.0 as *mut Ask) };
    let mut pid = 0;
    let mut class = [0u16; 64];
    // SAFETY: plain queries of a window that exists during enumeration.
    let (visible, len) = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        (IsWindowVisible(hwnd).as_bool(), GetClassNameW(hwnd, &mut class))
    };
    let class = String::from_utf16_lossy(&class[..usize::try_from(len).unwrap_or(0)]);
    // Not the program's console: Windows ends a program whose console closes.
    if pid == ask.pid && visible && !class.contains("ConsoleWindow") {
        // SAFETY: a message without parameters; the window may be gone by now.
        ask.heard |= unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok();
    }
    true.into()
}

struct Search {
    pid: u32,
    found: Option<Target>,
}

unsafe extern "system" fn each_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Search` given to `EnumWindows`.
    let search = unsafe { &mut *(data.0 as *mut Search) };
    let mut pid = 0;
    // SAFETY: plain queries of a window that exists during enumeration.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        if pid != search.pid || !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
    }
    let mut render = None;
    // SAFETY: as above, `render` outlives the call.
    unsafe {
        let _ = EnumChildWindows(Some(hwnd), Some(each_child), LPARAM(&raw mut render as isize));
    }
    match render {
        Some(render) => {
            search.found = Some(Target {
                main: Handle::of(hwnd),
                render,
            });
            false.into()
        }
        None => true.into(),
    }
}

unsafe extern "system" fn each_child(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Option<Handle>` given to `EnumChildWindows`.
    let found = unsafe { &mut *(data.0 as *mut Option<Handle>) };
    let mut title = [0u16; 32];
    // SAFETY: the buffer is ours.
    let len = unsafe { GetWindowTextW(hwnd, &mut title) };
    let title = String::from_utf16_lossy(&title[..usize::try_from(len).unwrap_or(0)]);
    // SAFETY: plain query.
    if title == RENDER_TITLE && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        *found = Some(Handle::of(hwnd));
        return false.into();
    }
    true.into()
}

impl Target {
    /// Whether the main window is minimized (nothing to capture then).
    pub(crate) fn minimized(self) -> bool {
        // SAFETY: plain query.
        unsafe { IsIconic(self.main.hwnd()) }.as_bool()
    }

    /// Where the game is in a capture of the main window `size` pixels
    /// big. A window capture starts at the window's visible frame (without
    /// the invisible resize borders).
    pub(crate) fn area(self, size: (u32, u32)) -> Option<Area> {
        let mut frame = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: plain queries into our own structures.
        unsafe {
            DwmGetWindowAttribute(
                self.main.hwnd(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut frame).cast(),
                u32::try_from(size_of::<RECT>()).ok()?,
            )
            .ok()?;
            GetClientRect(self.render.hwnd(), &raw mut client).ok()?;
            if !ClientToScreen(self.render.hwnd(), &raw mut origin).as_bool() {
                return None;
            }
        }
        clip(
            origin.x - frame.left,
            origin.y - frame.top,
            client.right - client.left,
            client.bottom - client.top,
            size,
        )
    }
}

/// The part of `x, y, width, height` inside a picture of `size`.
fn clip(x: i32, y: i32, width: i32, height: i32, size: (u32, u32)) -> Option<Area> {
    let (max_x, max_y) = (i64::from(size.0), i64::from(size.1));
    let left = i64::from(x).clamp(0, max_x);
    let top = i64::from(y).clamp(0, max_y);
    let right = (i64::from(x) + i64::from(width)).clamp(0, max_x);
    let bottom = (i64::from(y) + i64::from(height)).clamp(0, max_y);
    let area = Area {
        x: u32::try_from(left).ok()?,
        y: u32::try_from(top).ok()?,
        width: u32::try_from(right - left).ok()?,
        height: u32::try_from(bottom - top).ok()?,
    };
    (area.width >= 16 && area.height >= 16).then_some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_area_stays_inside_the_picture() {
        assert_eq!(
            clip(0, 30, 1280, 720, (1280, 800)),
            Some(Area {
                x: 0,
                y: 30,
                width: 1280,
                height: 720
            })
        );
        // Only a sliver left: nothing worth sending.
        assert_eq!(clip(-8, 790, 1280, 720, (1280, 800)), None);
        assert_eq!(
            clip(-8, 0, 1300, 720, (1280, 800)).map(|a| (a.x, a.width)),
            Some((0, 1280))
        );
        assert_eq!(clip(0, 0, 0, 0, (1280, 800)), None);
    }
}
