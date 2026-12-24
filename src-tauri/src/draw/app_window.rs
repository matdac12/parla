//! Which part of the screen a Shot shows: the app window under the Marks,
//! or with no Mark the one under the cursor.

use super::{Mark, Pixel};

/// A rectangle on the virtual screen, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    fn contains(&self, at: Pixel) -> bool {
        (self.left..self.right).contains(&at.x) && (self.top..self.bottom).contains(&at.y)
    }

    fn union(self, other: Rect) -> Rect {
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn centre(&self) -> Pixel {
        Pixel {
            x: self.left + (self.right - self.left) / 2,
            y: self.top + (self.bottom - self.top) / 2,
        }
    }
}

/// A top-level window the user can see.
#[derive(Clone, Copy, Debug)]
pub struct AppWindow {
    id: isize,
    /// The window it belongs to (a dialog's app), or itself.
    owner: isize,
    /// What shows of it, without the invisible resize borders.
    frame: Rect,
    /// Parla's own: never in a Shot.
    own: bool,
}

/// A window with less than 1 in this many of a Mark's pixels was only
/// brushed: a circle that spills over the edge does not bring in the
/// neighbour.
const BRUSHED: usize = 5;

/// The frame around every app `marks` are on, from `windows` topmost first.
/// None when a Mark is on no app: only the whole monitor shows it.
pub fn under_marks<'a>(
    windows: &[AppWindow],
    marks: impl Iterator<Item = &'a Mark>,
) -> Option<Rect> {
    let mut frame: Option<Rect> = None;
    for mark in marks {
        // The pixels on each window; None is the desktop or the taskbar.
        let mut hits: Vec<(Option<isize>, usize)> = Vec::new();
        for pixel in &mark.path {
            let at = Pixel {
                x: mark.monitor.x + pixel.x,
                y: mark.monitor.y + pixel.y,
            };
            let id = windows
                .iter()
                .find(|window| !window.own && window.frame.contains(at))
                .map(|window| window.id);
            match hits.iter_mut().find(|(hit, _)| *hit == id) {
                Some((_, count)) => *count += 1,
                None => hits.push((id, 1)),
            }
        }
        hits.retain(|(_, count)| count * BRUSHED >= mark.path.len());
        if hits.is_empty() {
            return None;
        }
        for (id, _) in hits {
            let app = app_frame(windows, id?)?;
            frame = Some(frame.map_or(app, |frame| frame.union(app)));
        }
    }
    frame
}

/// The frame of the app under `cursor`, or of the `active` window when the
/// cursor is on Parla itself (the Pill's Next).
pub fn under_cursor(windows: &[AppWindow], cursor: Pixel, active: isize) -> Option<Rect> {
    let window = windows
        .iter()
        .find(|window| window.frame.contains(cursor))?;
    app_frame(windows, if window.own { active } else { window.id })
}

/// The window's frame, with its owner's: a dialog shows with its app.
fn app_frame(windows: &[AppWindow], id: isize) -> Option<Rect> {
    let find = |id| windows.iter().find(|window| window.id == id && !window.own);
    let window = find(id)?;
    Some(match find(window.owner) {
        Some(owner) => window.frame.union(owner.frame),
        None => window.frame,
    })
}

#[cfg(windows)]
pub use native::{active, visible};

/// No windows to find off Windows.
#[cfg(not(windows))]
pub fn visible() -> Vec<AppWindow> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn active() -> isize {
    0
}

#[cfg(windows)]
mod native {
    use super::{AppWindow, Rect};
    use std::{ffi::c_void, mem::size_of};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
        UI::WindowsAndMessaging::{
            EnumWindows, GetAncestor, GetForegroundWindow, GetWindowLongW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, GA_ROOTOWNER, GWL_EXSTYLE,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        },
    };

    /// The active window's id.
    pub fn active() -> isize {
        // SAFETY: plain query.
        unsafe { GetForegroundWindow() as isize }
    }

    /// The windows on screen now, topmost first.
    pub fn visible() -> Vec<AppWindow> {
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
            // SAFETY: `data` is the Vec below, alive for the whole call.
            let windows = unsafe { &mut *(data as *mut Vec<AppWindow>) };
            windows.extend(read(hwnd));
            1
        }
        let mut windows: Vec<AppWindow> = Vec::new();
        // SAFETY: the callback only touches `windows`, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut windows as *mut Vec<AppWindow> as LPARAM) };
        windows
    }

    /// None for a window that is hidden, or no app: menus, tooltips, the
    /// taskbar, the desktop, and overlays that let clicks through. The app
    /// under those counts instead.
    fn read(hwnd: HWND) -> Option<AppWindow> {
        // SAFETY: queries on a window handle, which fail harmlessly once it
        // is gone, into locals of the size given.
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
            let mut process = 0;
            GetWindowThreadProcessId(hwnd, &mut process);
            let own = process == std::process::id();
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            // Parla's Pill and thumbnails are such windows, but the cursor
            // can be on them.
            let ignored = if own {
                WS_EX_TRANSPARENT
            } else {
                WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
            };
            if style & ignored != 0 {
                return None;
            }
            // Windows keeps closed Store apps and other virtual desktops'
            // windows "visible" but cloaked.
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return None;
            }
            let mut rect: RECT = std::mem::zeroed();
            let read = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                &mut rect as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            );
            if read < 0 || rect.right <= rect.left || rect.bottom <= rect.top {
                return None;
            }
            Some(AppWindow {
                id: hwnd as isize,
                owner: GetAncestor(hwnd, GA_ROOTOWNER) as isize,
                frame: Rect {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                own,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::MonitorId;

    const CHAT: Rect = rect(-1920, 0, -960, 1040);
    const PAGE: Rect = rect(-960, 0, 0, 1040);

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn window(id: isize, frame: Rect) -> AppWindow {
        AppWindow {
            id,
            owner: id,
            frame,
            own: false,
        }
    }

    /// The chat on the left half of a monitor left of the primary, the page
    /// on the right half.
    fn split() -> Vec<AppWindow> {
        vec![window(1, CHAT), window(2, PAGE)]
    }

    /// A straight Mark of 11 pixels, in that monitor's pixels.
    fn mark(from: (i32, i32), to: (i32, i32)) -> Mark {
        Mark {
            monitor: MonitorId { x: -1920, y: 0 },
            path: (0..=10)
                .map(|step| Pixel {
                    x: from.0 + (to.0 - from.0) * step / 10,
                    y: from.1 + (to.1 - from.1) * step / 10,
                })
                .collect(),
        }
    }

    fn shown(windows: &[AppWindow], marks: &[Mark]) -> Option<Rect> {
        under_marks(windows, marks.iter())
    }

    #[test]
    fn a_mark_shows_only_the_app_it_is_on() {
        let on_page = mark((1000, 100), (1500, 400));
        assert_eq!(shown(&split(), &[on_page]), Some(PAGE));
    }

    #[test]
    fn marks_on_two_apps_show_both() {
        let both = Some(rect(-1920, 0, 0, 1040));
        let across = mark((500, 100), (1500, 100));
        assert_eq!(shown(&split(), &[across]), both);
        let (chat, page) = (mark((10, 10), (90, 90)), mark((1000, 10), (1090, 90)));
        assert_eq!(shown(&split(), &[chat, page]), both);
    }

    #[test]
    fn a_mark_that_spills_over_the_edge_leaves_the_neighbour_out() {
        // 1 pixel of 11 on the chat.
        let spilled = mark((950, 100), (1450, 100));
        assert_eq!(shown(&split(), &[spilled]), Some(PAGE));
    }

    #[test]
    fn a_mark_on_no_app_shows_the_whole_monitor() {
        let on_taskbar = mark((1000, 1050), (1500, 1070));
        assert_eq!(shown(&split(), &[on_taskbar]), None);
    }

    #[test]
    fn the_topmost_window_counts_and_a_dialog_brings_its_app() {
        let mut windows = split();
        let dialog = AppWindow {
            owner: 2,
            ..window(3, rect(-1100, 300, -500, 600))
        };
        windows.insert(0, dialog);
        let on_dialog = mark((850, 400), (1300, 500));
        assert_eq!(shown(&windows, &[on_dialog]), Some(rect(-1100, 0, 0, 1040)));
    }

    #[test]
    fn with_no_mark_the_app_under_the_cursor_shows_or_the_active_one_from_the_pill() {
        let mut windows = split();
        windows.insert(
            0,
            AppWindow {
                own: true,
                ..window(9, rect(-1100, 900, -800, 1000))
            },
        );
        let at = |x, y| Pixel { x, y };
        assert_eq!(under_cursor(&windows, at(-1500, 500), 2), Some(CHAT));
        assert_eq!(under_cursor(&windows, at(-1000, 950), 2), Some(PAGE));
        // Parla itself is active, or the cursor is on the desktop.
        assert_eq!(under_cursor(&windows, at(-1000, 950), 9), None);
        assert_eq!(under_cursor(&windows, at(500, 500), 2), None);
        // A Mark under the Pill is on the app behind it.
        let behind = mark((970, 920), (1100, 980));
        assert_eq!(shown(&windows, &[behind]), Some(PAGE));
    }
}
