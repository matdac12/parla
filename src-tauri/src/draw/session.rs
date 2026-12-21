//! One Draw session at a time, on its own thread: the controller with the
//! real ports (recorder, Shots, dictation provider, clipboard, history, red
//! Pill).
//! The session takes the dictation gate, so no dictation, command run or
//! retry overlaps it, and while it runs the keyboard hook hears only the
//! Draw hotkey. It never arms Esc: Esc always reaches the focused app.
use super::{Controller, DrawEvent, Mark, Pill, PointId, Ports};
use crate::{
    log::log_error,
    overlay::{Ending, Overlay, PillMode},
    provider::Availability,
    recorder::{Recorder, RecoveryAudio},
    settings::{Settings, SharedSettings},
    timing::DictationRecord,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant, SystemTime},
};
use tauri::{AppHandle, Manager};

/// How long a Draw hotkey waits for the dictation gate, so a dictation that
/// is just pasting or a stray hold winding down does not refuse it.
const ADMIT_WAIT: Duration = Duration::from_secs(2);

/// The running session's events, with a number so a session that ended only
/// clears its own.
static CURRENT: Mutex<Option<(u64, mpsc::Sender<DrawEvent>)>> = Mutex::new(None);

fn current() -> MutexGuard<'static, Option<(u64, mpsc::Sender<DrawEvent>)>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The Draw hotkey: finishes the running session, or starts one.
pub fn on_hotkey(app: &AppHandle) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut current = current();
    if let Some((_, events)) = current.as_ref() {
        if events.send(DrawEvent::Finish).is_ok() {
            return;
        }
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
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

/// An event for the running session (the Pill's Next and ✕), if one runs.
pub fn send(event: DrawEvent) {
    if let Some((_, events)) = current().as_ref() {
        let _ = events.send(event);
    }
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
            // A toast, not the Pill: a locked dictation's Pill stays live.
            crate::failure::show_toast(app, "Parla", "Busy, try again");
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
        drawing: None,
        thumbnails: None,
        session_folder: None,
        copier: None,
    };
    let mut controller = Controller::new(ports, &provider_id, model);
    // Once the cap has fired, wait without a limit (Duration::MAX is a plain recv).
    let mut cap = Some(Instant::now() + crate::flow::HOLD_CAP);
    while !controller.is_over() {
        let limit = cap.map_or(Duration::MAX, |at| {
            at.saturating_duration_since(Instant::now())
        });
        let event = match receiver.recv_timeout(limit) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                cap = None;
                DrawEvent::CapReached
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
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
    /// The drawing overlay and its mouse hook, only while the Pill records.
    drawing: Option<super::drawing_overlay::DrawingOverlay>,
    /// The thumbnail stack, while it has a Shot to show.
    thumbnails: Option<super::thumbnails::ThumbnailStack>,
    /// The session's folder for its Shots, made at the first one.
    session_folder: Option<PathBuf>,
    /// Sends the Shots to `shot_copy_host`, started with that folder.
    copier: Option<super::remote::Copier>,
}

impl Drop for AppPorts {
    /// The session is over: the Pill shows up in screenshots again, and
    /// Shots past their three days go.
    fn drop(&mut self) {
        crate::overlay::exclude_from_capture(&self.app, false);
        super::clean_old_sessions(&self.app);
    }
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

    fn cut_recording(&mut self) -> RecoveryAudio {
        match &self.recorder {
            Some(recorder) => recorder.cut_raw(),
            None => crate::clip::Clip::new(Vec::new()).into(),
        }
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

    fn take_shot(&mut self, point: PointId, marks: &[Mark]) -> Result<PathBuf, String> {
        let dir = match &self.session_folder {
            Some(dir) => dir,
            None => {
                let dir = super::shot::new_session_folder(&self.app)?;
                self.copier = super::remote::Copier::start(&self.settings.shot_copy_host);
                self.session_folder.insert(dir)
            }
        };
        let shot = super::shot::take(dir, point, marks)?;
        if let Some(copier) = &self.copier {
            copier.copy(&shot);
        }
        Ok(shot)
    }

    fn discard_shot(&mut self, shot: &Path) {
        if let Err(error) = std::fs::remove_file(shot) {
            log_error!("Cannot delete the Shot {}: {error}", shot.display());
        }
        if let Some(copier) = &self.copier {
            copier.delete(shot);
        }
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

    fn thumbnails(&mut self, thumbnails: Vec<super::Thumbnail>) {
        if thumbnails.is_empty() {
            self.thumbnails = None;
            return;
        }
        if self.thumbnails.is_none() {
            self.thumbnails = super::thumbnails::ThumbnailStack::show();
        }
        if let Some(stack) = &self.thumbnails {
            stack.update(thumbnails);
        }
    }

    fn copy_text(&mut self, text: &str) -> Result<(), String> {
        crate::inserter::copy_text(text)
    }

    fn record(&mut self, record: DictationRecord) {
        crate::timing::record(&self.app, record);
    }

    fn pill(&mut self, pill: Pill) {
        if !matches!(pill, Pill::Recording | Pill::Points(_)) {
            self.drawing = None;
            self.thumbnails = None;
        } else if self.drawing.is_none() {
            self.drawing = super::drawing_overlay::show();
        }
        match pill {
            Pill::Recording => self.overlay = Some(crate::overlay::begin_draw(&self.app)),
            Pill::Points(count) => {
                if let Some(overlay) = &self.overlay {
                    overlay.draw_points(count);
                }
            }
            Pill::Transcribing => {
                if let Some(overlay) = &self.overlay {
                    overlay.draw_processing();
                }
            }
            Pill::Copied { shots, failed } => {
                let label = match shots {
                    0 => "Copied".to_owned(),
                    1 => "Copied, 1 Shot".to_owned(),
                    shots => format!("Copied, {shots} Shots"),
                };
                self.settle(|overlay| match failed {
                    None => overlay.finish_draw(&label),
                    Some(failed) => {
                        overlay.finish(Ending::Card(crate::card::Card::draw_failed(label, failed)))
                    }
                });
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
        let overlay = self
            .overlay
            .take()
            .unwrap_or_else(|| crate::overlay::begin_processing(&self.app, PillMode::Draw));
        finish(overlay);
    }
}

/// One Point's words with the dictation engine, batch. Silence costs no
/// request.
fn transcribe(clip: &RecoveryAudio, settings: &Settings) -> Result<String, String> {
    if !clip.has_speech() {
        return Ok(String::new());
    }
    let provider = crate::flow::active_provider(settings).map_err(|error| error.to_string())?;
    if let Availability::Unavailable(reason) = provider.availability(settings) {
        return Err(reason);
    }
    provider
        .transcribe(clip.clip(), settings)
        .map_err(|error| error.to_string())
}
