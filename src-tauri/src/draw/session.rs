//! One Draw session at a time, on its own thread: the controller with the
//! real ports (recorder, dictation provider, clipboard, history, red Pill).
//! The session takes the dictation gate, so no dictation, command run or
//! retry overlaps it, and while it runs the keyboard hook hears only the
//! Draw hotkey. It never arms Esc: Esc always reaches the focused app.
use super::{Controller, DrawEvent, Pill, PointId, Ports};
use crate::{
    log::log_error,
    overlay::{Ending, Overlay},
    provider::{registry, Availability},
    recorder::{Recorder, RecoveryAudio},
    settings::{Settings, SharedSettings},
    timing::DictationRecord,
};
use std::{
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tauri::{AppHandle, Manager};

/// How long a Draw hotkey waits for the dictation gate: Ctrl+Alt+D first
/// starts a dictation hold, which D cancels, and that run must wind down.
const ADMIT_WAIT: Duration = Duration::from_secs(2);

/// The running session's events, with a number so a session that ended only
/// clears its own.
static CURRENT: Mutex<Option<(u64, mpsc::Sender<DrawEvent>)>> = Mutex::new(None);

fn current() -> std::sync::MutexGuard<'static, Option<(u64, mpsc::Sender<DrawEvent>)>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The Draw hotkey: finishes the running session, or starts one.
pub fn on_hotkey(app: &AppHandle) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut current = current();
    if let Some((_, events)) = current.as_ref() {
        if events.send(DrawEvent::Finish).is_ok() {
            return;
        }
    }
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (events, receiver) = mpsc::channel();
    let _ = events.send(DrawEvent::Start);
    *current = Some((number, events.clone()));
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("parla-draw".into())
        .spawn(move || {
            run(&app, events, receiver);
            end(number);
        });
    if let Err(error) = spawned {
        *current = None;
        log_error!("Cannot start a Draw session: {error}");
    }
}

/// An event for the running session (the Pill's Next and ✕). False when
/// none runs.
pub fn send(event: DrawEvent) -> bool {
    current()
        .as_ref()
        .is_some_and(|(_, events)| events.send(event).is_ok())
}

fn end(number: u64) {
    let mut current = current();
    if current
        .as_ref()
        .is_some_and(|(running, _)| *running == number)
    {
        *current = None;
    }
}

fn run(app: &AppHandle, events: mpsc::Sender<DrawEvent>, receiver: mpsc::Receiver<DrawEvent>) {
    let gate = app.state::<crate::flow::DictationState>();
    let deadline = Instant::now() + ADMIT_WAIT;
    let _guard = loop {
        if let Some(guard) = gate.try_begin() {
            break guard;
        }
        if Instant::now() >= deadline {
            log_error!("Draw session not started: a dictation is still running");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let settings = app
        .state::<SharedSettings>()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let hotkey = app.try_state::<crate::hotkey::Hotkey>();
    if let Some(hotkey) = &hotkey {
        hotkey.set_draw_active(true);
    }
    let provider_id = settings.active_provider.clone();
    let model = crate::flow::batch_model(&provider_id, &settings);
    let ports = AppPorts {
        app: app.clone(),
        settings,
        events,
        recorder: None,
        overlay: None,
    };
    let mut controller = Controller::new(ports, &provider_id, model);
    let mut cap = Some(Instant::now() + crate::flow::HOLD_CAP);
    while !controller.is_over() {
        let event = match cap {
            Some(at) => match receiver.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(event) => event,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    cap = None;
                    DrawEvent::CapReached
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match receiver.recv() {
                Ok(event) => event,
                Err(_) => break,
            },
        };
        controller.on_event(event);
    }
    if let Some(hotkey) = &hotkey {
        hotkey.set_draw_active(false);
    }
}

/// The controller's real ports.
struct AppPorts {
    app: AppHandle,
    settings: Settings,
    /// Transcripts come back on the session's own channel.
    events: mpsc::Sender<DrawEvent>,
    recorder: Option<Arc<Recorder>>,
    overlay: Option<Overlay>,
}

impl Ports for AppPorts {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall_clock(&self) -> SystemTime {
        SystemTime::now()
    }

    fn start_recording(&mut self) -> Result<(), String> {
        let recorder = crate::recorder::recorder().ok_or("No microphone available")?;
        recorder
            .start()
            .map_err(|error| format!("Recording failed: {error}"))?;
        self.recorder = Some(recorder);
        // After the mic started, so it never delays the first syllable.
        if self.settings.active_provider == crate::models::ID {
            crate::provider::parakeet::wake_in_background(&self.settings);
        }
        Ok(())
    }

    fn stop_recording(&mut self) -> RecoveryAudio {
        match self.recorder.take() {
            Some(recorder) => recorder.stop_raw(),
            None => crate::clip::Clip::new(Vec::new()).into(),
        }
    }

    fn discard_recording(&mut self) {
        drop(self.stop_recording());
    }

    fn transcribe(&mut self, point: PointId, clip: Arc<RecoveryAudio>) {
        let events = self.events.clone();
        let settings = self.settings.clone();
        let spawned = std::thread::Builder::new()
            .name("parla-draw-transcribe".into())
            .spawn(move || {
                let _ = events.send(match transcribe(&clip, &settings) {
                    Ok(text) => DrawEvent::PointTranscriptArrived { point, text },
                    Err(error) => DrawEvent::PointTranscriptFailed { point, error },
                });
            });
        if let Err(error) = spawned {
            let _ = self.events.send(DrawEvent::PointTranscriptFailed {
                point,
                error: format!("Cannot start the transcription: {error}"),
            });
        }
    }

    fn copy_text(&mut self, text: &str) -> Result<(), String> {
        crate::inserter::copy_text(text)
    }

    fn record(&mut self, record: DictationRecord) {
        crate::timing::record(&self.app, record);
    }

    fn pill(&mut self, pill: Pill) {
        match pill {
            Pill::Recording => self.overlay = Some(crate::overlay::begin_draw(&self.app)),
            Pill::Transcribing => {
                if let Some(overlay) = &self.overlay {
                    overlay.processing();
                }
            }
            Pill::Copied { shots } => {
                let label = match shots {
                    0 => "Copied".to_owned(),
                    1 => "Copied, 1 Shot".to_owned(),
                    shots => format!("Copied, {shots} Shots"),
                };
                self.settle(|overlay| overlay.finish_draw(&label));
            }
            Pill::NothingToCopy => self.settle(|overlay| overlay.finish_draw("Nothing to copy")),
            Pill::Failed => self.settle(|overlay| overlay.finish(Ending::Failed { retry: false })),
            // Dropping the Pill unfinished hides it.
            Pill::Hidden => self.overlay = None,
        }
    }
}

impl AppPorts {
    /// The session's last Pill; a session that never showed one (the mic
    /// failed) shows it now.
    fn settle(&mut self, finish: impl FnOnce(Overlay)) {
        let overlay = self.overlay.take().unwrap_or_else(|| {
            let overlay = crate::overlay::begin_processing(&self.app);
            crate::overlay::set_mode(&self.app, crate::overlay::PillMode::Draw);
            overlay
        });
        finish(overlay);
    }
}

/// One Point's words with the dictation engine, batch. Silence costs no
/// request.
fn transcribe(clip: &RecoveryAudio, settings: &Settings) -> Result<String, String> {
    if !clip.has_speech() {
        return Ok(String::new());
    }
    let provider = registry::get(&settings.active_provider)
        .ok_or_else(|| format!("Unknown provider: {}", settings.active_provider))?;
    if let Availability::Unavailable(reason) = provider.availability(settings) {
        return Err(reason);
    }
    provider
        .transcribe(clip.clip(), settings)
        .map_err(|error| error.to_string())
}
