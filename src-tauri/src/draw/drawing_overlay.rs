//! The drawing overlay: during a Draw session, Shift + left drag draws a
//! Mark and Shift + right click is Next, on any monitor.
//!
//! One see-through, click-through, topmost window per monitor, never focused
//! and excluded from capture, plus a low-level mouse hook, all on one thread
//! that lives only while the session records. Without Shift the hook passes
//! every mouse event on; the keyboard is never touched (Shift is read with
//! `GetAsyncKeyState`), so Esc and typing reach the app as usual.

use super::{Mark, MonitorId, Pixel};

/// A Shift+click that stays this close to where it started makes no Mark.
const MIN_MOVE: i32 = 10;

/// A monitor's rectangle on the virtual screen, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Screen {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Screen {
    fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    /// A virtual-screen point in this monitor's pixels: a Shot's pixels.
    fn pixel(&self, x: i32, y: i32) -> Pixel {
        Pixel {
            x: x - self.left,
            y: y - self.top,
        }
    }
}

/// A Mark in the making, from Shift + left press to release. It stays on the
/// monitor it started on.
struct MarkInProgress {
    screen: Screen,
    path: Vec<Pixel>,
    /// Moved at least `MIN_MOVE` from the start: it will be a Mark.
    long_enough: bool,
}

impl MarkInProgress {
    /// A Mark starting at a virtual-screen point on `screen`.
    fn begin(screen: Screen, x: i32, y: i32) -> Self {
        Self {
            screen,
            path: vec![screen.pixel(x, y)],
            long_enough: false,
        }
    }

    /// The pointer moved to a virtual-screen point; false when it is the
    /// same pixel as the last one.
    fn extend(&mut self, x: i32, y: i32) -> bool {
        let pixel = self.screen.pixel(x, y);
        if self.path.last() == Some(&pixel) {
            return false;
        }
        let (dx, dy) = (pixel.x - self.path[0].x, pixel.y - self.path[0].y);
        self.long_enough |= dx * dx + dy * dy >= MIN_MOVE * MIN_MOVE;
        self.path.push(pixel);
        true
    }

    /// The Mark, unless the pointer barely moved.
    fn finish(self) -> Option<Mark> {
        self.long_enough.then_some(Mark {
            monitor: MonitorId {
                x: self.screen.left,
                y: self.screen.top,
            },
            path: self.path,
        })
    }
}

#[cfg(windows)]
pub use native::{fade, show, DrawingOverlay};

/// No drawing overlay off Windows.
#[cfg(not(windows))]
pub struct DrawingOverlay;

#[cfg(not(windows))]
pub fn show() -> Option<DrawingOverlay> {
    None
}

#[cfg(not(windows))]
pub fn fade() {}

#[cfg(windows)]
mod native {
    use super::{MarkInProgress, Screen};
    use crate::{
        draw::{self, DrawEvent, Pixel},
        log::log_error,
    };
    use std::{
        cell::RefCell,
        ptr::null_mut,
        sync::{
            atomic::{AtomicU32, Ordering},
            mpsc,
        },
        thread::JoinHandle,
    };
    use windows_sys::Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, EnumDisplayMonitors,
            ExtCreatePen, FillRect, GetDC, LineTo, MoveToEx, ReleaseDC, SelectObject, UpdateWindow,
            BS_SOLID, HBRUSH, HDC, HMONITOR, HPEN, LOGBRUSH, PAINTSTRUCT, PS_ENDCAP_ROUND,
            PS_GEOMETRIC, PS_JOIN_ROUND, PS_SOLID,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT},
            WindowsAndMessaging::{
                CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GetMessageW, KillTimer, PostQuitMessage, PostThreadMessageW, RegisterClassW,
                SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowsHookExW,
                ShowWindow, UnhookWindowsHookEx, HC_ACTION, LLMHF_INJECTED,
                LLMHF_LOWER_IL_INJECTED, LWA_ALPHA, LWA_COLORKEY, MSG, MSLLHOOKSTRUCT, SW_HIDE,
                SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WH_MOUSE_LL, WM_APP, WM_ERASEBKGND,
                WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN,
                WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    };

    /// The see-through colour: never drawn, so only Marks show.
    const SEE_THROUGH: COLORREF = rgb(255, 0, 255);
    const INK: COLORREF = rgb(255, 40, 40);
    /// The Mark's width in physical pixels.
    const MARK_WIDTH: u32 = 4;
    const FADE_TIMER: usize = 1;
    /// After Next, 26 ticks of 40 ms take the Marks from opaque to gone: ~1 s.
    const FADE_TICK_MS: u32 = 40;
    const FADE_STEP: u8 = 10;
    /// Posted to the overlay thread by a Next that did not come from its hook.
    const FADE_MESSAGE: u32 = WM_APP;
    /// How long a session that ended mid-press waits for the release.
    const RELEASE_WAIT_MS: u32 = 5000;

    /// The overlay thread while one is shown, 0 otherwise.
    static SHOWN: AtomicU32 = AtomicU32::new(0);

    const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
        red as u32 | (green as u32) << 8 | (blue as u32) << 16
    }

    /// The overlay on screen; dropping it removes the windows and the mouse
    /// hook before it returns (after the release, up to `RELEASE_WAIT_MS`,
    /// when it ends while a button Draw took is held).
    pub struct DrawingOverlay {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
    }

    /// Covers every monitor and starts listening to the mouse. None (logged)
    /// when the overlay cannot be set up; the session runs on without it.
    pub fn show() -> Option<DrawingOverlay> {
        let (ready, started) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("parla-draw-overlay".into())
            .spawn(move || run(ready))
            .map_err(|error| log_error!("Cannot start the drawing overlay: {error}"))
            .ok()?;
        match started.recv() {
            Ok(Ok(thread_id)) => {
                SHOWN.store(thread_id, Ordering::SeqCst);
                Some(DrawingOverlay {
                    thread_id,
                    thread: Some(thread),
                })
            }
            result => {
                if let Ok(Err(error)) = result {
                    log_error!("Drawing overlay not shown: {error}");
                }
                let _ = thread.join();
                None
            }
        }
    }

    /// Fades the shown Marks, for a Next from the Pill's button.
    pub fn fade() {
        let thread_id = SHOWN.load(Ordering::SeqCst);
        if thread_id != 0 {
            // SAFETY: plain message post; a thread that has exited ignores it.
            unsafe { PostThreadMessageW(thread_id, FADE_MESSAGE, 0, 0) };
        }
    }

    impl Drop for DrawingOverlay {
        fn drop(&mut self) {
            SHOWN.store(0, Ordering::SeqCst);
            // SAFETY: plain message post; the thread's queue exists since it
            // created its windows before reporting ready.
            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// One monitor's window and the Marks it shows.
    struct Window {
        hwnd: HWND,
        screen: Screen,
        marks: Vec<Vec<Pixel>>,
        /// 255, or lower while the Marks fade after Next.
        alpha: u8,
    }

    /// Everything the overlay thread owns; dropping it frees the windows and
    /// the GDI objects.
    struct State {
        windows: Vec<Window>,
        pen: HPEN,
        key_brush: HBRUSH,
        /// The Mark being drawn and its window's index.
        pending: Option<(usize, MarkInProgress)>,
        /// A swallowed press swallows its release too, Shift or not.
        left_down: bool,
        right_down: bool,
        /// The session has ended: only the releases of held buttons are
        /// still taken.
        closing: bool,
    }

    impl Drop for State {
        fn drop(&mut self) {
            // SAFETY: this thread made these windows and objects.
            unsafe {
                for window in &self.windows {
                    DestroyWindow(window.hwnd);
                }
                DeleteObject(self.pen);
                DeleteObject(self.key_brush);
            }
        }
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    /// The overlay thread's state, unless it is not set up or already in use
    /// further up this thread's stack.
    fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
        STATE.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
    }

    fn run(ready: mpsc::Sender<Result<u32, String>>) {
        // SAFETY: plain Win32 calls on this thread; the hook is removed below,
        // on this thread, and the state frees the rest when dropped.
        unsafe {
            // Physical pixels everywhere, so window rectangles and hook points
            // match the Shot's pixels on mixed-DPI setups.
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let state = match setup() {
                Ok(state) => state,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            let hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(mouse_hook),
                GetModuleHandleW(null_mut()),
                0,
            );
            if hook.is_null() {
                let _ = ready.send(Err(std::io::Error::last_os_error().to_string()));
                return;
            }
            let windows: Vec<HWND> = state.windows.iter().map(|window| window.hwnd).collect();
            STATE.with(|cell| *cell.borrow_mut() = Some(state));
            // Shown invisible and painted see-through before it turns
            // opaque, so no unpainted frame flashes over the screen.
            for hwnd in windows {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                UpdateWindow(hwnd);
                SetLayeredWindowAttributes(hwnd, SEE_THROUGH, 255, LWA_COLORKEY);
            }
            let _ = ready.send(Ok(GetCurrentThreadId()));
            let mut message = std::mem::zeroed::<MSG>();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                if message.hwnd.is_null() && message.message == FADE_MESSAGE {
                    with_state(State::fade);
                } else {
                    DispatchMessageW(&message);
                }
            }
            // Ended with a button Draw took still held: keep the hook, windows
            // hidden, until its release, or an app would get a lone release
            // (a right one opens a context menu). The hook quits once both
            // are up.
            if with_state(State::close) == Some(true) {
                let timer = SetTimer(null_mut(), 0, RELEASE_WAIT_MS, None);
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    if message.hwnd.is_null() && message.message == WM_TIMER {
                        break;
                    }
                    DispatchMessageW(&message);
                }
                KillTimer(null_mut(), timer);
            }
            UnhookWindowsHookEx(hook);
            let state = STATE.with(|cell| cell.borrow_mut().take());
            drop(state);
        }
    }

    /// One hidden window per monitor, ready to show.
    unsafe fn setup() -> Result<State, String> {
        // SAFETY: called on the overlay thread; see `run`.
        unsafe {
            let class: Vec<u16> = "ParlaDrawingOverlay".encode_utf16().chain([0]).collect();
            let instance = GetModuleHandleW(null_mut());
            // Fails harmlessly when an earlier session registered it.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            });
            let brush = LOGBRUSH {
                lbStyle: BS_SOLID,
                lbColor: INK,
                lbHatch: 0,
            };
            let mut state = State {
                windows: Vec::new(),
                pen: ExtCreatePen(
                    (PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND) as u32,
                    MARK_WIDTH,
                    &brush,
                    0,
                    null_mut(),
                ),
                key_brush: CreateSolidBrush(SEE_THROUGH),
                pending: None,
                left_down: false,
                right_down: false,
                closing: false,
            };
            for screen in monitors() {
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST
                        | WS_EX_NOACTIVATE
                        | WS_EX_TOOLWINDOW,
                    class.as_ptr(),
                    class.as_ptr(),
                    WS_POPUP,
                    screen.left,
                    screen.top,
                    screen.right - screen.left,
                    screen.bottom - screen.top,
                    null_mut(),
                    null_mut(),
                    instance,
                    null_mut(),
                );
                if hwnd.is_null() {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                SetLayeredWindowAttributes(hwnd, SEE_THROUGH, 0, LWA_COLORKEY | LWA_ALPHA);
                // Marks reach a Shot only by compositing.
                if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                    log_error!(
                        "Drawing overlay not excluded from capture: {}",
                        std::io::Error::last_os_error()
                    );
                }
                state.windows.push(Window {
                    hwnd,
                    screen,
                    marks: Vec::new(),
                    alpha: 255,
                });
            }
            if state.windows.is_empty() {
                return Err("no monitor found".into());
            }
            Ok(state)
        }
    }

    /// Every monitor's rectangle, in physical pixels (the thread is
    /// per-monitor DPI aware).
    fn monitors() -> Vec<Screen> {
        unsafe extern "system" fn each(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> i32 {
            // SAFETY: EnumDisplayMonitors passes a valid rect, and `data` is the
            // Vec below, alive for the whole call.
            let (rect, screens) = unsafe { (&*rect, &mut *(data as *mut Vec<Screen>)) };
            screens.push(Screen {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            });
            1
        }
        let mut screens: Vec<Screen> = Vec::new();
        // SAFETY: the callback only touches `screens`, which outlives the call.
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                std::ptr::null(),
                Some(each),
                &mut screens as *mut Vec<Screen> as LPARAM,
            )
        };
        screens
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: HC_ACTION mouse notifications provide MSLLHOOKSTRUCT at
            // lparam, valid for the duration of this callback.
            let input = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            if input.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) == 0
                && on_mouse(wparam as u32, input.pt)
            {
                return 1;
            }
        }
        // SAFETY: every event not taken by Draw mode is forwarded.
        unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
    }

    /// One mouse event; true swallows it.
    fn on_mouse(message: u32, at: POINT) -> bool {
        let mut events = Vec::new();
        let swallow = with_state(|state| state.on_mouse(message, at, &mut events));
        // After the state is released: the session thread may be busy.
        for event in events {
            draw::send(event);
        }
        swallow == Some(true)
    }

    fn shift_held() -> bool {
        // SAFETY: plain key state query.
        unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) < 0 }
    }

    impl State {
        fn on_mouse(&mut self, message: u32, at: POINT, events: &mut Vec<DrawEvent>) -> bool {
            let swallow = self.on_button(message, at, events);
            if self.closing && !self.left_down && !self.right_down {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
            }
            swallow
        }

        fn on_button(&mut self, message: u32, at: POINT, events: &mut Vec<DrawEvent>) -> bool {
            match message {
                WM_LBUTTONDOWN if !self.closing && shift_held() => {
                    self.left_down = true;
                    self.clear_fading();
                    self.pending = self
                        .windows
                        .iter()
                        .position(|window| window.screen.contains(at.x, at.y))
                        .map(|index| {
                            let pending =
                                MarkInProgress::begin(self.windows[index].screen, at.x, at.y);
                            (index, pending)
                        });
                    true
                }
                WM_MOUSEMOVE => {
                    if let Some((index, pending)) = &mut self.pending {
                        let was_long_enough = pending.long_enough;
                        if pending.extend(at.x, at.y) && pending.long_enough {
                            // It shows once it is sure to be a Mark.
                            let tail = if was_long_enough {
                                &pending.path[pending.path.len() - 2..]
                            } else {
                                &pending.path[..]
                            };
                            self.windows[*index].draw(self.pen, tail);
                        }
                    }
                    false
                }
                WM_LBUTTONUP if self.left_down => {
                    self.left_down = false;
                    self.finish_mark(events);
                    true
                }
                WM_RBUTTONDOWN if !self.closing && shift_held() => {
                    self.right_down = true;
                    self.finish_mark(events);
                    events.push(DrawEvent::Next);
                    self.fade();
                    true
                }
                WM_RBUTTONUP if self.right_down => {
                    self.right_down = false;
                    true
                }
                _ => false,
            }
        }

        fn finish_mark(&mut self, events: &mut Vec<DrawEvent>) {
            let Some((index, pending)) = self.pending.take() else {
                return;
            };
            if let Some(mark) = pending.finish() {
                self.windows[index].marks.push(mark.path.clone());
                events.push(DrawEvent::MarkAdded(mark));
            }
        }

        /// The session ended: hides the windows and drops the Mark in
        /// progress. True while a button Draw took is still held.
        fn close(&mut self) -> bool {
            self.closing = true;
            self.pending = None;
            for window in &self.windows {
                // SAFETY: this thread's own window.
                unsafe { ShowWindow(window.hwnd, SW_HIDE) };
            }
            self.left_down || self.right_down
        }

        /// Next: the Marks on screen fade out.
        fn fade(&mut self) {
            for window in &mut self.windows {
                window.fade();
            }
        }

        /// A new Mark ends the last Point's fade at once.
        fn clear_fading(&mut self) {
            for window in &mut self.windows {
                if window.alpha < 255 {
                    window.clear(self.key_brush);
                }
            }
        }

        fn index(&self, hwnd: HWND) -> Option<usize> {
            self.windows.iter().position(|window| window.hwnd == hwnd)
        }

        /// One window's dirty part: the see-through background, its Marks,
        /// and the Mark in progress there.
        fn paint(&self, index: usize, dc: HDC, dirty: &RECT) {
            // SAFETY: a valid DC and brush.
            unsafe { FillRect(dc, dirty, self.key_brush) };
            let live = self
                .pending
                .as_ref()
                .filter(|(at, pending)| *at == index && pending.long_enough)
                .map(|(_, pending)| &pending.path);
            for path in self.windows[index].marks.iter().chain(live) {
                polyline(dc, self.pen, path);
            }
        }
    }

    impl Window {
        fn draw(&self, pen: HPEN, path: &[Pixel]) {
            // SAFETY: a DC for this thread's own window, released right away.
            unsafe {
                let dc = GetDC(self.hwnd);
                polyline(dc, pen, path);
                ReleaseDC(self.hwnd, dc);
            }
        }

        fn fade(&mut self) {
            if !self.marks.is_empty() && self.alpha == 255 {
                self.alpha = 254;
                // SAFETY: a timer on this thread's own window.
                unsafe { SetTimer(self.hwnd, FADE_TIMER, FADE_TICK_MS, None) };
            }
        }

        fn fade_tick(&mut self, key_brush: HBRUSH) {
            self.alpha = self.alpha.saturating_sub(FADE_STEP);
            if self.alpha == 0 {
                self.clear(key_brush);
            } else {
                // SAFETY: this thread's own window.
                unsafe {
                    SetLayeredWindowAttributes(
                        self.hwnd,
                        SEE_THROUGH,
                        self.alpha,
                        LWA_COLORKEY | LWA_ALPHA,
                    )
                };
            }
        }

        /// No Marks, fully opaque again for the next ones.
        fn clear(&mut self, key_brush: HBRUSH) {
            self.marks.clear();
            self.alpha = 255;
            let whole = RECT {
                left: 0,
                top: 0,
                right: self.screen.right - self.screen.left,
                bottom: self.screen.bottom - self.screen.top,
            };
            // SAFETY: this thread's own window and timer; the DC is released
            // right away. Wiped before it turns opaque, so nothing flashes.
            unsafe {
                KillTimer(self.hwnd, FADE_TIMER);
                let dc = GetDC(self.hwnd);
                FillRect(dc, &whole, key_brush);
                ReleaseDC(self.hwnd, dc);
                SetLayeredWindowAttributes(self.hwnd, SEE_THROUGH, 255, LWA_COLORKEY);
            }
        }
    }

    fn polyline(dc: HDC, pen: HPEN, path: &[Pixel]) {
        let Some(first) = path.first() else {
            return;
        };
        // SAFETY: a valid DC and pen.
        unsafe {
            let old = SelectObject(dc, pen);
            MoveToEx(dc, first.x, first.y, null_mut());
            for pixel in &path[1..] {
                LineTo(dc, pixel.x, pixel.y);
            }
            SelectObject(dc, old);
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            // WM_PAINT fills the background itself.
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                // SAFETY: the window's own paint cycle.
                unsafe {
                    let mut paint = std::mem::zeroed::<PAINTSTRUCT>();
                    let dc = BeginPaint(hwnd, &mut paint);
                    with_state(|state| {
                        if let Some(index) = state.index(hwnd) {
                            state.paint(index, dc, &paint.rcPaint);
                        }
                    });
                    EndPaint(hwnd, &paint);
                }
                return 0;
            }
            WM_TIMER if wparam == FADE_TIMER => {
                with_state(|state| {
                    if let Some(index) = state.index(hwnd) {
                        state.windows[index].fade_tick(state.key_brush);
                    }
                });
                return 0;
            }
            _ => {}
        }
        // SAFETY: default handling for everything else.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Screen = Screen {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };

    /// The contract with the Shot: a Mark's pixels are physical and relative
    /// to the top left of the monitor it started on.
    #[test]
    fn a_mark_is_in_its_monitors_pixels() {
        let mut pending = MarkInProgress::begin(LEFT, -1000, 500);
        pending.extend(-990, 505);
        pending.extend(-990, 505);
        pending.extend(-900, 600);
        assert_eq!(
            pending.finish(),
            Some(Mark {
                monitor: MonitorId { x: -1920, y: 0 },
                path: vec![
                    Pixel { x: 920, y: 500 },
                    Pixel { x: 930, y: 505 },
                    Pixel { x: 1020, y: 600 },
                ],
            })
        );
    }
}
