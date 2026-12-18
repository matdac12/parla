//! The tray's "Copy last draw again": puts the newest Draw session's text back
//! on the clipboard, while its Shots are still in the draw folder. The text
//! comes from the session's history row, which holds what finishing copied,
//! so it works after a restart too.

use crate::{log::log_error, timing::DictationRecord};
use std::path::Path;

/// Off the menu callback: the history read waits on its writer thread.
/// What it cannot copy, it says in a notification.
pub fn copy_again(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        use tauri::Manager;
        let rows = app
            .try_state::<crate::history::History>()
            .map(|history| history.load_recent_kinds(20, &[crate::timing::DRAW_KIND]))
            .unwrap_or_default();
        let result = to_copy(&rows).and_then(|text| {
            crate::inserter::copy_text(text).map_err(|e| format!("Copy failed: {e}"))
        });
        if let Err(reason) = result {
            log_error!("copy last draw: {reason}");
            crate::failure::show_toast(&app, "Parla", &reason);
        }
    });
}

/// The newest Draw session's copied text, from `rows` (newest first), if
/// every Shot it names is still on disk.
fn to_copy(rows: &[DictationRecord]) -> Result<&str, String> {
    let text = rows
        .iter()
        .map(|row| row.text.as_str())
        .find(|text| !text.trim().is_empty())
        .ok_or("No Draw session to copy")?;
    // Each Point's line starts `[Shot N: <path>]`; a Shot is always `N.png`.
    let mut shots = text.lines().filter_map(|line| {
        let path = line.strip_prefix("[Shot ")?.split_once(": ")?.1;
        let end = path.find(".png]")? + ".png".len();
        Some(Path::new(&path[..end]))
    });
    if shots.any(|shot| !shot.is_file()) {
        return Err("The last draw's Shots are gone: Parla keeps them 3 days".into());
    }
    Ok(text)
}
