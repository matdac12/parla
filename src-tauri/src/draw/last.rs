//! The tray's "Copy last draw again": puts the newest Draw session's text back
//! on the clipboard, while its Shots are still in the draw folder. The text
//! comes from the session's history row, which holds what finishing copied,
//! so it works after a restart too.

use crate::{log::log_error, timing::DictationRecord};

/// Off the menu callback: the history read waits on its writer thread.
/// What it cannot copy, it says in a notification.
pub fn copy_again(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        use tauri::Manager;
        // A few rows: a session that failed to start left one with no text.
        let rows = app
            .try_state::<crate::history::History>()
            .map(|history| history.load_recent_kinds(5, &[crate::timing::DRAW_KIND]))
            .unwrap_or_default();
        let result = to_copy(&rows).and_then(|text| {
            crate::inserter::copy_text(text).map_err(|e| format!("Copy failed: {e}"))
        });
        if let Err(reason) = result {
            log_error!("copy last Draw session: {reason}");
            crate::failure::show_toast(&app, "Parla", &reason);
        }
    });
}

/// The text of the newest Draw session in `rows` (newest first) that copied
/// something, if every Shot it names is still on disk.
fn to_copy(rows: &[DictationRecord]) -> Result<&str, String> {
    let text = rows
        .iter()
        .map(|row| row.text.as_str())
        .find(|text| !text.trim().is_empty())
        .ok_or("No Draw session to copy")?;
    if super::shot_paths(text).any(|shot| !shot.is_file()) {
        return Err("The last Draw session's Shots are gone: Parla keeps them 3 days".into());
    }
    Ok(text)
}
