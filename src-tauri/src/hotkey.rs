//! Global hold-to-talk shortcut emitting pressed and released events.
//!
//! Windows uses a keyboard-only low-level hook that ignores injected events,
//! except the dictation shortcut, tapped or held (a macro keypad, PARLA-130).
//! Tauri reserves the accelerator; its polled release events are ignored.
//! https://docs.rs/crate/global-hotkey/0.8.0/source/src/platform_impl/windows/mod.rs
//! https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc

use crate::log::log_error;
use std::sync::{
    mpsc::{self, Sender},
    Arc, Mutex,
};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

pub const DEFAULT_SHORTCUT: &str = "Ctrl+Alt+Space";
/// The Draw hotkey (`settings.draw_hotkey`): it starts and finishes a Draw session.
pub const DEFAULT_DRAW_SHORTCUT: &str = "Win+Shift+D";

/// True while the microphone is capturing a dictation. Escape cancels (and is
/// swallowed, so the focused app does not also see it) only during this window.
pub static RECORDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set by the hook as it swallows an Escape, before the flow hears of it: a
/// dictation that disarms Esc to paste reads it, so an Esc swallowed just
/// before still cancels (PARLA-15). Cleared when a dictation arms Esc.
pub static ESC_SWALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Process-lifetime registration, kept in Tauri managed state. The receiver is
/// the core flow's seam; callbacks only enqueue events and never do desktop IO.
pub struct Hotkey {
    app: AppHandle,
    state: Arc<Mutex<Registration>>,
}

// Snapshotting must never observe our temporary synthetic Ctrl-down. The hook
// uses try_lock (never waits behind SendInput, which can wait for the hook).
#[cfg(any(windows, test))]
static SYNTHETIC_INPUT: Mutex<()> = Mutex::new(());

#[cfg(any(windows, test))]
pub(crate) fn synthetic_input_guard() -> std::sync::MutexGuard<'static, ()> {
    SYNTHETIC_INPUT.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(any(windows, test))]
fn physical_snapshot<T>(sample: impl FnOnce() -> T) -> Option<T> {
    let _guard = match SYNTHETIC_INPUT.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return None,
        Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
    };
    Some(sample())
}

/// Watchdog cadence. The hook arms `WATCHDOG_FAST_MS` only while a hold, chord
/// or cached main-key press is pending; otherwise the timer runs at
/// `WATCHDOG_IDLE_MS`, which is the periodic modifier resync and hook refresh.
#[cfg(any(windows, test))]
const WATCHDOG_FAST_MS: u32 = 100;
#[cfg(any(windows, test))]
const WATCHDOG_IDLE_MS: u32 = 5000;

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum Tick {
    /// Something is pending: sample and reconcile at the fast cadence.
    Reconcile,
    /// Idle timer fired: full resync, and refresh the hook.
    Resync,
    /// Fast timer found the state quiet again: back to the idle cadence. The
    /// resync runs only if one is overdue (see `refresh_due`).
    Disarm,
}

/// Whether a tick does the full modifier resync and hook refresh. A typed
/// main key (Space) arms and disarms within ~100 ms, so a disarm must not
/// refresh unless the last one is 5 s old; the idle timer always does.
#[cfg(any(windows, test))]
fn refresh_due(plan: &Tick, since_last: std::time::Duration) -> bool {
    match plan {
        Tick::Reconcile => false,
        Tick::Resync => true,
        Tick::Disarm => since_last >= std::time::Duration::from_millis(WATCHDOG_IDLE_MS.into()),
    }
}

#[cfg(any(windows, test))]
const MODIFIER_KEYS: [Code; 8] = [
    Code::ControlLeft,
    Code::ControlRight,
    Code::ShiftLeft,
    Code::ShiftRight,
    Code::AltLeft,
    Code::AltRight,
    Code::MetaLeft,
    Code::MetaRight,
];

#[derive(Default)]
struct Registration {
    #[cfg(any(windows, test))]
    keys: std::collections::HashSet<Code>,
    #[cfg(any(windows, test))]
    chord_active: bool,
    /// Software (a macro keypad) holds the dictation chord.
    #[cfg(any(windows, test))]
    software_chord: bool,
    /// The command chord is recognised only while command mode is enabled.
    #[cfg(any(windows, test))]
    command_armed: bool,
    #[cfg(any(windows, test))]
    command_active: bool,
    #[cfg(any(windows, test))]
    command_chord: CommandChord,
    /// The Draw hotkey, a full accelerator like the dictation shortcut.
    draw_shortcut: Option<Shortcut>,
    /// A Draw session runs: only the Draw hotkey counts (PARLA-115).
    #[cfg(any(windows, test))]
    draw_active: bool,
    shortcut: Option<Shortcut>,
    hold: HoldState,
}

#[cfg(any(windows, test))]
impl Registration {
    fn raw_event(&mut self, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        let first_press = if pressed {
            self.keys.insert(key)
        } else {
            self.keys.remove(&key);
            false
        };
        let shortcut = self.shortcut?;
        if key != shortcut.key {
            return None;
        }
        // Release depends only on the main key, in either Ctrl/Space release
        // order. Synthetic modifier cleanup cannot end or start a hold.
        if !pressed {
            return self.hold.update(false);
        }
        if !first_press {
            return None;
        }
        let mut modifiers = Modifiers::empty();
        for (left, right, modifier) in MODIFIER_PAIRS {
            if self.keys.contains(&left) || self.keys.contains(&right) {
                modifiers |= modifier;
            }
        }
        if modifiers == shortcut.mods {
            self.hold.update(true)
        } else {
            None
        }
    }
}

#[cfg(any(windows, test))]
impl Registration {
    /// The shortcut's modifiers, all down and nothing else modified. Left Alt
    /// only, so Italian-layout AltGr (Right Alt + synthetic Ctrl) never counts.
    fn chord_satisfied(&self, shortcut: Shortcut, down: impl Fn(Code) -> bool) -> bool {
        shortcut.mods.bits().count_ones() >= 2 && exactly_held(shortcut.mods, down)
    }

    /// The Draw hotkey's press: its key going down (not a key repeat) with
    /// exactly its modifiers held, left Alt only as for the chord. Runs before
    /// the key set records this press. Off the Draw key, one compare.
    fn draw_event(&self, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        let draw = self.draw_shortcut?;
        (pressed
            && key == draw.key
            && !self.keys.contains(&key)
            && exactly_held(draw.mods, |code| self.keys.contains(&code)))
        .then_some(HotkeyEvent::DrawHotkey)
    }

    /// A software-sent (injected) key, such as a macro keypad's (PARLA-130).
    /// Software can tap the full dictation shortcut or hold its modifiers,
    /// with the same events as the keyboard; everything else is ignored. Only
    /// a shortcut with two or more modifiers counts, so no paste, copy or
    /// Enter sent by Parla or another tool can match. The physical key state
    /// and hold stay untouched. `modifiers` is the OS state before this event.
    fn injected_event<M: AsRef<[Code]>>(
        &mut self,
        key: Code,
        pressed: bool,
        was_down: impl FnOnce() -> bool,
        modifiers: impl FnOnce() -> Option<M>,
    ) -> Option<HotkeyEvent> {
        const CHORD: Chord = Chord::Dictation;
        let shortcut = self.shortcut?;
        let modifier = MODIFIER_KEYS.contains(&key);
        if !pressed {
            // The chord allows no extra modifier, so any one going up ends it.
            let ended = modifier && std::mem::take(&mut self.software_chord);
            return ended.then_some(HotkeyEvent::ChordReleased(CHORD));
        }
        if self.software_chord && key != shortcut.key {
            if was_down() {
                return None;
            }
            self.software_chord = false;
            return Some(HotkeyEvent::ChordCancelled(CHORD));
        }
        let ours = modifier || key == shortcut.key;
        if !ours || self.draw_active || (modifier && self.chord_active) || was_down() {
            return None;
        }
        let down = modifiers()?;
        let satisfied = self.chord_satisfied(shortcut, |code| {
            (modifier && code == key) || down.as_ref().contains(&code)
        });
        if !satisfied {
            return None;
        }
        if modifier {
            self.software_chord = true;
            return Some(HotkeyEvent::ChordPressed(CHORD));
        }
        Some(HotkeyEvent::Pressed)
    }

    /// A physical key pressed while software holds the chord cancels it, as it
    /// does for a physical hold.
    fn cancel_software_chord(&mut self, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        let other = self.software_chord
            && pressed
            && !MODIFIER_KEYS.contains(&key)
            && self.shortcut.is_some_and(|shortcut| shortcut.key != key);
        if other {
            self.software_chord = false;
        }
        other.then_some(HotkeyEvent::ChordCancelled(Chord::Dictation))
    }

    /// Everything one physical key event emits, in order: the dictation
    /// hotkey's, the command chord's, then the Draw hotkey's. During a Draw
    /// session only the Draw hotkey counts; the others are silent.
    fn hook_events<M: AsRef<[Code]>>(
        &mut self,
        key: Code,
        pressed: bool,
        was_down: impl FnOnce() -> bool,
        modifiers: impl FnOnce() -> Option<M>,
    ) -> [Option<HotkeyEvent>; 5] {
        let draw = self.draw_event(key, pressed);
        if self.draw_active {
            if pressed {
                self.keys.insert(key);
            } else {
                self.keys.remove(&key);
            }
            return [draw, None, None, None, None];
        }
        let [recovered, raw] = self.sampled_key_event(key, pressed, false, was_down, modifiers);
        let [dictation, command] = self.chord_event(key, pressed);
        let dictation = dictation.or(self.cancel_software_chord(key, pressed));
        [recovered, raw, dictation, command, draw]
    }

    /// Chord transitions for a physical key event, after `key_event` updated
    /// the key set: the dictation chord's, then the command chord's.
    fn chord_event(&mut self, key: Code, pressed: bool) -> [Option<HotkeyEvent>; 2] {
        let dictation = self.dictation_chord_event(key, pressed);
        // Off, the command chord costs one branch per keystroke. A hold that
        // already started still pairs its release if command mode goes off.
        let command = if self.command_armed || self.command_active {
            self.command_chord_event(key, pressed)
        } else {
            None
        };
        [dictation, command]
    }

    fn dictation_chord_event(&mut self, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        const CHORD: Chord = Chord::Dictation;
        let shortcut = self.shortcut?;
        let satisfied = self.chord_satisfied(shortcut, |code| self.keys.contains(&code));
        if satisfied && !self.chord_active && pressed && MODIFIER_KEYS.contains(&key) {
            self.chord_active = true;
            return Some(HotkeyEvent::ChordPressed(CHORD));
        }
        if self.chord_active && !satisfied {
            self.chord_active = false;
            return Some(HotkeyEvent::ChordReleased(CHORD));
        }
        if self.chord_active && pressed && !MODIFIER_KEYS.contains(&key) && key != shortcut.key {
            return Some(HotkeyEvent::ChordCancelled(CHORD));
        }
        None
    }

    /// Hold only: any other key pressed during the hold, a modifier included,
    /// makes it some other shortcut on the command hotkey's modifiers, so the
    /// hold is cancelled.
    fn command_chord_event(&mut self, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        const CHORD: Chord = Chord::Command;
        if !self.command_active {
            // `chord_event` only gets here while armed. A dictation chord on
            // the same keys wins (save rejects that pairing while command
            // mode is on). Cheap checks first.
            let start = pressed
                && MODIFIER_KEYS.contains(&key)
                && !self.chord_active
                && self
                    .command_chord
                    .satisfied(|code| self.keys.contains(&code));
            self.command_active = start;
            return start.then_some(HotkeyEvent::ChordPressed(CHORD));
        }
        let satisfied = self
            .command_chord
            .satisfied(|code| self.keys.contains(&code));
        if pressed && (!satisfied || !MODIFIER_KEYS.contains(&key)) {
            self.command_active = false;
            return Some(HotkeyEvent::ChordCancelled(CHORD));
        }
        if !satisfied {
            self.command_active = false;
            return Some(HotkeyEvent::ChordReleased(CHORD));
        }
        None
    }

    /// Watchdog: ends a chord whose modifier release was missed.
    fn chord_reconcile(&mut self, down: &[Code]) -> [Option<HotkeyEvent>; 2] {
        let is_down = |code: Code| down.contains(&code);
        let dictation = match self.shortcut {
            Some(shortcut)
                if (self.chord_active || self.software_chord)
                    && !self.chord_satisfied(shortcut, is_down) =>
            {
                self.chord_active = false;
                self.software_chord = false;
                Some(HotkeyEvent::ChordReleased(Chord::Dictation))
            }
            _ => None,
        };
        let command = (self.command_active && !self.command_chord.satisfied(is_down)).then(|| {
            self.command_active = false;
            HotkeyEvent::ChordReleased(Chord::Command)
        });
        [dictation, command]
    }

    fn sync_modifiers(&mut self, down: &[Code]) {
        self.keys.retain(|key| !MODIFIER_KEYS.contains(key));
        self.keys.extend(
            down.iter()
                .copied()
                .filter(|key| MODIFIER_KEYS.contains(key)),
        );
    }

    #[cfg(test)]
    fn key_event(
        &mut self,
        key: Code,
        pressed: bool,
        injected: bool,
        was_down: bool,
        modifiers: Option<&[Code]>,
    ) -> [Option<HotkeyEvent>; 2] {
        self.sampled_key_event(key, pressed, injected, || was_down, || modifiers)
    }

    /// `key_event` taking the OS samples only when this event needs them: the
    /// hook sees every keystroke on the machine, and each sample is a win32k
    /// call that can yield the thread.
    fn sampled_key_event<M: AsRef<[Code]>>(
        &mut self,
        key: Code,
        pressed: bool,
        injected: bool,
        was_down: impl FnOnce() -> bool,
        modifiers: impl FnOnce() -> Option<M>,
    ) -> [Option<HotkeyEvent>; 2] {
        // SendInput changes logical OS state, not the physically held keys.
        if injected {
            return [None, None];
        }
        let mut recovered = None;
        if pressed && self.shortcut.is_some_and(|shortcut| shortcut.key == key) {
            if was_down() {
                self.keys.insert(key);
                return [None, None];
            }
            // The hook runs BEFORE the async state changes for this press.
            // A previous 'up' sample proves this is fresh, even if we missed
            // the prior key-up and still have a cached Pressed.
            self.keys.remove(&key);
            if self.hold.pressed {
                let Some(modifiers) = modifiers() else {
                    // Pair the stale hold, but do not guess a new chord while
                    // synthetic input prevents a reliable recovery snapshot.
                    return [self.hold.update(false), None];
                };
                self.sync_modifiers(modifiers.as_ref());
            }
            recovered = self.hold.update(false);
        }
        [recovered, self.raw_event(key, pressed)]
    }

    /// Nothing for the watchdog to reconcile: no hold, no chord, and no cached
    /// main-key press (whose missed release a tick would clear).
    fn quiet(&self) -> bool {
        !self.hold.pressed
            && !self.chord_active
            && !self.software_chord
            && !self.command_active
            && !self
                .shortcut
                .is_some_and(|shortcut| self.keys.contains(&shortcut.key))
    }

    /// What a watchdog tick does, given the timer's cadence and the state.
    #[cfg(any(windows, test))]
    fn tick_plan(&self, fast: bool) -> Tick {
        match (fast, self.quiet()) {
            (_, false) => Tick::Reconcile,
            (false, true) => Tick::Resync,
            (true, true) => Tick::Disarm,
        }
    }

    fn reconcile_main_key(
        &mut self,
        down: bool,
        modifiers: Option<&[Code]>,
    ) -> Option<HotkeyEvent> {
        if down {
            return None;
        }
        if let Some(shortcut) = self.shortcut {
            self.keys.remove(&shortcut.key);
        }
        if self.hold.pressed {
            if let Some(modifiers) = modifiers {
                self.sync_modifiers(modifiers);
            }
        }
        self.hold.update(false)
    }
}

impl Hotkey {
    pub fn new(app: &AppHandle, events: Sender<HotkeyEvent>) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(Registration::default()));
        let plugin = tauri_plugin_global_shortcut::Builder::new();
        #[cfg(not(windows))]
        let plugin = {
            let handler_state = state.clone();
            plugin.with_handler(move |_, shortcut, event| {
                let mut state = handler_state.lock().unwrap_or_else(|e| e.into_inner());
                if state.shortcut.as_ref() == Some(shortcut) {
                    if let Some(event) = state.hold.update(
                        event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed,
                    ) {
                        let _ = events.send(event);
                    }
                }
            })
        };
        app.plugin(plugin.build()).map_err(|e| e.to_string())?;
        let hotkey = Self {
            app: app.clone(),
            state,
        };
        #[cfg(windows)]
        hotkey.start_listener(events)?;
        if let Err(error) = hotkey.set_shortcut(DEFAULT_SHORTCUT) {
            log_error!("Parla default hotkey disabled: {error}");
        }
        Ok(hotkey)
    }

    /// Accepts supported Tauri accelerators (e.g. Ctrl+Space or Ctrl+Shift+F9).
    /// A failed registration preserves the current binding. Rebinding during a
    /// hold is rejected so it cannot manufacture a release (and a test paste).
    pub fn set_shortcut(&self, accelerator: &str) -> Result<(), String> {
        self.rebind(
            parse_shortcut(accelerator)?,
            |state| &mut state.shortcut,
            |app, state| update_tooltip(app, state.shortcut.is_some()),
        )
    }

    /// Binds `shortcut` into `slot` on the main thread, then runs `after`.
    fn rebind(
        &self,
        shortcut: Shortcut,
        slot: fn(&mut Registration) -> &mut Option<Shortcut>,
        after: fn(&AppHandle, &Registration),
    ) -> Result<(), String> {
        if *slot(&mut self.state.lock().unwrap_or_else(|e| e.into_inner())) == Some(shortcut) {
            return Ok(());
        }
        let app = self.app.clone();
        let state = self.state.clone();
        let (reply, response) = mpsc::channel();
        // Serialize whole transactions on the main thread. Never hold callback
        // state while waiting for main-thread dispatch: a queued hotkey press
        // could otherwise deadlock registration against its own callback.
        self.app
            .run_on_main_thread(move || {
                let result = replace_shortcut(&app, &state, shortcut, slot);
                after(&app, &state.lock().unwrap_or_else(|e| e.into_inner()));
                let _ = reply.send(result);
            })
            .map_err(|e| e.to_string())?;
        response.recv().map_err(|e| e.to_string())?
    }

    /// Arms the command chord with `chord`, or disarms it with `None`
    /// (`command.enabled` off). A hold already in progress still ends with
    /// its release.
    pub fn set_command_chord(&self, chord: Option<CommandChord>) {
        #[cfg(windows)]
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.command_armed = chord.is_some();
            if let Some(chord) = chord {
                state.command_chord = chord;
            }
        }
        #[cfg(not(windows))]
        let _ = chord;
    }

    /// Binds the Draw hotkey (`parse_draw_hotkey`). Registering it keeps its
    /// key from the focused app, as for the dictation shortcut; a failure
    /// keeps the current binding.
    pub fn set_draw_shortcut(
        &self,
        draw: &str,
        dictation: &str,
        command: Option<CommandChord>,
    ) -> Result<(), String> {
        self.rebind(
            parse_draw_hotkey(draw, dictation, command)?,
            |state| &mut state.draw_shortcut,
            |_, _| {},
        )
    }

    /// While a Draw session runs, only the Draw hotkey counts.
    pub fn set_draw_active(&self, active: bool) {
        #[cfg(windows)]
        {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .draw_active = active;
        }
        #[cfg(not(windows))]
        let _ = active;
    }

    #[cfg(windows)]
    fn start_listener(&self, events: Sender<HotkeyEvent>) -> Result<(), String> {
        let state = self.state.clone();
        let (ready, response) = mpsc::channel();
        std::thread::Builder::new()
            .name("parla-keys".into())
            .spawn(move || {
                if let Err(error) = windows_hook::run(state, events, ready) {
                    log_error!("Parla keyboard hook stopped: {error}");
                }
            })
            .map_err(|e| e.to_string())?;
        response.recv().map_err(|e| e.to_string())?
    }
}

pub(crate) fn update_tooltip(app: &AppHandle, enabled: bool) {
    if let Some(tray) = app.tray_by_id("parla") {
        let tooltip = if enabled {
            "Parla"
        } else {
            "Parla — hotkey disabled (rebind in Settings)"
        };
        if let Err(error) = tray.set_tooltip(Some(tooltip)) {
            eprintln!("Parla tray tooltip failed: {error}");
        }
    }
}

/// Rebinds the dictation shortcut or the Draw hotkey (`slot`).
fn replace_shortcut(
    app: &AppHandle,
    state: &Mutex<Registration>,
    shortcut: Shortcut,
    slot: fn(&mut Registration) -> &mut Option<Shortcut>,
) -> Result<(), String> {
    let previous = {
        let mut state = state.lock().map_err(|e| e.to_string())?;
        if *slot(&mut state) == Some(shortcut) {
            return Ok(());
        }
        if state.hold.pressed {
            return Err("Release the current shortcut before rebinding".into());
        }
        // Pause dispatch during registration; raw physical-key state keeps
        // updating so held keys cannot become repeat-generated new presses.
        slot(&mut state).take()
    };
    let backend = app.global_shortcut();
    let result = (|| {
        backend.register(shortcut).map_err(|e| e.to_string())?;
        if let Some(previous) = previous {
            if let Err(error) = backend.unregister(previous) {
                if let Err(rollback) = backend.unregister(shortcut) {
                    log_error!("Parla shortcut rollback failed: {rollback}");
                }
                return Err(error.to_string());
            }
        }
        Ok(())
    })();
    *slot(&mut *state.lock().map_err(|e| e.to_string())?) = if result.is_ok() {
        Some(shortcut)
    } else {
        previous
    };
    result
}

fn parse_shortcut(accelerator: &str) -> Result<Shortcut, String> {
    // "Win", as in Windows and the command hotkey, is the parser's "Super".
    let accelerator = accelerator
        .split('+')
        .map(|token| match token.trim() {
            win if win.eq_ignore_ascii_case("win") => "Super",
            token => token,
        })
        .collect::<Vec<_>>()
        .join("+");
    let shortcut: Shortcut = accelerator
        .parse()
        .map_err(|e| format!("Invalid shortcut: {e}"))?;
    if !supported_code(shortcut.key) {
        return Err("Key is not supported by the Windows listener".into());
    }
    if is_paste(shortcut) {
        return Err(PASTE_RESERVED.into());
    }
    Ok(shortcut)
}

const PASTE_RESERVED: &str = "Ctrl+V is reserved for pasting";

/// RegisterHotKey would consume our synthetic paste and retrigger the flow.
fn is_paste(shortcut: Shortcut) -> bool {
    shortcut == Shortcut::new(Some(Modifiers::CONTROL), Code::KeyV)
}

/// Ctrl, Shift, Alt, Win: each modifier's two keys and its flag. Also the
/// order of `CommandChord`'s sides.
const MODIFIER_PAIRS: [(Code, Code, Modifiers); 4] = [
    (Code::ControlLeft, Code::ControlRight, Modifiers::CONTROL),
    (Code::ShiftLeft, Code::ShiftRight, Modifiers::SHIFT),
    (Code::AltLeft, Code::AltRight, Modifiers::ALT),
    (Code::MetaLeft, Code::MetaRight, Modifiers::SUPER),
];

/// Each modifier in `mods` down and every other one up. Alt means left Alt,
/// so Italian-layout AltGr (Right Alt + synthetic Ctrl) never counts.
#[cfg(any(windows, test))]
fn exactly_held(mods: Modifiers, down: impl Fn(Code) -> bool) -> bool {
    MODIFIER_PAIRS.into_iter().all(|(left, right, modifier)| {
        let want = mods.contains(modifier);
        if modifier == Modifiers::ALT {
            return want == down(left) && !down(right);
        }
        want == (down(left) || down(right))
    })
}

/// Which key of a modifier pair a command chord wants down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// Neither key may be down.
    Off,
    Either,
    Left,
    Right,
}

/// The command hotkey as plain data, parsed once when it is set, so the hook
/// compares four pairs per keystroke and never touches the string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandChord([Side; 4]);

impl Default for CommandChord {
    /// Left Ctrl plus either Shift (`settings::DEFAULT_COMMAND_HOTKEY`).
    fn default() -> Self {
        Self([Side::Left, Side::Either, Side::Off, Side::Off])
    }
}

impl CommandChord {
    /// Every wanted modifier down on its side, every other modifier key up:
    /// a sided modifier's other key, and AltGr, break the hold.
    #[cfg(any(windows, test))]
    fn satisfied(self, down: impl Fn(Code) -> bool) -> bool {
        self.0
            .into_iter()
            .zip(MODIFIER_PAIRS)
            .all(|(side, (left, right, _))| match side {
                Side::Off => !down(left) && !down(right),
                Side::Either => down(left) || down(right),
                Side::Left => down(left) && !down(right),
                Side::Right => down(right) && !down(left),
            })
    }

    /// The modifiers in use, for comparing with a shortcut's.
    fn modifiers(self) -> Modifiers {
        self.0
            .into_iter()
            .zip(MODIFIER_PAIRS)
            .filter(|(side, _)| *side != Side::Off)
            .fold(Modifiers::empty(), |all, (_, (_, _, modifier))| {
                all | modifier
            })
    }
}

/// Parses `command.hotkey` ("LCtrl+Shift"): two or more modifiers and no main
/// key, so it is a hold like the dictation chord. Alt means left Alt only
/// (AltGr types Italian characters). Rejects a chord whose modifiers equal,
/// contain or sit inside the dictation hotkey's hold, since pressing one would
/// pass through the other.
pub fn parse_command_hotkey(command: &str, dictation: &str) -> Result<CommandChord, String> {
    if command.parse().is_ok_and(is_paste) {
        return Err(PASTE_RESERVED.into());
    }
    let mut sides = [Side::Off; 4];
    for token in command.split('+').map(str::trim).filter(|t| !t.is_empty()) {
        let (index, side) = match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => (0, Side::Either),
            "lctrl" => (0, Side::Left),
            "rctrl" => (0, Side::Right),
            "shift" => (1, Side::Either),
            "lshift" => (1, Side::Left),
            "rshift" => (1, Side::Right),
            "alt" | "lalt" => (2, Side::Left),
            "ralt" | "altgr" => {
                return Err("AltGr (right Alt) cannot be part of the command hotkey".into())
            }
            "win" | "super" => (3, Side::Either),
            "lwin" => (3, Side::Left),
            "rwin" => (3, Side::Right),
            _ => return Err("The command hotkey takes modifiers only, like LCtrl+Shift".into()),
        };
        if sides[index] != Side::Off {
            return Err("Name each modifier once in the command hotkey".into());
        }
        sides[index] = side;
    }
    let chord = CommandChord(sides);
    let command = chord.modifiers();
    if command.bits().count_ones() < 2 {
        return Err("The command hotkey needs two or more modifiers, like LCtrl+Shift".into());
    }
    if let Ok(shortcut) = parse_shortcut(dictation) {
        let held = shortcut.mods;
        if held.bits().count_ones() >= 2 && (held.contains(command) || command.contains(held)) {
            return Err("The command hotkey overlaps the dictation hotkey's hold".into());
        }
    }
    Ok(chord)
}

/// Parses `draw_hotkey`: a full accelerator like the dictation hotkey (main
/// key plus modifiers) that starts no other hold on its way down. `command`
/// is the armed command chord, None while command mode is off.
pub fn parse_draw_hotkey(
    draw: &str,
    dictation: &str,
    command: Option<CommandChord>,
) -> Result<Shortcut, String> {
    let shortcut = parse_shortcut(draw).map_err(|error| format!("Draw hotkey: {error}"))?;
    match draw_clash(shortcut, dictation, command) {
        Some(clash) => Err(clash),
        None => Ok(shortcut),
    }
}

/// Why a Draw hotkey that parses cannot sit beside the other hotkeys, for
/// the settings save; one that does not parse is left to `apply`.
pub fn draw_hotkey_clash(
    draw: &str,
    dictation: &str,
    command: Option<CommandChord>,
) -> Option<String> {
    draw_clash(parse_shortcut(draw).ok()?, dictation, command)
}

/// The dictation hotkey itself, or modifiers that would start the dictation
/// or command hold before its key goes down.
fn draw_clash(draw: Shortcut, dictation: &str, command: Option<CommandChord>) -> Option<String> {
    if let Ok(dictation) = parse_shortcut(dictation) {
        if dictation == draw {
            return Some("The Draw hotkey is the dictation hotkey".into());
        }
        if dictation.mods.bits().count_ones() >= 2 && draw.mods.contains(dictation.mods) {
            return Some("The Draw hotkey starts the dictation hotkey's hold".into());
        }
    }
    if command.is_some_and(|command| draw.mods.contains(command.modifiers())) {
        return Some("The Draw hotkey starts the command hotkey's hold".into());
    }
    None
}

// Virtual-key table adapted from rdev 0.5.3's Windows keycodes.rs (MIT).
// Copyright (c) 2020 Nicolas Patry. See THIRD_PARTY_NOTICES.md.
// Keep validation, decoding, and watchdog sampling in one table.
macro_rules! key_map {
    ($($vk:literal => $code:ident),* $(,)?) => {
        fn supported_code(code: Code) -> bool { matches!(code, $(Code::$code)|*) }
        #[cfg(any(windows, test))]
        fn virtual_key(code: Code) -> Option<i32> {
            match code { $(Code::$code => Some($vk),)* _ => None }
        }
        #[cfg(any(windows, test))]
        fn key_code(vk: u32) -> Option<Code> {
            match vk { $($vk => Some(Code::$code),)* _ => None }
        }
    };
}

key_map! {
    164 => AltLeft, 165 => AltRight, 162 => ControlLeft, 163 => ControlRight,
    160 => ShiftLeft, 161 => ShiftRight, 91 => MetaLeft, 0x5c => MetaRight,
    32 => Space, 0x09 => Tab, 27 => Escape, 0x08 => Backspace,
    46 => Delete, 45 => Insert, 36 => Home, 35 => End,
    33 => PageUp, 34 => PageDown, 20 => CapsLock, 144 => NumLock,
    44 => PrintScreen, 145 => ScrollLock, 19 => Pause, 0x0D => Enter,
    38 => ArrowUp, 40 => ArrowDown, 37 => ArrowLeft, 39 => ArrowRight,
    112 => F1, 113 => F2, 114 => F3, 115 => F4,
    116 => F5, 117 => F6, 118 => F7, 119 => F8,
    120 => F9, 121 => F10, 122 => F11, 123 => F12,
    65 => KeyA, 66 => KeyB, 67 => KeyC, 68 => KeyD,
    69 => KeyE, 70 => KeyF, 71 => KeyG, 72 => KeyH,
    73 => KeyI, 74 => KeyJ, 75 => KeyK, 76 => KeyL,
    77 => KeyM, 78 => KeyN, 79 => KeyO, 80 => KeyP,
    81 => KeyQ, 82 => KeyR, 83 => KeyS, 84 => KeyT,
    85 => KeyU, 86 => KeyV, 87 => KeyW, 88 => KeyX,
    89 => KeyY, 90 => KeyZ, 48 => Digit0, 49 => Digit1,
    50 => Digit2, 51 => Digit3, 52 => Digit4, 53 => Digit5,
    54 => Digit6, 55 => Digit7, 56 => Digit8, 57 => Digit9,
    192 => Backquote, 189 => Minus, 187 => Equal, 219 => BracketLeft,
    221 => BracketRight, 186 => Semicolon, 222 => Quote, 220 => Backslash,
    226 => IntlBackslash, 188 => Comma, 190 => Period, 191 => Slash,
}

/// Which modifier-only chord a hold event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    /// The dictation hotkey's modifiers (Ctrl+Alt by default, needs 2+).
    Dictation,
    /// The command hotkey: left Ctrl plus either Shift (PARLA-61).
    Command,
}

/// One logical transition per hold, regardless of OS key repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// The full dictation accelerator (modifiers plus main key) went down.
    Pressed,
    Released,
    /// All of the chord's modifiers went down together.
    ChordPressed(Chord),
    /// A modifier of an active chord was released.
    ChordReleased(Chord),
    /// Escape was pressed while recording: discard the clip without transcribing.
    Cancel,
    /// Another key was pressed during the chord, so it is a different shortcut
    /// (or AltGr typing) rather than a hold.
    ChordCancelled(Chord),
    /// The Draw hotkey was pressed: it starts a Draw session, or finishes
    /// the one running.
    DrawHotkey,
}

#[derive(Default)]
struct HoldState {
    pressed: bool,
}

impl HoldState {
    fn update(&mut self, pressed: bool) -> Option<HotkeyEvent> {
        if self.pressed == pressed {
            return None;
        }
        self.pressed = pressed;
        Some(if pressed {
            HotkeyEvent::Pressed
        } else {
            HotkeyEvent::Released
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_snapshot_cannot_cache_a_synthetic_ctrl_hold() {
        let input = synthetic_input_guard();
        assert_eq!(physical_snapshot(|| vec![Code::ControlLeft]), None);
        drop(input);
        assert_eq!(physical_snapshot(Vec::<Code>::new), Some(vec![]));
    }

    #[test]
    fn watchdog_recovery_removes_modifiers_released_while_hook_was_absent() {
        let mut state = registration();
        state.key_event(Code::ControlLeft, true, false, false, Some(&[]));
        state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft]));
        assert_eq!(
            state.reconcile_main_key(false, Some(&[])),
            Some(HotkeyEvent::Released)
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[])),
            [None, None]
        );
        assert_eq!(
            state.key_event(Code::Space, false, false, true, Some(&[])),
            [None, None]
        );
    }

    #[test]
    fn fresh_press_recovery_does_not_reuse_a_stale_ctrl() {
        let mut state = registration();
        state.key_event(Code::ControlLeft, true, false, false, Some(&[]));
        state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft]));
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[])),
            [Some(HotkeyEvent::Released), None]
        );
    }

    #[test]
    fn a_quiet_watchdog_tick_has_nothing_to_reconcile() {
        // `quiet` lets the timer skip a tick; a full tick must then be a no-op.
        let mut state = chord_registration();
        assert!(state.quiet());
        for key in [Code::KeyA, Code::ShiftLeft, Code::ControlLeft] {
            feed(&mut state, key, true);
            assert!(state.quiet());
            let before = (state.keys.clone(), state.hold.pressed, state.chord_active);
            assert_eq!(state.reconcile_main_key(false, Some(&[])), None);
            assert_eq!(state.chord_reconcile(&[]), [None, None]);
            assert_eq!(
                before,
                (state.keys.clone(), state.hold.pressed, state.chord_active)
            );
            feed(&mut state, key, false);
        }
        // A cached main-key press, a chord, or a hold each need the full tick.
        feed(&mut state, Code::Space, true);
        assert!(!state.quiet());
        assert_eq!(state.reconcile_main_key(false, Some(&[])), None);
        assert!(state.quiet());
        feed(&mut state, Code::ControlLeft, true);
        feed(&mut state, Code::AltLeft, true);
        assert!(state.chord_active && !state.quiet());
        feed(&mut state, Code::Space, true);
        assert!(state.hold.pressed && !state.quiet());
    }

    #[test]
    fn os_samples_are_taken_only_for_the_main_key_press() {
        let mut state = registration();
        let sampled = std::cell::Cell::new(0);
        let sample = || {
            sampled.set(sampled.get() + 1);
            Some([Code::ControlLeft])
        };
        let key_down = std::cell::Cell::new(0);
        let was_down = || {
            key_down.set(key_down.get() + 1);
            false
        };
        for key in [Code::KeyA, Code::ShiftLeft, Code::ControlLeft] {
            state.sampled_key_event(key, true, false, was_down, sample);
            state.sampled_key_event(key, false, false, was_down, sample);
        }
        state.sampled_key_event(Code::ControlLeft, true, false, was_down, sample);
        assert_eq!((key_down.get(), sampled.get()), (0, 0));
        assert_eq!(
            state.sampled_key_event(Code::Space, true, false, was_down, sample),
            [None, Some(HotkeyEvent::Pressed)]
        );
        assert_eq!((key_down.get(), sampled.get()), (1, 0));
        // Missed release: the next fresh press recovers with a snapshot.
        assert_eq!(
            state.sampled_key_event(Code::Space, true, false, was_down, sample),
            [Some(HotkeyEvent::Released), Some(HotkeyEvent::Pressed)]
        );
        assert_eq!((key_down.get(), sampled.get()), (2, 1));
    }

    #[test]
    fn virtual_key_mapping_covers_right_win_and_default_main_key() {
        assert_eq!(key_code(0x5c), Some(Code::MetaRight));
        assert_eq!(virtual_key(Code::Space), Some(32));
    }

    fn registration() -> Registration {
        Registration {
            shortcut: Some(parse_shortcut("Ctrl+Space").unwrap()),
            ..Default::default()
        }
    }

    fn chord_registration() -> Registration {
        Registration {
            shortcut: Some(parse_shortcut("Ctrl+Alt+Space").unwrap()),
            ..Default::default()
        }
    }

    /// One physical key event through the hook's state; at most one chord
    /// transition comes out of it.
    fn feed(state: &mut Registration, key: Code, pressed: bool) -> Option<HotkeyEvent> {
        state.key_event(key, pressed, false, !pressed, Some(&[]));
        let [dictation, command] = state.chord_event(key, pressed);
        assert!(dictation.is_none() || command.is_none());
        dictation.or(command)
    }

    #[test]
    fn ctrl_alt_chord_press_release_and_cancel() {
        let mut state = chord_registration();
        assert_eq!(feed(&mut state, Code::ControlLeft, true), None);
        assert_eq!(
            feed(&mut state, Code::AltLeft, true),
            Some(HotkeyEvent::ChordPressed(Chord::Dictation))
        );
        assert_eq!(
            feed(&mut state, Code::AltLeft, false),
            Some(HotkeyEvent::ChordReleased(Chord::Dictation))
        );
        assert_eq!(feed(&mut state, Code::ControlLeft, false), None);
        feed(&mut state, Code::ControlLeft, true);
        feed(&mut state, Code::AltLeft, true);
        assert_eq!(
            feed(&mut state, Code::KeyA, true),
            Some(HotkeyEvent::ChordCancelled(Chord::Dictation))
        );
    }

    fn command_registration() -> Registration {
        Registration {
            command_armed: true,
            ..chord_registration()
        }
    }

    const COMMAND_PRESSED: Option<HotkeyEvent> = Some(HotkeyEvent::ChordPressed(Chord::Command));
    const COMMAND_RELEASED: Option<HotkeyEvent> = Some(HotkeyEvent::ChordReleased(Chord::Command));
    const COMMAND_CANCELLED: Option<HotkeyEvent> =
        Some(HotkeyEvent::ChordCancelled(Chord::Command));

    #[test]
    fn left_ctrl_and_either_shift_fire_the_command_chord_in_either_order() {
        for shift in [Code::ShiftLeft, Code::ShiftRight] {
            for ctrl_first in [true, false] {
                let mut state = command_registration();
                let (first, second) = if ctrl_first {
                    (Code::ControlLeft, shift)
                } else {
                    (shift, Code::ControlLeft)
                };
                assert_eq!(feed(&mut state, first, true), None);
                assert_eq!(feed(&mut state, second, true), COMMAND_PRESSED);
                // OS key repeat of a held modifier starts nothing new.
                assert_eq!(feed(&mut state, second, true), None);
                assert_eq!(feed(&mut state, shift, false), COMMAND_RELEASED);
                assert_eq!(feed(&mut state, Code::ControlLeft, false), None);
            }
        }
    }

    #[test]
    fn right_ctrl_never_fires_the_command_chord() {
        let mut state = command_registration();
        feed(&mut state, Code::ControlRight, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), None);
        // Right Ctrl joining a left-Ctrl chord breaks it too.
        let mut state = command_registration();
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), COMMAND_PRESSED);
        assert_eq!(
            feed(&mut state, Code::ControlRight, true),
            COMMAND_CANCELLED
        );
    }

    #[test]
    fn another_key_alt_or_altgr_cancels_the_command_chord() {
        for breaker in [
            Code::KeyT,
            Code::KeyN,
            Code::KeyV,
            Code::Escape,
            Code::Space,
            Code::AltLeft,
            Code::AltRight,
            Code::MetaLeft,
        ] {
            let mut state = command_registration();
            feed(&mut state, Code::ControlLeft, true);
            assert_eq!(feed(&mut state, Code::ShiftLeft, true), COMMAND_PRESSED);
            assert_eq!(
                feed(&mut state, breaker, true),
                COMMAND_CANCELLED,
                "{breaker:?}"
            );
            // The rest of the shortcut is silent; releasing it pairs nothing.
            assert_eq!(feed(&mut state, breaker, false), None);
            assert_eq!(feed(&mut state, Code::ShiftLeft, false), None);
            assert_eq!(feed(&mut state, Code::ControlLeft, false), None);
        }
        // Alt already held: Ctrl+Shift+Alt never starts a command.
        let mut state = command_registration();
        feed(&mut state, Code::AltRight, true);
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), None);
    }

    #[test]
    fn the_command_chord_is_silent_while_command_mode_is_off() {
        let mut state = chord_registration();
        for (key, pressed) in [
            (Code::ControlLeft, true),
            (Code::ShiftLeft, true),
            (Code::KeyT, true),
            (Code::KeyT, false),
            (Code::ShiftLeft, false),
            (Code::ControlLeft, false),
        ] {
            assert_eq!(feed(&mut state, key, pressed), None);
            assert!(state.quiet());
        }
    }

    #[test]
    fn turning_command_mode_off_mid_hold_still_pairs_the_release() {
        let mut state = command_registration();
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), COMMAND_PRESSED);
        state.command_armed = false;
        assert_eq!(feed(&mut state, Code::ShiftLeft, false), COMMAND_RELEASED);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), None);
    }

    fn rebound(command: &str) -> Registration {
        Registration {
            command_chord: parse_command_hotkey(command, "Ctrl+Alt+Space").unwrap(),
            ..command_registration()
        }
    }

    #[test]
    fn a_rebound_command_hotkey_fires_on_its_own_keys_only() {
        let mut state = rebound("Ctrl+Win");
        feed(&mut state, Code::ControlRight, true);
        assert_eq!(feed(&mut state, Code::MetaLeft, true), COMMAND_PRESSED);
        assert_eq!(
            feed(&mut state, Code::ControlRight, false),
            COMMAND_RELEASED
        );
        // The old default no longer fires.
        let mut state = rebound("Ctrl+Win");
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), None);
        // A sided modifier wants that key: left Shift neither starts the
        // chord nor counts as its right Shift.
        let mut state = rebound("LCtrl+RShift");
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), None);
        let mut state = rebound("LCtrl+RShift");
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::ShiftRight, true), COMMAND_PRESSED);
        assert_eq!(feed(&mut state, Code::ShiftLeft, true), COMMAND_CANCELLED);
    }

    #[test]
    fn the_default_command_hotkey_parses_to_the_default_chord() {
        assert_eq!(
            parse_command_hotkey(crate::settings::DEFAULT_COMMAND_HOTKEY, "Ctrl+Alt+Space"),
            Ok(CommandChord::default())
        );
    }

    #[test]
    fn command_watchdog_ends_a_missed_release() {
        let mut state = command_registration();
        feed(&mut state, Code::ControlLeft, true);
        feed(&mut state, Code::ShiftRight, true);
        assert!(!state.quiet());
        assert_eq!(
            state.chord_reconcile(&[Code::ControlLeft, Code::ShiftRight]),
            [None, None]
        );
        assert_eq!(
            state.chord_reconcile(&[Code::ControlLeft]),
            [None, COMMAND_RELEASED]
        );
        assert!(state.quiet());
    }

    #[test]
    fn dictation_chord_and_lock_are_unchanged_with_command_mode_on() {
        let mut state = command_registration();
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(
            feed(&mut state, Code::AltLeft, true),
            Some(HotkeyEvent::ChordPressed(Chord::Dictation))
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[])),
            [None, Some(HotkeyEvent::Pressed)]
        );
        // Shift joining Ctrl+Alt ends the dictation chord as before, and
        // never starts a command while Alt is down.
        let mut state = command_registration();
        feed(&mut state, Code::ControlLeft, true);
        feed(&mut state, Code::AltLeft, true);
        assert_eq!(
            feed(&mut state, Code::ShiftLeft, true),
            Some(HotkeyEvent::ChordReleased(Chord::Dictation))
        );
        assert_eq!(feed(&mut state, Code::AltLeft, false), None);
    }

    fn draw_registration() -> Registration {
        Registration {
            draw_shortcut: Some(
                parse_draw_hotkey(
                    DEFAULT_DRAW_SHORTCUT,
                    "Ctrl+Alt+Space",
                    Some(CommandChord::default()),
                )
                .unwrap(),
            ),
            ..command_registration()
        }
    }

    /// Every event one physical key emits through the hook, in order.
    fn hook(state: &mut Registration, key: Code, pressed: bool) -> Vec<HotkeyEvent> {
        state
            .hook_events(key, pressed, || !pressed, || Some([]))
            .into_iter()
            .flatten()
            .collect()
    }

    #[test]
    fn the_default_draw_hotkey_fires_once_and_starts_no_hold() {
        for win in [Code::MetaLeft, Code::MetaRight] {
            let mut state = draw_registration();
            // Win+Shift is neither the dictation nor the command chord.
            assert_eq!(hook(&mut state, win, true), []);
            assert_eq!(hook(&mut state, Code::ShiftLeft, true), []);
            assert_eq!(
                hook(&mut state, Code::KeyD, true),
                [HotkeyEvent::DrawHotkey]
            );
            // OS key repeat neither finishes the session nor starts another.
            assert_eq!(hook(&mut state, Code::KeyD, true), []);
            hook(&mut state, Code::KeyD, false);
            assert_eq!(
                hook(&mut state, Code::KeyD, true),
                [HotkeyEvent::DrawHotkey]
            );
        }
        // An extra modifier, or D alone, are not the hotkey.
        for held in [
            &[Code::MetaLeft, Code::ShiftLeft, Code::ControlLeft][..],
            &[Code::ShiftLeft],
            &[],
        ] {
            let mut state = draw_registration();
            for key in held {
                hook(&mut state, *key, true);
            }
            assert!(!hook(&mut state, Code::KeyD, true).contains(&HotkeyEvent::DrawHotkey));
        }
    }

    #[test]
    fn during_a_draw_session_only_the_draw_hotkey_counts() {
        let mut state = draw_registration();
        state.draw_active = true;
        // The dictation chord, its main key, the command chord and Esc.
        for (key, pressed) in [
            (Code::ControlLeft, true),
            (Code::AltLeft, true),
            (Code::Space, true),
            (Code::Space, false),
            (Code::AltLeft, false),
            (Code::ShiftLeft, true),
            (Code::Escape, true),
            (Code::Escape, false),
            (Code::ShiftLeft, false),
        ] {
            assert_eq!(hook(&mut state, key, pressed), [], "{key:?} {pressed}");
        }
        assert!(state.quiet());
        hook(&mut state, Code::ControlLeft, false);
        hook(&mut state, Code::MetaLeft, true);
        hook(&mut state, Code::ShiftLeft, true);
        assert_eq!(
            hook(&mut state, Code::KeyD, true),
            [HotkeyEvent::DrawHotkey]
        );
    }

    #[test]
    fn the_draw_hotkey_needs_a_key_and_starts_no_other_hold() {
        let command = Some(CommandChord::default());
        assert!(parse_draw_hotkey("Win+Shift+D", "Ctrl+Alt+Space", command).is_ok());
        assert!(parse_draw_hotkey("Super+Shift+D", "Ctrl+Alt+Space", command).is_ok());
        for (draw, why) in [
            ("Ctrl+V", "Ctrl+V"),
            ("Ctrl+Alt+Space", "dictation hotkey"),
            // Its modifiers would start the dictation or command hold first.
            ("Ctrl+Alt+D", "dictation hotkey's hold"),
            ("Ctrl+Shift+D", "command hotkey's hold"),
        ] {
            let error = parse_draw_hotkey(draw, "Ctrl+Alt+Space", command).unwrap_err();
            assert!(error.contains(why), "{draw}: {error}");
        }
        // With command mode off, its chord blocks nothing.
        assert!(parse_draw_hotkey("Ctrl+Shift+D", "Ctrl+Alt+Space", None).is_ok());
    }

    /// Any Draw hotkey the save accepts, pressed with its modifiers in any
    /// order, emits the Draw hotkey and nothing else, so it can neither start
    /// a dictation or command hold nor end a locked one.
    #[test]
    fn every_accepted_draw_hotkey_starts_and_ends_no_other_hold() {
        const MODS: [(&str, Code); 4] = [
            ("Ctrl", Code::ControlLeft),
            ("Shift", Code::ShiftLeft),
            ("Alt", Code::AltLeft),
            ("Win", Code::MetaLeft),
        ];
        let commands = [
            None,
            Some(CommandChord::default()),
            Some(parse_command_hotkey("RCtrl+Alt", "F9").unwrap()),
        ];
        let mut accepted = 0;
        for dictation in [
            "Ctrl+Alt+Space",
            "Ctrl+Shift+Space",
            "Alt+Shift+D",
            "Ctrl+Win+Space",
            "Ctrl+Space",
            "Shift+F9",
            "F9",
        ] {
            for command in commands {
                for mask in 0..16_usize {
                    let mods: Vec<_> = (0..4).filter(|i| mask & (1 << i) != 0).collect();
                    for key in [("D", Code::KeyD), ("Space", Code::Space), ("F9", Code::F9)] {
                        let names: Vec<_> = mods.iter().map(|&i| MODS[i].0).collect();
                        let draw = [names, vec![key.0]].concat().join("+");
                        let Ok(shortcut) = parse_draw_hotkey(&draw, dictation, command) else {
                            continue;
                        };
                        accepted += 1;
                        // Every press order: rotate the modifiers, both ways.
                        for turn in 0..mods.len().max(1) {
                            for reverse in [false, true] {
                                let mut order: Vec<Code> =
                                    mods.iter().map(|&i| MODS[i].1).collect();
                                order.rotate_left(turn);
                                if reverse {
                                    order.reverse();
                                }
                                let mut state = Registration {
                                    shortcut: Some(parse_shortcut(dictation).unwrap()),
                                    command_armed: command.is_some(),
                                    command_chord: command.unwrap_or_default(),
                                    draw_shortcut: Some(shortcut),
                                    ..Default::default()
                                };
                                let mut events = Vec::new();
                                for &code in &order {
                                    events.extend(hook(&mut state, code, true));
                                }
                                events.extend(hook(&mut state, key.1, true));
                                events.extend(hook(&mut state, key.1, false));
                                for &code in order.iter().rev() {
                                    events.extend(hook(&mut state, code, false));
                                }
                                assert_eq!(
                                    events,
                                    [HotkeyEvent::DrawHotkey],
                                    "Draw {draw}, dictation {dictation}, command {command:?}, order {order:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(accepted > 100, "only {accepted} Draw hotkeys accepted");
    }

    #[test]
    fn altgr_and_single_modifier_shortcuts_never_form_a_chord() {
        let mut state = chord_registration();
        feed(&mut state, Code::ControlLeft, true);
        assert_eq!(feed(&mut state, Code::AltRight, true), None);
        let mut single = registration();
        assert_eq!(feed(&mut single, Code::ControlLeft, true), None);
    }

    #[test]
    fn chord_watchdog_ends_a_missed_release() {
        let mut state = chord_registration();
        feed(&mut state, Code::ControlLeft, true);
        feed(&mut state, Code::AltLeft, true);
        assert_eq!(
            state.chord_reconcile(&[Code::ControlLeft, Code::AltLeft]),
            [None, None]
        );
        assert_eq!(
            state.chord_reconcile(&[Code::ControlLeft]),
            [Some(HotkeyEvent::ChordReleased(Chord::Dictation)), None]
        );
    }

    #[test]
    fn a_software_tap_of_the_full_shortcut_is_one_press() {
        const CTRL: Code = Code::ControlLeft;
        const ALT: Code = Code::AltLeft;
        let with = |accelerator: &str| Registration {
            shortcut: Some(parse_shortcut(accelerator).unwrap()),
            ..Default::default()
        };
        let press = |state: &mut Registration, key, was_down, down: Option<&[Code]>| {
            state.injected_event(key, true, || was_down, || down)
        };
        let mut state = with("Ctrl+Alt+Space");
        let both: Option<&[Code]> = Some(&[CTRL, ALT]);

        // Each tap is one press, and leaves the physical state alone.
        for _ in 0..2 {
            assert_eq!(
                press(&mut state, Code::Space, false, both),
                Some(HotkeyEvent::Pressed)
            );
            assert!(state.quiet() && state.keys.is_empty());
        }
        // A key repeat is not a press.
        assert_eq!(press(&mut state, Code::Space, true, both), None);
        // Missing or extra modifiers, AltGr, and Parla's own synthetic input.
        for down in [
            Some(&[][..]),
            Some(&[CTRL][..]),
            Some(&[CTRL, ALT, Code::ShiftLeft][..]),
            Some(&[CTRL, Code::AltRight][..]),
            None,
        ] {
            assert_eq!(press(&mut state, Code::Space, false, down), None);
        }
        // A Draw session silences dictation.
        state.draw_active = true;
        assert_eq!(press(&mut state, Code::Space, false, both), None);
        // One modifier is too close to a copy another tool sends.
        let mut copy = with("Ctrl+C");
        assert_eq!(press(&mut copy, Code::KeyC, false, Some(&[CTRL])), None);
    }

    #[test]
    fn software_holds_the_chord_until_it_releases_it() {
        const CTRL: Code = Code::ControlLeft;
        const ALT: Code = Code::AltLeft;
        const PRESSED: Option<HotkeyEvent> = Some(HotkeyEvent::ChordPressed(Chord::Dictation));
        const RELEASED: Option<HotkeyEvent> = Some(HotkeyEvent::ChordReleased(Chord::Dictation));
        const CANCELLED: Option<HotkeyEvent> = Some(HotkeyEvent::ChordCancelled(Chord::Dictation));
        // `down` is the OS state before the event, as in the hook.
        fn send(
            state: &mut Registration,
            key: Code,
            pressed: bool,
            down: &[Code],
        ) -> Option<HotkeyEvent> {
            state.injected_event(key, pressed, || down.contains(&key), || Some(down))
        }
        let held = || {
            let mut state = Registration {
                shortcut: Some(parse_shortcut("Ctrl+Alt+Space").unwrap()),
                ..Default::default()
            };
            assert_eq!(send(&mut state, CTRL, true, &[]), None);
            assert_eq!(send(&mut state, ALT, true, &[CTRL]), PRESSED);
            assert!(!state.quiet() && state.keys.is_empty());
            state
        };

        // Held, a key repeat and a watchdog tick change nothing; one release.
        let mut state = held();
        assert_eq!(send(&mut state, ALT, true, &[CTRL, ALT]), None);
        assert_eq!(state.chord_reconcile(&[CTRL, ALT]), [None, None]);
        assert_eq!(send(&mut state, ALT, false, &[CTRL, ALT]), RELEASED);
        assert_eq!(send(&mut state, CTRL, false, &[CTRL]), None);
        assert!(state.quiet());

        // A full tap starts the hold, then the main key latches it.
        let mut state = held();
        assert_eq!(
            send(&mut state, Code::Space, true, &[CTRL, ALT]),
            Some(HotkeyEvent::Pressed)
        );
        assert_eq!(send(&mut state, ALT, false, &[CTRL, ALT]), RELEASED);

        // Another key makes it a different shortcut, whoever presses it.
        let mut state = held();
        assert_eq!(send(&mut state, Code::KeyT, true, &[CTRL, ALT]), CANCELLED);
        assert_eq!(send(&mut state, ALT, false, &[CTRL, ALT]), None);
        let mut state = held();
        let events = state.hook_events(Code::KeyT, true, || false, || Some([CTRL, ALT]));
        assert_eq!(events, [None, None, CANCELLED, None, None]);

        // A missed release is caught by the watchdog.
        let mut state = held();
        assert_eq!(state.chord_reconcile(&[CTRL]), [RELEASED, None]);
        assert!(state.quiet());

        // AltGr, Parla's own input, a physical hold and a Draw session.
        let mut state = Registration {
            shortcut: Some(parse_shortcut("Ctrl+Alt+Space").unwrap()),
            ..Default::default()
        };
        assert_eq!(send(&mut state, Code::AltRight, true, &[CTRL]), None);
        let own = state.injected_event(ALT, true, || false, || None::<[Code; 0]>);
        assert_eq!(own, None);
        state.chord_active = true;
        assert_eq!(send(&mut state, ALT, true, &[CTRL]), None);
        state.chord_active = false;
        state.draw_active = true;
        assert_eq!(send(&mut state, ALT, true, &[CTRL]), None);
    }

    #[test]
    fn injected_modifier_release_does_not_break_next_hold_with_ctrl_still_held() {
        let mut state = registration();
        state.key_event(
            Code::ControlLeft,
            true,
            false,
            false,
            Some(&[Code::ControlLeft]),
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft])),
            [None, Some(HotkeyEvent::Pressed)]
        );
        state.key_event(Code::Space, false, false, true, Some(&[Code::ControlLeft]));
        state.key_event(
            Code::ControlLeft,
            false,
            true,
            true,
            Some(&[Code::ControlLeft]),
        );
        state.key_event(
            Code::ControlLeft,
            true,
            true,
            false,
            Some(&[Code::ControlLeft]),
        );
        state.key_event(
            Code::ControlLeft,
            false,
            true,
            true,
            Some(&[Code::ControlLeft]),
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft])),
            [None, Some(HotkeyEvent::Pressed)]
        );
    }

    #[test]
    fn watchdog_closes_a_missed_release_once_and_allows_next_hold() {
        let mut state = registration();
        state.key_event(
            Code::ControlLeft,
            true,
            false,
            false,
            Some(&[Code::ControlLeft]),
        );
        state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft]));
        assert_eq!(
            state.reconcile_main_key(true, Some(&[Code::ControlLeft])),
            None
        );
        assert_eq!(
            state.reconcile_main_key(false, Some(&[Code::ControlLeft])),
            Some(HotkeyEvent::Released)
        );
        assert_eq!(
            state.reconcile_main_key(false, Some(&[Code::ControlLeft])),
            None
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft])),
            [None, Some(HotkeyEvent::Pressed)]
        );
        assert_eq!(
            state.key_event(Code::Space, false, false, true, Some(&[Code::ControlLeft])),
            [None, Some(HotkeyEvent::Released)]
        );
    }

    #[test]
    fn watchdog_stays_idle_and_resyncs_while_nothing_is_pending() {
        let state = registration();
        assert!(state.quiet());
        assert_eq!(state.tick_plan(false), Tick::Resync);
    }

    #[test]
    fn watchdog_arms_on_a_hold_and_disarms_once_it_ends() {
        let mut state = registration();
        state.key_event(
            Code::ControlLeft,
            true,
            false,
            false,
            Some(&[Code::ControlLeft]),
        );
        // Ctrl alone is not a hold: still idle.
        assert!(state.quiet());
        state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft]));
        // The hook arms the fast timer here; its ticks reconcile.
        assert!(!state.quiet());
        assert_eq!(state.tick_plan(true), Tick::Reconcile);
        assert_eq!(state.tick_plan(false), Tick::Reconcile);
        // A missed release is still recovered by the fast tick, then it disarms.
        assert_eq!(
            state.reconcile_main_key(false, Some(&[Code::ControlLeft])),
            Some(HotkeyEvent::Released)
        );
        assert_eq!(state.tick_plan(true), Tick::Disarm);
    }

    #[test]
    fn refresh_is_by_elapsed_time_so_a_typed_space_never_reinstalls_the_hook() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        // Space typed: arm, then disarm ~100 ms later, 1 s after the last refresh.
        assert!(!refresh_due(&Tick::Disarm, Duration::from_millis(100)));
        assert!(!refresh_due(&Tick::Disarm, secs(4)));
        // A busy session: the disarm tick still refreshes once it is overdue.
        assert!(refresh_due(&Tick::Disarm, secs(5)));
        assert!(refresh_due(&Tick::Disarm, secs(60)));
        // The idle timer always refreshes; a fast reconcile tick never does.
        assert!(refresh_due(&Tick::Resync, Duration::ZERO));
        assert!(!refresh_due(&Tick::Reconcile, secs(60)));
    }

    #[test]
    fn watchdog_stays_armed_while_the_main_key_press_is_cached() {
        let mut state = registration();
        state.key_event(Code::Space, true, false, false, Some(&[]));
        // No chord, so no hold, but the cached press needs its release cleared.
        assert!(!state.quiet());
        assert_eq!(state.tick_plan(true), Tick::Reconcile);
        state.reconcile_main_key(false, Some(&[]));
        assert_eq!(state.tick_plan(true), Tick::Disarm);
    }

    #[test]
    fn fresh_press_reconciles_a_missed_release_before_next_press() {
        let mut state = registration();
        state.key_event(
            Code::ControlLeft,
            true,
            false,
            false,
            Some(&[Code::ControlLeft]),
        );
        state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft]));
        // Physical up was missed, but the pre-event async state is now up.
        assert_eq!(
            state.key_event(Code::Space, true, false, false, Some(&[Code::ControlLeft])),
            [Some(HotkeyEvent::Released), Some(HotkeyEvent::Pressed)]
        );
        assert_eq!(
            state.key_event(Code::Space, true, false, true, Some(&[Code::ControlLeft])),
            [None, None]
        );
    }

    #[test]
    fn extra_modifiers_do_not_activate_a_different_accelerator() {
        let mut state = Registration {
            shortcut: Some(parse_shortcut("Ctrl+Space").unwrap()),
            ..Default::default()
        };
        state.raw_event(Code::ControlLeft, true);
        state.raw_event(Code::MetaRight, true);
        assert_eq!(state.raw_event(Code::Space, true), None);
        assert_eq!(state.raw_event(Code::Space, false), None);
    }

    #[test]
    fn raw_events_preserve_rapid_holds_without_polling() {
        let mut state = Registration {
            shortcut: Some(parse_shortcut("Ctrl+Space").unwrap()),
            ..Default::default()
        };
        assert_eq!(state.raw_event(Code::ControlLeft, true), None);
        let events: Vec<_> = [true, true, false, true, false]
            .into_iter()
            .filter_map(|down| state.raw_event(Code::Space, down))
            .collect();
        assert_eq!(
            events,
            [
                HotkeyEvent::Pressed,
                HotkeyEvent::Released,
                HotkeyEvent::Pressed,
                HotkeyEvent::Released
            ]
        );
    }

    #[test]
    fn raw_release_works_for_both_modifier_release_orders() {
        for control in [Code::ControlLeft, Code::ControlRight] {
            for ctrl_first in [true, false] {
                let mut state = Registration {
                    shortcut: Some(parse_shortcut("Ctrl+Space").unwrap()),
                    ..Default::default()
                };
                state.raw_event(control, true);
                assert_eq!(
                    state.raw_event(Code::Space, true),
                    Some(HotkeyEvent::Pressed)
                );
                if ctrl_first {
                    assert_eq!(state.raw_event(control, false), None);
                }
                assert_eq!(
                    state.raw_event(Code::Space, false),
                    Some(HotkeyEvent::Released)
                );
                if !ctrl_first {
                    assert_eq!(state.raw_event(control, false), None);
                }
            }
        }
    }

    #[test]
    fn main_key_repeat_cannot_start_a_hold_after_modifiers_are_added() {
        let mut state = Registration {
            shortcut: Some(parse_shortcut("Ctrl+Space").unwrap()),
            ..Default::default()
        };
        assert_eq!(state.raw_event(Code::Space, true), None);
        state.raw_event(Code::ControlLeft, true);
        assert_eq!(state.raw_event(Code::Space, true), None);
        assert_eq!(state.raw_event(Code::Space, false), None);
        assert_eq!(
            state.raw_event(Code::Space, true),
            Some(HotkeyEvent::Pressed)
        );
    }

    #[test]
    fn rejects_invalid_accelerators_and_the_synthetic_paste_chord() {
        for accelerator in ["", "Ctrl+NotAKey", "Ctrl+V", "Control+KeyV"] {
            assert!(parse_shortcut(accelerator).is_err(), "{accelerator}");
        }
        assert!(parse_shortcut("Ctrl+Space").is_ok());
        assert!(parse_shortcut("Ctrl+Shift+F9").is_ok());
    }

    #[test]
    fn command_hotkey_is_two_or_more_modifiers_and_nothing_else() {
        for accepted in [
            "LCtrl+Shift",
            "Ctrl+Shift",
            "rctrl + lshift",
            "Ctrl+Alt+Shift+Win",
            "LWin+Alt",
        ] {
            assert!(parse_command_hotkey(accepted, "F9").is_ok(), "{accepted}");
        }
        for (rejected, why) in [
            ("", "two or more"),
            ("LCtrl", "two or more"),
            ("Ctrl+V", "reserved for pasting"),
            ("Ctrl+Shift+F9", "modifiers only"),
            ("Ctrl+RAlt", "AltGr"),
            ("Ctrl+AltGr", "AltGr"),
            ("LCtrl+RCtrl", "once"),
            ("Shift+Shift", "once"),
        ] {
            let error = parse_command_hotkey(rejected, "F9").unwrap_err();
            assert!(error.contains(why), "{rejected}: {error}");
        }
    }

    #[test]
    fn command_hotkey_may_not_overlap_the_dictation_hold() {
        // Equal, contained or containing modifier sets pass through each other.
        for (command, dictation) in [
            ("Ctrl+Alt", "Ctrl+Alt+Space"),
            ("RCtrl+Alt", "Ctrl+Alt+Space"),
            ("Ctrl+Alt+Shift", "Ctrl+Alt+Space"),
            ("LCtrl+Shift", "Ctrl+Shift+F9"),
            ("LCtrl+Shift", "Ctrl+Alt+Shift+Space"),
        ] {
            let error = parse_command_hotkey(command, dictation).unwrap_err();
            assert!(
                error.contains("dictation hotkey"),
                "{command} vs {dictation}"
            );
        }
        // Disjoint holds, or a dictation hotkey with no hold, are fine.
        for (command, dictation) in [
            ("LCtrl+Shift", "Ctrl+Alt+Space"),
            ("Ctrl+Win", "Ctrl+Alt+Space"),
            ("LCtrl+Shift", "Ctrl+F9"),
            ("LCtrl+Shift", "not a hotkey"),
        ] {
            assert!(
                parse_command_hotkey(command, dictation).is_ok(),
                "{command} vs {dictation}"
            );
        }
    }

    #[test]
    fn emits_one_pair_per_hold_despite_repeat_and_duplicate_release() {
        let mut state = HoldState::default();
        let events: Vec<_> = [false, true, true, true, false, false, true, false]
            .into_iter()
            .filter_map(|pressed| state.update(pressed))
            .collect();
        assert_eq!(
            events,
            [
                HotkeyEvent::Pressed,
                HotkeyEvent::Released,
                HotkeyEvent::Pressed,
                HotkeyEvent::Released
            ]
        );
    }

    #[test]
    fn release_does_not_require_modifiers_to_still_be_down() {
        let mut state = HoldState::default();
        assert_eq!(state.update(true), Some(HotkeyEvent::Pressed));
        // The Windows backend reports main-key release independently of Ctrl.
        assert_eq!(state.update(false), Some(HotkeyEvent::Released));
    }
}

#[cfg(windows)]
mod windows_hook {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        ptr::null_mut,
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    };

    struct Context {
        state: Arc<Mutex<Registration>>,
        events: Sender<HotkeyEvent>,
    }

    thread_local! {
        // Windows calls a low-level hook on its installing message-loop thread.
        static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
        // The watchdog timer's id and whether it runs at the fast cadence;
        // only this thread's hook and message loop touch them.
        static TIMER: Cell<usize> = const { Cell::new(0) };
        static FAST: Cell<bool> = const { Cell::new(false) };
    }

    /// Switch the thread timer between the fast and idle cadence. Passing the
    /// existing id makes `SetTimer` replace it, so there is never a second one.
    fn set_cadence(fast: bool) {
        let ms = if fast {
            WATCHDOG_FAST_MS
        } else {
            WATCHDOG_IDLE_MS
        };
        // SAFETY: a thread-owned timer posts WM_TIMER to this message queue.
        let id = unsafe { SetTimer(null_mut(), TIMER.get(), ms, None) };
        if id != 0 {
            TIMER.set(id);
            FAST.set(fast);
        }
    }

    fn modifier_snapshot() -> Option<Vec<Code>> {
        physical_snapshot(|| {
            MODIFIER_KEYS
                .into_iter()
                .filter(|key| {
                    // SAFETY: all entries have a valid virtual-key mapping. Snapshot
                    // only at startup/recovery; normal events retain physical state so
                    // injected cleanup cannot make a held modifier appear released.
                    (unsafe { GetAsyncKeyState(virtual_key(*key).expect("modifier mapping")) }) < 0
                })
                .collect()
        })
    }

    struct Hook(HHOOK);

    impl Hook {
        fn install() -> Result<Self, String> {
            // SAFETY: callback has the required ABI, and the module handle is
            // valid for this process. The hook is owned/unhooked on this thread.
            let hook = unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(callback),
                    GetModuleHandleW(null_mut()),
                    0,
                )
            };
            if hook.is_null() {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                Ok(Self(hook))
            }
        }
    }

    impl Drop for Hook {
        fn drop(&mut self) {
            // SAFETY: self owns this hook. A timeout may already have removed it.
            unsafe {
                UnhookWindowsHookEx(self.0);
            }
        }
    }

    /// A software-sent key: only the dictation shortcut counts.
    fn handle_injected(vk: u32, pressed: bool) {
        let Some(key) = key_code(vk) else { return };
        CONTEXT.with(|context| {
            if let Some(context) = context.borrow().as_ref() {
                let mut state = context.state.lock().unwrap_or_else(|e| e.into_inner());
                let event = state.injected_event(
                    key,
                    pressed,
                    // The PRE-event state, as in `handle`.
                    || unsafe { GetAsyncKeyState(vk as i32) } < 0,
                    modifier_snapshot,
                );
                if let Some(event) = event {
                    let _ = context.events.send(event);
                }
                if !FAST.get() && !state.quiet() {
                    set_cadence(true);
                }
            }
        });
    }

    /// One keyboard notification from the hook; true swallows it.
    fn handle(vk: u32, flags: u32, message: u32) -> bool {
        let pressed = match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0 {
            // A lower-integrity (sandboxed) process must not start the microphone.
            if let (0, Some(pressed)) = (flags & LLKHF_LOWER_IL_INJECTED, pressed) {
                handle_injected(vk, pressed);
            }
            return false;
        }
        // SeqCst pairs with the paste's disarm: either this sees it, or the
        // paste sees ESC_SWALLOWED.
        if vk == u32::from(VK_ESCAPE) && RECORDING.load(std::sync::atomic::Ordering::SeqCst) {
            if pressed == Some(true) {
                ESC_SWALLOWED.store(true, std::sync::atomic::Ordering::SeqCst);
                CONTEXT.with(|context| {
                    if let Some(context) = context.borrow().as_ref() {
                        let _ = context.events.send(HotkeyEvent::Cancel);
                    }
                });
            }
            // Swallow both edges so no app sees a half-pressed Escape.
            return true;
        }
        if let (Some(key), Some(pressed)) = (key_code(vk), pressed) {
            CONTEXT.with(|context| {
                if let Some(context) = context.borrow().as_ref() {
                    let mut state = context.state.lock().unwrap_or_else(|e| e.into_inner());
                    let events = state.hook_events(
                        key,
                        pressed,
                        // This is the PRE-event logical state, not the new press.
                        // https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc
                        || unsafe { GetAsyncKeyState(vk as i32) } < 0,
                        modifier_snapshot,
                    );
                    for event in events.into_iter().flatten() {
                        let _ = context.events.send(event);
                    }
                    // A state check per tracked key. SetTimer (one cheap syscall)
                    // runs each time the state turns pending: once per hold, and
                    // once per typed main key (Space) since that arms briefly.
                    if !FAST.get() && !state.quiet() {
                        set_cadence(true);
                    }
                }
            });
        }
        false
    }

    unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: HC_ACTION keyboard notifications provide KBDLLHOOKSTRUCT
            // at lparam, valid for the duration of this callback.
            let input = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if handle(input.vkCode, input.flags, wparam as u32) {
                return 1;
            }
        }
        // SAFETY: every event is forwarded; Tauri's RegisterHotKey reserves the
        // accelerator. No mouse hook or text translation is installed here.
        unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
    }

    pub(super) fn run(
        state: Arc<Mutex<Registration>>,
        events: Sender<HotkeyEvent>,
        ready: Sender<Result<(), String>>,
    ) -> Result<(), String> {
        CONTEXT.with(|context| {
            *context.borrow_mut() = Some(Context {
                state: state.clone(),
                events: events.clone(),
            })
        });
        let mut hook = match Hook::install() {
            Ok(hook) => hook,
            Err(error) => {
                let _ = ready.send(Err(error.clone()));
                return Err(error);
            }
        };
        set_cadence(false);
        let timer = TIMER.get();
        if timer == 0 {
            let error = std::io::Error::last_os_error().to_string();
            let _ = ready.send(Err(error.clone()));
            return Err(error);
        }
        if let Some(snapshot) = modifier_snapshot() {
            state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .sync_modifiers(&snapshot);
        }
        let _ = ready.send(Ok(()));
        let mut last_refresh = Instant::now();
        loop {
            // SAFETY: initialized output storage; no HWND filter means all
            // messages for this dedicated thread, including keyboard hooks.
            let mut message = unsafe { std::mem::zeroed::<MSG>() };
            let status = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
            if status <= 0 {
                break;
            }
            if message.message == WM_TIMER && message.wParam == timer {
                // A quiet fast tick would sample nine keys to change nothing:
                // drop to the idle cadence instead. Hook callbacks run on this
                // thread, so the state cannot change between this check and a
                // full pass.
                let plan = state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .tick_plan(FAST.get());
                // Disarming restarts the 5 s period, so a busy session would never
                // reach an idle tick: a disarm tick resyncs when one is overdue.
                let refresh_due = refresh_due(&plan, last_refresh.elapsed());
                if plan == Tick::Disarm {
                    set_cadence(false);
                    if !refresh_due {
                        // Quiet: nothing to reconcile or sample.
                        continue;
                    }
                }
                // Pending state seen by a slow tick (set outside the hook):
                // speed up so a missed release is caught within 100 ms.
                if plan == Tick::Reconcile && !FAST.get() {
                    set_cadence(true);
                }
                if refresh_due {
                    last_refresh = Instant::now();
                }
                let Some(snapshot) = modifier_snapshot() else {
                    continue;
                };
                let (recovered, active) = {
                    let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
                    let down = state
                        .shortcut
                        .and_then(|shortcut| virtual_key(shortcut.key))
                        .is_some_and(|vk| unsafe { GetAsyncKeyState(vk) } < 0);
                    let recovered = state.reconcile_main_key(down, Some(&snapshot));
                    if let Some(event) = recovered {
                        let _ = events.send(event);
                    }
                    for event in state.chord_reconcile(&snapshot).into_iter().flatten() {
                        let _ = events.send(event);
                    }
                    (recovered.is_some(), state.hold.pressed)
                };
                // Reinstall after a lost release (possibly timeout removal),
                // and periodically while idle to recover silent hook removal.
                // Install first so failure leaves the existing hook intact.
                if recovered || (!active && refresh_due) {
                    match Hook::install() {
                        Ok(replacement) => {
                            hook = replacement;
                            state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .sync_modifiers(&snapshot);
                        }
                        Err(error) => eprintln!("Parla keyboard hook refresh failed: {error}"),
                    }
                }
            } else {
                // SAFETY: message was obtained from this thread's message queue.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        // Pair a final release before stopping if the message loop terminates.
        if let Some(event) = state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reconcile_main_key(false, Some(&[]))
        {
            let _ = events.send(event);
        }
        // SAFETY: timer belongs to this thread and is no longer needed.
        unsafe {
            KillTimer(null_mut(), timer);
        }
        drop(hook);
        Err("keyboard message loop ended".into())
    }

    #[cfg(test)]
    mod bench {
        use super::*;
        use std::time::{Duration, Instant};

        fn percentiles(label: &str, mut micros: Vec<f64>) {
            micros.sort_by(f64::total_cmp);
            let at = |q: f64| micros[((micros.len() - 1) as f64 * q) as usize];
            let mean = micros.iter().sum::<f64>() / micros.len() as f64;
            println!(
                "{label}: n={} mean={mean:.2}us p50={:.2} p90={:.2} p99={:.2} max={:.1}",
                micros.len(),
                at(0.5),
                at(0.9),
                at(0.99),
                at(1.0)
            );
        }

        /// Cost of the hook's per-keystroke work (the real `handle` path).
        /// `cargo test --release hook_path_cost -- --ignored --nocapture`
        #[test]
        #[ignore = "timing benchmark"]
        fn hook_path_cost() {
            let (events, received) = mpsc::channel();
            let state = Arc::new(Mutex::new(Registration {
                shortcut: Some(parse_shortcut("Ctrl+Alt+Space").unwrap()),
                ..Default::default()
            }));
            CONTEXT.with(|context| {
                *context.borrow_mut() = Some(Context {
                    state: state.clone(),
                    events,
                })
            });
            // Typing: letters, a Shift'd capital, and Space (the main key).
            let typing: [(u32, bool); 10] = [
                (0x41, true),
                (0x41, false),
                (160, true),
                (0x42, true),
                (0x42, false),
                (160, false),
                (32, true),
                (32, false),
                (0x43, true),
                (0x43, false),
            ];
            let run = |gap: Duration, rounds: usize| {
                let mut micros = Vec::with_capacity(rounds * typing.len());
                for _ in 0..rounds {
                    for (vk, down) in typing {
                        if !gap.is_zero() {
                            std::thread::sleep(gap);
                        }
                        let message = if down { WM_KEYDOWN } else { WM_KEYUP };
                        let started = Instant::now();
                        std::hint::black_box(handle(vk, 0, message));
                        micros.push(started.elapsed().as_secs_f64() * 1e6);
                    }
                }
                micros
            };
            run(Duration::ZERO, 100);
            percentiles("hot loop", run(Duration::ZERO, 2000));
            percentiles(
                "after 30ms idle (typing)",
                run(Duration::from_millis(30), 40),
            );
            while received.try_recv().is_ok() {}
        }
    }
}
