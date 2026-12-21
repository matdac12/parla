//! Draw mode (PARLA-113): talk while marking the screen, then the Draw
//! hotkey again puts the session's Points on the clipboard, raw, with no LLM
//! (ADR 0001). The Draw session controller here is driven by `DrawEvent`s
//! only, through `Ports`, so it runs in tests without real input, capture or
//! engines; `session` wires it to the hotkey, recorder, provider and pill,
//! `shot` takes the Shots, `thumbnails` shows them, `remote` copies them to
//! another machine, and `last` copies the last session again from the tray.
//!
//! Each event has its own handler, so the next pieces plug in apart: Next
//! cuts the recording and makes a Point with its Shot (`on_next`), the
//! drawing overlay sends `MarkAdded` and `Next`, the thumbnail stack sends
//! `PointDeleted`.

pub(crate) mod drawing_overlay;
mod last;
mod remote;
mod session;
mod shot;
#[cfg(test)]
mod tests;
mod thumbnails;

pub use last::copy_again;
pub use session::{on_hotkey, send};
pub use shot::clean_old_sessions;

use crate::{
    recorder::RecoveryAudio,
    timing::{self, DictationRecord},
};
use std::{
    path::{Path, PathBuf},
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
    /// The pixels the pointer went through, in order.
    pub path: Vec<Pixel>,
}

/// Everything that moves a Draw session along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrawEvent {
    /// The Draw hotkey with no session running.
    Start,
    /// The drawing overlay finished a Mark.
    MarkAdded(Mark),
    /// Shift + right click, or the Pill's Next: closes the current Point.
    Next,
    /// A thumbnail's ✕.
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
    /// The Shot's PNG in the draw folder, or why it could not be taken.
    pub shot: Result<PathBuf, String>,
    /// The audio since the previous Next, kept while its transcript is out.
    pub clip: Arc<RecoveryAudio>,
    pub transcript: Transcript,
    /// The implicit Next's Point with no Mark: dropped at the end if its
    /// words come back empty.
    pub unless_silent: bool,
}

/// One Shot in the thumbnail stack: its Point and its Shot marker's number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub point: PointId,
    pub number: usize,
    pub shot: PathBuf,
}

/// What the red Pill shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pill {
    /// Elapsed time, Next and ✕.
    Recording,
    /// The Point count, after each Next.
    Points(usize),
    Transcribing,
    /// "Copied" for about 2 s, or with what failed in the Card.
    Copied {
        shots: usize,
        failed: Option<String>,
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
    /// The audio since the last cut (or the start); the run goes on.
    fn cut_recording(&mut self) -> RecoveryAudio;
    /// Ends the recorder run: the audio since the last cut.
    fn stop_recording(&mut self) -> RecoveryAudio;
    fn discard_recording(&mut self);
    /// Takes `point`'s Shot of the monitor under the cursor, with the
    /// `marks` on that monitor drawn in, and saves it: its PNG's path.
    fn take_shot(&mut self, point: PointId, marks: &[Mark]) -> Result<PathBuf, String>;
    /// Deletes a Shot of a Point that is dropped.
    fn discard_shot(&mut self, shot: &Path);
    /// Transcribes one Point's clip with the dictation engine. The answer
    /// comes back as `PointTranscriptArrived` or `PointTranscriptFailed`.
    fn transcribe(&mut self, point: PointId, clip: Arc<RecoveryAudio>);
    /// Shows the thumbnail stack with these Shots, oldest first; an empty
    /// list hides it. The stack also goes once the session stops recording.
    fn thumbnails(&mut self, thumbnails: Vec<Thumbnail>);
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
            DrawEvent::Finish | DrawEvent::CapReached => self.on_finish(),
            DrawEvent::Cancel => self.on_cancel(),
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

    /// Cuts the recording here and closes the Point with its Shot.
    fn on_next(&mut self) {
        if self.phase != Phase::Recording {
            return;
        }
        let clip = self.ports.cut_recording();
        self.add_point(clip, false);
        self.show_points();
    }

    /// A thumbnail's ✕: the Point leaves with its Shot and words, and the
    /// rest renumber. Its late transcript then finds nothing.
    fn on_point_deleted(&mut self, id: PointId) {
        if self.phase != Phase::Recording {
            return;
        }
        let Some(index) = self.points.iter().position(|point| point.id == id) else {
            return;
        };
        if let Ok(shot) = &self.points.remove(index).shot {
            self.ports.discard_shot(shot);
        }
        self.show_points();
    }

    /// The Points so far: the Pill's count and the thumbnail stack.
    fn show_points(&mut self) {
        let thumbnails = numbered(&self.points)
            .filter_map(|(point, shot)| {
                shot.map(|(number, path)| Thumbnail {
                    point: point.id,
                    number,
                    shot: path.into(),
                })
            })
            .collect();
        self.ports.thumbnails(thumbnails);
        self.ports.pill(Pill::Points(self.points.len()));
    }

    /// Closes the open Point, if anything is pending (a Mark or speech since
    /// the last Next), with the rest of the recording and a Shot: the
    /// implicit Next. Then waits for the transcripts.
    fn on_finish(&mut self) {
        if self.phase != Phase::Recording {
            return;
        }
        let finished = self.ports.now();
        let clip = self.ports.stop_recording();
        self.finished = Some(finished);
        self.audio_ready = Some(timing::offset_ms(finished, self.ports.now()));
        // Sound with no Mark may be only noise (the hotkey's own keys): its
        // Point stays only if the engine finds words in it.
        let marked = !self.marks.is_empty();
        if marked || clip.has_speech() {
            self.add_point(clip, !marked);
        }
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

    /// A new Point at the end: its clip goes out for transcription (unless
    /// it has no audio), then its Shot is taken with the open Marks while
    /// the words are on their way. An `unless_silent` Point is dropped if
    /// no words come back.
    fn add_point(&mut self, clip: RecoveryAudio, unless_silent: bool) {
        self.last_id += 1;
        let id = self.last_id;
        let clip = Arc::new(clip);
        let transcript = if clip.is_empty() {
            Transcript::Text(String::new())
        } else {
            self.ports.transcribe(id, clip.clone());
            Transcript::Pending
        };
        let marks = std::mem::take(&mut self.marks);
        let shot = self.ports.take_shot(id, &marks);
        self.points.push(Point {
            id,
            shot,
            clip,
            transcript,
            unless_silent,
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
        let ports = &mut self.ports;
        self.points.retain(|point| {
            let silent =
                matches!(&point.transcript, Transcript::Text(words) if words.trim().is_empty());
            let dropped = point.unless_silent && silent;
            if let (true, Ok(shot)) = (dropped, &point.shot) {
                ports.discard_shot(shot);
            }
            !dropped
        });
        let text = clipboard_text(&self.points);
        let mut record = self.record();
        record.provider_returned = self.offset_now();
        record.text = text.clone();
        // Named as the clipboard names them: by Shot marker, or by position
        // for a Point with no Shot.
        let mut errors: Vec<String> = numbered(&self.points)
            .enumerate()
            .flat_map(|(index, (point, shot))| {
                let position = index + 1;
                let shot_failed = point.shot.as_ref().err();
                let words_failed = match (&point.transcript, shot) {
                    (Transcript::Failed(error), Some((number, _))) => {
                        Some(format!("Shot {number}: {error}"))
                    }
                    (Transcript::Failed(error), None) => Some(format!("Point {position}: {error}")),
                    _ => None,
                };
                shot_failed
                    .map(|error| format!("Point {position}: no Shot ({error})"))
                    .into_iter()
                    .chain(words_failed)
            })
            .collect();
        let failed = |errors: &[String]| (!errors.is_empty()).then(|| errors.join("; "));
        let pill = if text.is_empty() {
            // An empty session leaves no row, like a silent dictation.
            if errors.is_empty() {
                self.ports.pill(Pill::NothingToCopy);
                return;
            }
            Pill::Failed
        } else {
            match self.ports.copy_text(&text) {
                Ok(()) => {
                    record.pasted = self.offset_now();
                    Pill::Copied {
                        shots: record.shots.unwrap_or(0) as usize,
                        failed: failed(&errors),
                    }
                }
                Err(error) => {
                    errors.push(format!("Copy failed: {error}"));
                    Pill::Failed
                }
            }
        };
        record.error = failed(&errors);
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
        record.shots = Some(self.points.iter().filter(|p| p.shot.is_ok()).count() as u64);
        record
    }
}

/// What finishing copies: one line per Point, in order, CRLF between them:
/// its Shot marker with the Shot's absolute path, then its words. A Point
/// whose Shot failed keeps only its words; one whose words failed keeps its
/// Shot.
fn clipboard_text(points: &[Point]) -> String {
    numbered(points)
        .filter_map(|(point, shot)| {
            let words = match &point.transcript {
                Transcript::Text(text) => text.trim(),
                Transcript::Failed(_) => "(transcription failed)",
                Transcript::Pending => "",
            };
            match shot {
                Some((number, path)) => {
                    let line = format!("[Shot {number}: {}] {words}", path.display());
                    Some(line.trim_end().to_owned())
                }
                None if matches!(point.transcript, Transcript::Text(_)) && !words.is_empty() => {
                    Some(words.to_owned())
                }
                None => None,
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// The Shot paths in a `clipboard_text`, read back from its markers; a Shot
/// is always `N.png` (`shot::take`).
fn shot_paths(text: &str) -> impl Iterator<Item = &Path> {
    text.lines().filter_map(|line| {
        let path = line.strip_prefix("[Shot ")?.split_once(": ")?.1;
        let end = path.find(".png]")? + ".png".len();
        Some(Path::new(&path[..end]))
    })
}

/// Each Point with its Shot's marker number and path: 1, 2, ... over the
/// Points whose Shot was taken, in order.
fn numbered(points: &[Point]) -> impl Iterator<Item = (&Point, Option<(usize, &Path)>)> {
    let mut shots = 0;
    points.iter().map(move |point| {
        let shot = point.shot.as_deref().ok().map(|path| {
            shots += 1;
            (shots, path)
        });
        (point, shot)
    })
}
