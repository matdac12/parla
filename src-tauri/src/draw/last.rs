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
        let newest = app
            .try_state::<crate::history::History>()
            .and_then(|history| {
                history
                    .load_recent_kinds(1, &[crate::timing::DRAW_KIND])
                    .pop()
            });
        let result = to_copy(newest.as_ref()).and_then(|text| {
            crate::inserter::copy_text(text).map_err(|e| format!("Copy failed: {e}"))
        });
        if let Err(reason) = result {
            log_error!("copy last draw: {reason}");
            crate::failure::show_toast(&app, "Parla", &reason);
        }
    });
}

/// The newest Draw session's copied text, if it copied something and every
/// Shot it names is still on disk.
fn to_copy(newest: Option<&DictationRecord>) -> Result<&str, String> {
    let text = newest
        .map(|row| row.text.as_str())
        .filter(|text| !text.trim().is_empty())
        .ok_or("No Draw session to copy")?;
    if super::shot_paths(text).any(|shot| !shot.is_file()) {
        return Err("The last draw's Shots are gone: Parla keeps them 3 days".into());
    }
    Ok(text)
}
