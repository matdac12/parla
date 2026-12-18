//! Draw mode (PARLA-113): talk while marking the screen, then the Draw
//! hotkey again puts the session's Points on the clipboard, raw, with no LLM
//! (ADR 0001). The Draw session controller here is driven by `DrawEvent`s
//! only, through `Ports`, so it runs in tests without real input, capture or
//! engines; `session` wires it to the hotkey, recorder, provider and pill.
//!
//! Each event has its own handler, so the next pieces plug in apart: Next
//! makes a Point with its Shot (`on_next`, `add_point`), the drawing overlay
//! sends `MarkAdded` and `Next`, the thumbnail stack sends `PointDeleted`.

mod session;
#[cfg(test)]
mod tests;

pub use session::{on_hotkey, send};

use crate::{
    recorder::RecoveryAudio,
    timing::{self, DictationRecord},
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Instant, SystemTime},
};

/// A Point's id: 1, 2, ... in the order Next made them, never reused, so a
/// deleted Point's late transcript finds nothing. Not its Shot marker's
/// number, which counts the Points still there.
pub type PointId = u32;

/// One pixel of a Mark, in the Shot's image pixels: physical pixels from the
/// top left of the Mark's monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pixel {
    pub x: i32,
    pub y: i32,
}

/// Which monitor a Mark is on: its top left on the virtual screen, in
/// physical pixels, as Windows places it for the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct MonitorId {
    pub x: i32,
    pub y: i32,
}

/// One freehand Mark: Shift + left press to release, on one monitor.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mark {
    pub monitor: MonitorId,
    pub points: Vec<Pixel>,
}

/// Everything that moves a Draw session along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrawEvent {
    /// The Draw hotkey with no session running.
    Start,
    /// The drawing overlay finished a Mark.
    #[allow(dead_code, reason = "sent by the drawing overlay, still to come")]
    MarkAdded(Mark),
    /// Shift + right click, or the Pill's Next: closes the current Point.
    Next,
    /// A thumbnail's ✕.
    #[allow(dead_code, reason = "sent by the thumbnail stack, still to come")]
    PointDeleted(PointId),
    /// The Draw hotkey during the session.
    Finish,
    /// The Pill's ✕: nothing is copied.
    Cancel,
    /// The session reached `flow::HOLD_CAP`: it finishes as with the hotkey.
    CapReached,
    PointTranscriptArrived {
        point: PointId,
        text: String,
    },
    PointTranscriptFailed {
        point: PointId,
        error: String,
    },
}

/// What a Point's words are so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transcript {
    Pending,
    Text(String),
    Failed(String),
}

/// One piece of feedback: a Shot plus the words said since the previous Next.
pub struct Point {
    pub id: PointId,
    /// The Shot's PNG in the draw folder. None until Next takes Shots.
    pub shot: Option<PathBuf>,
    /// The audio since the previous Next, kept while its transcript is out.
    pub clip: Arc<RecoveryAudio>,
    pub transcript: Transcript,
}

/// What the red Pill shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    /// Elapsed time, Next and ✕.
    Recording,
    Transcribing,
    /// "Copied" for about 2 s.
    Copied {
        shots: usize,
    },
    NothingToCopy,
    /// The cross; the history row says what failed.
    Failed,
    Hidden,
}

/// The controller's way out to the desktop; `session::AppPorts` is the real
/// one.
pub trait Ports {
    fn now(&self) -> Instant;
    fn wall_clock(&self) -> SystemTime;
    /// Starts the session's one recorder run.
    fn start_recording(&mut self) -> Result<(), String>;
    /// Ends the recorder run: the audio since the last cut.
    fn stop_recording(&mut self) -> RecoveryAudio;
    fn discard_recording(&mut self);
    /// Transcribes one Point's clip with the dictation engine. The answer
    /// comes back as `PointTranscriptArrived` or `PointTranscriptFailed`.
    fn transcribe(&mut self, point: PointId, clip: Arc<RecoveryAudio>);
    /// Writes the clipboard once; nothing is pasted or restored.
    fn copy_text(&mut self, text: &str) -> Result<(), String>;
    fn record(&mut self, record: DictationRecord);
    fn pill(&mut self, pill: Pill);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Recording,
    /// Finished: waiting for the last transcripts.
    Finishing,
    Over,
}

/// The Draw session controller: one per session.
pub struct Controller<P> {
    ports: P,
    phase: Phase,
    provider_id: String,
    model: Option<String>,
    started_at: SystemTime,
    /// The finish (hotkey or cap): the history row's key-up.
    finished: Option<Instant>,
    audio_ready: Option<u64>,
    /// Marks since the last Next, for its Shot.
    marks: Vec<Mark>,
    points: Vec<Point>,
    last_id: PointId,
}

impl<P: Ports> Controller<P> {
    /// `provider_id` and `model` are the dictation engine's, for history.
    pub fn new(ports: P, provider_id: &str, model: Option<String>) -> Self {
        let started_at = ports.wall_clock();
        Self {
            ports,
            phase: Phase::Idle,
            provider_id: provider_id.into(),
            model,
            started_at,
            finished: None,
            audio_ready: None,
            marks: Vec::new(),
            points: Vec::new(),
            last_id: 0,
        }
    }

    /// The session has ended: copied, failed, empty or cancelled.
    pub fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }

    pub fn on_event(&mut self, event: DrawEvent) {
        match event {
            DrawEvent::Start => self.on_start(),
            DrawEvent::MarkAdded(mark) => self.on_mark_added(mark),
            DrawEvent::Next => self.on_next(),
            DrawEvent::PointDeleted(point) => self.on_point_deleted(point),
            DrawEvent::Finish => self.on_finish(),
            DrawEvent::Cancel => self.on_cancel(),
            DrawEvent::CapReached => self.on_cap_reached(),
            DrawEvent::PointTranscriptArrived { point, text } => {
                self.on_point_transcript(point, Transcript::Text(text))
            }
            DrawEvent::PointTranscriptFailed { point, error } => {
                self.on_point_transcript(point, Transcript::Failed(error))
            }
        }
    }

    fn on_start(&mut self) {
        if self.phase != Phase::Idle {
            return;
        }
        self.started_at = self.ports.wall_clock();
        match self.ports.start_recording() {
            Ok(()) => {
                self.phase = Phase::Recording;
                self.ports.pill(Pill::Recording);
            }
            Err(error) => {
                self.phase = Phase::Over;
                let mut record = self.record();
                record.error = Some(error);
                self.ports.record(record);
                self.ports.pill(Pill::Failed);
            }
        }
    }

    fn on_mark_added(&mut self, mark: Mark) {
        if self.phase == Phase::Recording {
            self.marks.push(mark);
        }
    }

    /// Not yet: Next will take the Shot (with `marks`), cut the recording
    /// there and `add_point`.
    fn on_next(&mut self) {}

    /// Not yet: the thumbnail stack's ✕ will drop the Point and its Shot.
    fn on_point_deleted(&mut self, _point: PointId) {}

    /// Closes the open Point with the rest of the recording (the implicit
    /// Next), then waits for the transcripts.
    fn on_finish(&mut self) {
        if self.phase != Phase::Recording {
            return;
        }
        let finished = self.ports.now();
        let clip = self.ports.stop_recording();
        self.finished = Some(finished);
        self.audio_ready = Some(timing::offset_ms(finished, self.ports.now()));
        self.add_point(clip, None);
        self.phase = Phase::Finishing;
        self.ports.pill(Pill::Transcribing);
        self.complete_when_transcribed();
    }

    fn on_cancel(&mut self) {
        if self.phase == Phase::Recording {
            self.ports.discard_recording();
        }
        if self.phase != Phase::Over {
            self.phase = Phase::Over;
            self.ports.pill(Pill::Hidden);
        }
    }

    fn on_cap_reached(&mut self) {
        self.on_finish();
    }

    fn on_point_transcript(&mut self, point: PointId, transcript: Transcript) {
        if let Some(point) = self
            .points
            .iter_mut()
            .find(|candidate| candidate.id == point && candidate.transcript == Transcript::Pending)
        {
            point.transcript = transcript;
        }
        self.complete_when_transcribed();
    }

    /// A new Point at the end, sent for transcription unless it has no audio.
    fn add_point(&mut self, clip: RecoveryAudio, shot: Option<PathBuf>) {
        self.last_id += 1;
        let id = self.last_id;
        let clip = Arc::new(clip);
        let transcript = if clip.is_empty() {
            Transcript::Text(String::new())
        } else {
            self.ports.transcribe(id, clip.clone());
            Transcript::Pending
        };
        self.points.push(Point {
            id,
            shot,
            clip,
            transcript,
        });
    }

    /// Once finished and every transcript is in: copy, record, settle the Pill.
    fn complete_when_transcribed(&mut self) {
        if self.phase != Phase::Finishing
            || self
                .points
                .iter()
                .any(|point| point.transcript == Transcript::Pending)
        {
            return;
        }
        self.phase = Phase::Over;
        let text = clipboard_text(&self.points);
        let mut record = self.record();
        record.provider_returned = self.offset_now();
        record.text = text.clone();
        let failures: Vec<&str> = self
            .points
            .iter()
            .filter_map(|point| match &point.transcript {
                Transcript::Failed(error) => Some(error.as_str()),
                _ => None,
            })
            .collect();
        record.error = (!failures.is_empty()).then(|| failures.join("; "));
        if text.is_empty() {
            // An empty session leaves no row, like a silent dictation.
            if record.error.is_some() {
                self.ports.record(record);
                self.ports.pill(Pill::Failed);
            } else {
                self.ports.pill(Pill::NothingToCopy);
            }
            return;
        }
        let pill = match self.ports.copy_text(&text) {
            Ok(()) => {
                record.pasted = self.offset_now();
                Pill::Copied {
                    shots: record.shots.unwrap_or(0) as usize,
                }
            }
            Err(error) => {
                let error = format!("Copy failed: {error}");
                record.error = Some(match record.error {
                    Some(failures) => format!("{failures}; {error}"),
                    None => error,
                });
                Pill::Failed
            }
        };
        self.ports.record(record);
        self.ports.pill(pill);
    }

    /// Milliseconds since the finish, like a dictation's stage offsets.
    fn offset_now(&self) -> Option<u64> {
        let finished = self.finished?;
        Some(timing::offset_ms(finished, self.ports.now()))
    }

    /// The session's history row: a Draw kind, never counted as a dictation.
    fn record(&self) -> DictationRecord {
        let mut record = DictationRecord::new(self.started_at, &self.provider_id);
        record.kind = timing::DRAW_KIND.into();
        record.model = self.model.clone();
        record.audio_ready = self.audio_ready;
        record.audio_ms = self
            .points
            .iter()
            .map(|point| point.clip.duration().as_millis() as u64)
            .sum();
        record.shots = Some(self.points.iter().filter(|p| p.shot.is_some()).count() as u64);
        record
    }
}

/// What finishing copies: each Point's words, in order, one per line.
fn clipboard_text(points: &[Point]) -> String {
    points
        .iter()
        .filter_map(|point| match &point.transcript {
            Transcript::Text(text) if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
