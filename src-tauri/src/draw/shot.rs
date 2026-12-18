//! Shots: the monitor under the cursor at Next, at its native physical
//! pixels, with the Point's Marks on that monitor drawn in red, saved as a
//! PNG in the `draw` folder, one subfolder per Draw session. Session folders
//! older than `KEEP` are deleted at startup and after each session.
//!
//! The grab is Annota's: one `BitBlt` (`SRCCOPY`, so no cursor) of the
//! monitor's rect from the screen DC into a 32 bpp DIB. The process is
//! per-monitor-DPI aware (tao sets it), so every rect is physical. Parla's
//! own windows are excluded from capture (`overlay::exclude_from_capture`),
//! so the grab never sees them.
use super::{Mark, MonitorId, Pixel, PointId};
use crate::log::log_error;
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tauri::Manager;

/// How long Shots stay on disk, so a late paste still finds them.
const KEEP: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// A Mark's width at 100 % scaling, in pixels; scaled with the monitor.
const MARK_WIDTH: f64 = 4.0;
const MARK_RGB: [u8; 3] = [255, 32, 32];

/// The folder holding every session's Shots, in the app data dir.
pub fn folder(app: &tauri::AppHandle) -> Option<PathBuf> {
    Some(app.path().app_data_dir().ok()?.join("draw"))
}

/// Deletes the session folders older than three days, off the caller's
/// thread.
pub fn clean_old_sessions(app: &tauri::AppHandle) {
    let Some(folder) = folder(app) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("parla-draw-clean".into())
        .spawn(move || clean(&folder, SystemTime::now()));
}

fn clean(folder: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age > KEEP));
        if old && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if let Err(error) = std::fs::remove_dir_all(entry.path()) {
                log_error!(
                    "Cannot delete old Shots {}: {error}",
                    entry.path().display()
                );
            }
        }
    }
}

/// Takes `point`'s Shot into `dir` (created if needed): `dir\<point>.png`.
pub fn take(dir: &Path, point: PointId, marks: &[Mark]) -> Result<PathBuf, String> {
    let mut grab = grab()?;
    let width = (MARK_WIDTH * grab.scale).round().max(1.0) as i32;
    for mark in marks.iter().filter(|mark| mark.monitor == grab.monitor) {
        draw(&mut grab.image, &mark.path, width);
    }
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("Cannot create {}: {error}", dir.display()))?;
    let path = dir.join(format!("{point}.png"));
    save_png(&path, &grab.image)
        .map_err(|error| format!("Cannot save {}: {error}", path.display()))?;
    Ok(path)
}

/// Top-down RGB, 3 bytes a pixel.
struct Image {
    width: i32,
    height: i32,
    rgb: Vec<u8>,
}

struct Grab {
    monitor: MonitorId,
    /// The monitor's scaling: 1.0 at 96 DPI.
    scale: f64,
    image: Image,
}

/// One Mark's path as a red line `width` pixels wide; a single pixel is a dot.
fn draw(image: &mut Image, path: &[Pixel], width: i32) {
    let radius = width as f64 / 2.0;
    let Some(first) = path.first() else {
        return;
    };
    dot(image, first.x as f64, first.y as f64, radius);
    for pair in path.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let (dx, dy) = ((to.x - from.x) as f64, (to.y - from.y) as f64);
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
        for step in 1..=steps {
            let t = step as f64 / steps as f64;
            dot(
                image,
                from.x as f64 + dx * t,
                from.y as f64 + dy * t,
                radius,
            );
        }
    }
}

/// A filled disc of `radius` around (`x`, `y`), clipped to the image.
fn dot(image: &mut Image, x: f64, y: f64, radius: f64) {
    let reach = radius.ceil() as i32;
    let (cx, cy) = (x.round() as i32, y.round() as i32);
    for py in (cy - reach).max(0)..=(cy + reach).min(image.height - 1) {
        for px in (cx - reach).max(0)..=(cx + reach).min(image.width - 1) {
            let (ox, oy) = (px as f64 - x, py as f64 - y);
            if ox * ox + oy * oy <= radius * radius {
                let at = (py as usize * image.width as usize + px as usize) * 3;
                image.rgb[at..at + 3].copy_from_slice(&MARK_RGB);
            }
        }
    }
}

fn save_png(path: &Path, image: &Image) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        image.width as u32,
        image.height as u32,
    );
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    // fdeflate: a 4K Shot in tens of milliseconds, not hundreds.
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(&image.rgb)
        .map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())
}

/// The monitor under the cursor, as it shows now.
#[cfg(windows)]
fn grab() -> Result<Grab, String> {
    use std::{mem::size_of, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
            GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            SRCCOPY,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::GetCursorPos,
        },
    };

    // SAFETY: plain Win32 calls on locals; every GDI object made here is
    // released before returning, and the DIB's bits are read only while
    // its bitmap lives.
    unsafe {
        let mut cursor = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut cursor) == 0 {
            return Err("Cannot find the cursor".into());
        }
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err("Cannot read the monitor under the cursor".into());
        }
        let rect = info.rcMonitor;
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        let (mut dpi, mut _dpi_y) = (96u32, 96u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _dpi_y) < 0 {
            dpi = 96;
        }

        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err("Cannot open the screen".into());
        }
        let memory = CreateCompatibleDC(screen);
        let mut header: BITMAPINFO = std::mem::zeroed();
        header.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: rows top-down.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(memory, &header, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let result = if memory.is_null() || bitmap.is_null() || bits.is_null() {
            Err(format!("Cannot make a {width}x{height} bitmap"))
        } else {
            let previous = SelectObject(memory, bitmap);
            let copied = BitBlt(
                memory, 0, 0, width, height, screen, rect.left, rect.top, SRCCOPY,
            );
            GdiFlush();
            let result = if copied == 0 {
                Err("Cannot copy the screen".into())
            } else {
                let bgra = std::slice::from_raw_parts(
                    bits as *const u8,
                    width as usize * height as usize * 4,
                );
                let rgb = bgra
                    .chunks_exact(4)
                    .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
                    .collect();
                Ok(Grab {
                    monitor: MonitorId {
                        x: rect.left,
                        y: rect.top,
                    },
                    scale: dpi as f64 / 96.0,
                    image: Image { width, height, rgb },
                })
            };
            SelectObject(memory, previous);
            result
        };
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !memory.is_null() {
            DeleteDC(memory);
        }
        ReleaseDC(null_mut(), screen);
        result
    }
}

#[cfg(not(windows))]
fn grab() -> Result<Grab, String> {
    Err("Shots need Windows".into())
}
