//! The red Draw Pill's buttons. A click with no session running does nothing.
use crate::draw::{self, DrawEvent};

/// Next: closes the current Point.
#[tauri::command]
pub fn draw_next() {
    draw::send(DrawEvent::Next);
    draw::drawing_overlay::fade();
}

/// ✕: cancels the session; nothing is copied.
#[tauri::command]
pub fn draw_cancel() {
    draw::send(DrawEvent::Cancel);
}
