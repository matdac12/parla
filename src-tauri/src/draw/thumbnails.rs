//! The thumbnail stack: during a Draw session, each Shot's thumbnail in a
//! column at the bottom left of the primary monitor, about 160 px wide,
//! numbered by its Shot marker, newest on top. Past five, the oldest fold
//! into a "+N" badge at the bottom. A thumbnail's ✕ deletes its Point.
//!
//! One native window on its own thread, like the drawing overlay: topmost,
//! never focused and excluded from capture, so no Shot shows it. It lets
//! clicks through except over a ✕: a timer follows the cursor and takes
//! clicks only while it is over one.

#[cfg(windows)]
pub use native::ThumbnailStack;

/// No thumbnail stack off Windows.
#[cfg(not(windows))]
pub struct ThumbnailStack;

#[cfg(not(windows))]
impl ThumbnailStack {
    pub fn show() -> Option<Self> {
        None
    }

    pub fn update(&self, _thumbnails: Vec<super::Thumbnail>) {}
}

#[cfg(windows)]
mod native {
    use crate::{
        draw::{self, DrawEvent, PointId, Thumbnail},
        log::log_error,
    };
    use std::{
        cell::RefCell,
        collections::{hash_map::Entry, HashMap},
        mem::size_of,
        path::Path,
        ptr::{null, null_mut},
        sync::mpsc,
        thread::JoinHandle,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
            CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
            FillRect, InvalidateRect, LineTo, MoveToEx, SelectObject, SetBkMode, SetTextColor,
            BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
            DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
            FF_DONTCARE, FW_SEMIBOLD, HBITMAP, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
            PS_SOLID, SRCCOPY, TRANSPARENT,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::{
                GetDpiForWindow, SetThreadDpiAwarenessContext,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
                GetMessageW, GetWindowLongPtrW, KillTimer, LoadCursorW, PostThreadMessageW,
                RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
                SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW, GWL_EXSTYLE,
                HWND_TOPMOST, IDC_ARROW, LWA_COLORKEY, MA_NOACTIVATE, MSG, SPI_GETWORKAREA,
                SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WDA_EXCLUDEFROMCAPTURE, WM_APP,
                WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_PAINT, WM_QUIT, WM_TIMER,
                WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    };

    /// Thumbnails shown; older ones fold into "+N".
    const SHOWN: usize = 5;
    /// Sizes in 96-dpi pixels, scaled to the window's DPI.
    const WIDTH: i32 = 160;
    const BORDER: i32 = 2;
    const GAP: i32 = 8;
    /// From the work area's bottom left corner.
    const MARGIN: i32 = 16;
    /// The number badge and the ✕ button.
    const BADGE: i32 = 22;
    const FOLD_HEIGHT: i32 = 24;
    const FONT_HEIGHT: i32 = 13;
    /// The ✕'s strokes: their width, and their gap to the button's edge.
    const CROSS_WIDTH: i32 = 2;
    const CROSS_INSET: i32 = 7;
    /// After a ✕, the next thumbnail's ✕ can slide under the cursor: clicks
    /// this soon after are ignored, so a double click deletes one Point.
    const CLICK_PAUSE: Duration = Duration::from_millis(500);
    /// The see-through colour: never drawn, so the gaps show what is below.
    const SEE_THROUGH: COLORREF = rgb(255, 0, 255);
    /// The Marks' red, also the Draw Pill's.
    const RED: COLORREF = rgb(255, 40, 40);
    const DARK: COLORREF = rgb(24, 24, 27);
    const WHITE: COLORREF = rgb(255, 255, 255);
    /// Posted to the stack's thread when new thumbnails wait in the channel.
    const UPDATE: u32 = WM_APP;
    const CURSOR_TIMER: usize = 1;
    const CURSOR_TICK_MS: u32 = 30;

    const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
        red as u32 | (green as u32) << 8 | (blue as u32) << 16
    }

    /// The stack on screen; dropping it removes the window before it returns.
    pub struct ThumbnailStack {
        thread_id: u32,
        updates: mpsc::Sender<Vec<Thumbnail>>,
        thread: Option<JoinHandle<()>>,
    }

    impl ThumbnailStack {
        /// The window, hidden until the first `update`. None (logged) when it
        /// cannot be set up; the session runs on without thumbnails.
        pub fn show() -> Option<Self> {
            let (updates, receiver) = mpsc::channel();
            let (ready, started) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("parla-draw-thumbnails".into())
                .spawn(move || run(ready, receiver))
                .map_err(|error| log_error!("Cannot start the thumbnail stack: {error}"))
                .ok()?;
            match started.recv() {
                Ok(Ok(thread_id)) => Some(Self {
                    thread_id,
                    updates,
                    thread: Some(thread),
                }),
                result => {
                    if let Ok(Err(error)) = result {
                        log_error!("Thumbnail stack not shown: {error}");
                    }
                    let _ = thread.join();
                    None
                }
            }
        }

        /// Shows these Shots, oldest first.
        pub fn update(&self, thumbnails: Vec<Thumbnail>) {
            if self.updates.send(thumbnails).is_ok() {
                // SAFETY: plain message post; the thread's queue exists since
                // it made its window before reporting ready.
                unsafe { PostThreadMessageW(self.thread_id, UPDATE, 0, 0) };
            }
        }
    }

    impl Drop for ThumbnailStack {
        fn drop(&mut self) {
            // SAFETY: as in `update`.
            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    thread_local! {
        /// The stack thread's window and what it shows.
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    fn run(ready: mpsc::Sender<Result<u32, String>>, updates: mpsc::Receiver<Vec<Thumbnail>>) {
        // SAFETY: plain Win32 calls on this thread's own window and queue.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let state = match State::new() {
                Ok(state) => state,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            STATE.with(|cell| *cell.borrow_mut() = Some(state));
            let _ = ready.send(Ok(GetCurrentThreadId()));
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                if message.hwnd.is_null() && message.message == UPDATE {
                    if let Some(latest) = updates.try_iter().last() {
                        with_state(|state| state.show(latest));
                    }
                    continue;
                }
                DispatchMessageW(&message);
            }
            // Out of the cell first: destroying the window sends it messages.
            let state = STATE.with(|cell| cell.borrow_mut().take());
            drop(state);
        }
    }

    /// The state, unless a message arrived while it is in use (from a call
    /// that sends one straight back); those skip it.
    fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
        STATE.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            // A click on a ✕ leaves the focus where it was.
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                // SAFETY: the window's own paint cycle, on its thread.
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut paint);
                with_state(|state| state.paint(hdc));
                EndPaint(hwnd, &paint);
                0
            }
            WM_TIMER => {
                with_state(|state| state.follow_cursor());
                0
            }
            WM_LBUTTONDOWN => {
                let x = (lparam & 0xffff) as i16 as i32;
                let y = ((lparam >> 16) & 0xffff) as i16 as i32;
                if let Some(point) = with_state(|state| state.click(x, y)).flatten() {
                    draw::send(DrawEvent::PointDeleted(point));
                }
                0
            }
            // SAFETY: the default handling, with Windows' own arguments.
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }

    /// A Shot shrunk to its thumbnail.
    struct Bitmap {
        handle: HBITMAP,
        width: i32,
        height: i32,
    }

    impl Drop for Bitmap {
        fn drop(&mut self) {
            // SAFETY: this thread made the bitmap; nothing has it selected.
            unsafe { DeleteObject(self.handle) };
        }
    }

    /// One thumbnail laid out, in the window's pixels.
    struct Item {
        point: PointId,
        number: usize,
        frame: RECT,
        number_box: RECT,
        close: RECT,
    }

    struct State {
        hwnd: HWND,
        font: HFONT,
        bitmaps: HashMap<PointId, Bitmap>,
        /// Top to bottom: newest first.
        items: Vec<Item>,
        /// The last ✕ taken, for `CLICK_PAUSE`.
        deleted_at: Option<Instant>,
        /// How many of the oldest Shots are not shown, and their badge.
        fold: Option<(usize, RECT)>,
        size: (i32, i32),
        /// The window's top left on the screen.
        origin: (i32, i32),
        /// The cursor is over a ✕: the window takes clicks.
        taking_clicks: bool,
    }

    impl Drop for State {
        fn drop(&mut self) {
            // SAFETY: this thread made the window and the font.
            unsafe {
                KillTimer(self.hwnd, CURSOR_TIMER);
                DestroyWindow(self.hwnd);
                DeleteObject(self.font);
            }
        }
    }

    impl State {
        /// The hidden window, click-through and excluded from capture.
        unsafe fn new() -> Result<Self, String> {
            // SAFETY: the caller is the stack's thread, which owns the window
            // made here; the class name and font face outlive the calls.
            let class: Vec<u16> = "ParlaDrawThumbnails\0".encode_utf16().collect();
            let instance = GetModuleHandleW(null());
            // Fails harmlessly when an earlier session registered it.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err("Cannot create the window".into());
            }
            let font_face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
            let mut state = Self {
                hwnd,
                font: null_mut(),
                bitmaps: HashMap::new(),
                items: Vec::new(),
                deleted_at: None,
                fold: None,
                size: (0, 0),
                origin: (0, 0),
                taking_clicks: false,
            };
            if SetLayeredWindowAttributes(hwnd, SEE_THROUGH, 255, LWA_COLORKEY) == 0 {
                return Err("Cannot make the window see-through".into());
            }
            // Never in a Shot: without it, no stack.
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                return Err("Cannot exclude the window from capture".into());
            }
            SetTimer(hwnd, CURSOR_TIMER, CURSOR_TICK_MS, None);
            state.font = CreateFontW(
                -state.px(FONT_HEIGHT),
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                font_face.as_ptr(),
            );
            Ok(state)
        }

        /// 96-dpi pixels at the window's DPI.
        fn px(&self, value: i32) -> i32 {
            // SAFETY: a plain query on this thread's window.
            let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as i32;
            (value * dpi + 48) / 96
        }

        /// Lays out these Shots and shows them; none hides the window.
        fn show(&mut self, thumbnails: Vec<Thumbnail>) {
            let (border, gap, badge) = (self.px(BORDER), self.px(GAP), self.px(BADGE));
            let width = self.px(WIDTH);
            self.bitmaps
                .retain(|point, _| thumbnails.iter().any(|shown| shown.point == *point));
            self.items.clear();
            let mut top = 0;
            for thumbnail in thumbnails.iter().rev() {
                if self.items.len() == SHOWN {
                    break;
                }
                let bitmap = match self.bitmaps.entry(thumbnail.point) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => match load(&thumbnail.shot, width - 2 * border) {
                        Ok(bitmap) => slot.insert(bitmap),
                        Err(error) => {
                            log_error!(
                                "No thumbnail for the Shot {}: {error}",
                                thumbnail.shot.display()
                            );
                            continue;
                        }
                    },
                };
                let frame = RECT {
                    left: 0,
                    top,
                    right: bitmap.width + 2 * border,
                    bottom: top + bitmap.height + 2 * border,
                };
                let inner = (frame.left + border, frame.top + border);
                self.items.push(Item {
                    point: thumbnail.point,
                    number: thumbnail.number,
                    frame,
                    number_box: RECT {
                        left: inner.0,
                        top: inner.1,
                        right: inner.0 + badge,
                        bottom: inner.1 + badge,
                    },
                    close: RECT {
                        left: frame.right - border - badge,
                        top: inner.1,
                        right: frame.right - border,
                        bottom: inner.1 + badge,
                    },
                });
                top = frame.bottom + gap;
            }
            // The older Shots, and any whose thumbnail could not be made.
            let folded = thumbnails.len() - self.items.len();
            self.fold = (folded > 0).then(|| {
                let badge = RECT {
                    left: 0,
                    top,
                    right: width,
                    bottom: top + self.px(FOLD_HEIGHT),
                };
                top = badge.bottom + gap;
                (folded, badge)
            });
            let height = top - gap;
            // SAFETY: plain Win32 calls on this thread's window and a local.
            unsafe {
                if height <= 0 {
                    ShowWindow(self.hwnd, SW_HIDE);
                    return;
                }
                let mut work = RECT::default();
                SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut work).cast(), 0);
                let margin = self.px(MARGIN);
                self.size = (width, height);
                self.origin = (work.left + margin, work.bottom - margin - height);
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    self.origin.0,
                    self.origin.1,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                InvalidateRect(self.hwnd, null(), 0);
            }
        }

        /// The Point whose ✕ is at this window pixel.
        fn close_at(&self, x: i32, y: i32) -> Option<PointId> {
            let inside = |rect: &RECT| {
                (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
            };
            self.items
                .iter()
                .find(|item| inside(&item.close))
                .map(|item| item.point)
        }

        /// A click at this window pixel: the Point to delete, if it hit a ✕
        /// outside `CLICK_PAUSE`.
        fn click(&mut self, x: i32, y: i32) -> Option<PointId> {
            let point = self.close_at(x, y)?;
            if self.deleted_at.is_some_and(|at| at.elapsed() < CLICK_PAUSE) {
                return None;
            }
            self.deleted_at = Some(Instant::now());
            Some(point)
        }

        /// Takes clicks only while the cursor is over a ✕.
        fn follow_cursor(&mut self) {
            let mut cursor = POINT { x: 0, y: 0 };
            // SAFETY: a valid out pointer.
            let over = unsafe { GetCursorPos(&mut cursor) } != 0
                && self
                    .close_at(cursor.x - self.origin.0, cursor.y - self.origin.1)
                    .is_some();
            if over == self.taking_clicks {
                return;
            }
            self.taking_clicks = over;
            // SAFETY: style flags on this thread's window.
            unsafe {
                let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
                let through = WS_EX_TRANSPARENT as isize;
                let style = if over {
                    style & !through
                } else {
                    style | through
                };
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
            }
        }

        /// Draws everything into a buffer, then onto the window at once.
        unsafe fn paint(&self, hdc: HDC) {
            // SAFETY: `hdc` is the window's paint DC on its thread; every GDI
            // object made here is deselected and freed before returning.
            let (width, height) = self.size;
            let buffer_dc = CreateCompatibleDC(hdc);
            let buffer = CreateCompatibleBitmap(hdc, width, height);
            let bitmap_dc = CreateCompatibleDC(hdc);
            if buffer_dc.is_null() || buffer.is_null() || bitmap_dc.is_null() {
                DeleteDC(bitmap_dc);
                DeleteObject(buffer);
                DeleteDC(buffer_dc);
                return;
            }
            let old_buffer = SelectObject(buffer_dc, buffer);
            let old_font = SelectObject(buffer_dc, self.font);
            SetBkMode(buffer_dc, TRANSPARENT as i32);
            SetTextColor(buffer_dc, WHITE);
            fill(
                buffer_dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                SEE_THROUGH,
            );
            let border = self.px(BORDER);
            for item in &self.items {
                fill(buffer_dc, &item.frame, RED);
                if let Some(bitmap) = self.bitmaps.get(&item.point) {
                    let old_bitmap = SelectObject(bitmap_dc, bitmap.handle);
                    BitBlt(
                        buffer_dc,
                        item.frame.left + border,
                        item.frame.top + border,
                        bitmap.width,
                        bitmap.height,
                        bitmap_dc,
                        0,
                        0,
                        SRCCOPY,
                    );
                    SelectObject(bitmap_dc, old_bitmap);
                }
                fill(buffer_dc, &item.number_box, DARK);
                text(buffer_dc, &item.number.to_string(), item.number_box);
                fill(buffer_dc, &item.close, DARK);
                self.cross(buffer_dc, item.close);
            }
            if let Some((folded, badge)) = self.fold {
                fill(buffer_dc, &badge, DARK);
                text(buffer_dc, &format!("+{folded}"), badge);
            }
            BitBlt(hdc, 0, 0, width, height, buffer_dc, 0, 0, SRCCOPY);
            SelectObject(buffer_dc, old_font);
            SelectObject(buffer_dc, old_buffer);
            DeleteDC(bitmap_dc);
            DeleteObject(buffer);
            DeleteDC(buffer_dc);
        }

        /// The ✕ as two white strokes, so it needs no font.
        unsafe fn cross(&self, hdc: HDC, rect: RECT) {
            // SAFETY: `hdc` is a live DC on this thread; the pen is
            // deselected and freed before returning.
            let inset = self.px(CROSS_INSET);
            let pen = CreatePen(PS_SOLID, self.px(CROSS_WIDTH), WHITE);
            let old = SelectObject(hdc, pen);
            let (left, top) = (rect.left + inset, rect.top + inset);
            let (right, bottom) = (rect.right - inset, rect.bottom - inset);
            MoveToEx(hdc, left, top, null_mut());
            LineTo(hdc, right, bottom);
            MoveToEx(hdc, right - 1, top, null_mut());
            LineTo(hdc, left - 1, bottom);
            SelectObject(hdc, old);
            DeleteObject(pen);
        }
    }

    unsafe fn fill(hdc: HDC, rect: &RECT, colour: COLORREF) {
        // SAFETY: `hdc` is a live DC; the brush is freed before returning.
        let brush = CreateSolidBrush(colour);
        FillRect(hdc, rect, brush);
        DeleteObject(brush);
    }

    unsafe fn text(hdc: HDC, text: &str, mut rect: RECT) {
        // SAFETY: `hdc` is a live DC; `wide` outlives the call.
        let wide: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    /// Reads a Shot's PNG and shrinks it to fit a `size` square.
    fn load(path: &Path, size: i32) -> Result<Bitmap, String> {
        let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
        let mut pixels = vec![0; reader.output_buffer_size().ok_or("The Shot is too large")?];
        let info = reader
            .next_frame(&mut pixels)
            .map_err(|error| error.to_string())?;
        let channels = info.color_type.samples();
        if channels < 3 {
            return Err(format!("Unexpected colours: {:?}", info.color_type));
        }
        let source = (info.width as usize, info.height as usize);
        let scale = (f64::from(size) / source.0 as f64)
            .min(f64::from(size) / source.1 as f64)
            .min(1.0);
        let target = (
            ((source.0 as f64 * scale).round() as usize).max(1),
            ((source.1 as f64 * scale).round() as usize).max(1),
        );
        let bgra = shrink(&pixels, info.line_size, channels, source, target);
        // SAFETY: a fresh DIB of exactly `bgra`'s size, filled once.
        unsafe {
            let mut header: BITMAPINFO = std::mem::zeroed();
            header.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: target.0 as i32,
                // Negative: rows top-down.
                biHeight: -(target.1 as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(
                null_mut(),
                &header,
                DIB_RGB_COLORS,
                &mut bits,
                null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                return Err("Cannot make the thumbnail's bitmap".into());
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
            Ok(Bitmap {
                handle: bitmap,
                width: target.0 as i32,
                height: target.1 as i32,
            })
        }
    }

    /// Averages each block of source pixels into one BGRA pixel.
    fn shrink(
        pixels: &[u8],
        line: usize,
        channels: usize,
        (source_width, source_height): (usize, usize),
        (width, height): (usize, usize),
    ) -> Vec<u8> {
        let mut bgra = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            let start = row * source_height / height;
            let rows = start..((row + 1) * source_height / height).max(start + 1);
            for column in 0..width {
                let start = column * source_width / width;
                let columns = start..((column + 1) * source_width / width).max(start + 1);
                let mut sum = [0u32; 3];
                for y in rows.clone() {
                    let source_row = &pixels[y * line..];
                    for x in columns.clone() {
                        let pixel = &source_row[x * channels..];
                        for (total, value) in sum.iter_mut().zip(pixel) {
                            *total += u32::from(*value);
                        }
                    }
                }
                let count = (rows.len() * columns.len()) as u32;
                let [red, green, blue] = sum.map(|total| (total / count) as u8);
                // The see-through colour itself would show what is below.
                let red = if rgb(red, green, blue) == SEE_THROUGH {
                    254
                } else {
                    red
                };
                bgra.extend_from_slice(&[blue, green, red, 0]);
            }
        }
        bgra
    }
}
