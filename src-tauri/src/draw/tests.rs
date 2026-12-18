//! The Draw session controller at its seam: fake clock, fake recorder,
//! fake Shots, fake provider (transcripts are fed back as events), fake
//! clipboard, history and pill.
use super::*;
use crate::clip::Clip;
use std::time::Duration;

#[derive(Default)]
struct Fake {
    clock: Option<Instant>,
    mic_fails: bool,
    shot_fails: bool,
    recording: bool,
    /// Samples the fake microphone heard since the last cut.
    heard: Vec<i16>,
    /// Each Shot taken: its Point and the Marks drawn onto it.
    shots: Vec<(PointId, Vec<Mark>)>,
    /// Shots deleted from disk again.
    discarded: Vec<PathBuf>,
    transcribing: Vec<PointId>,
    /// The thumbnail stack as last shown.
    thumbnails: Vec<Thumbnail>,
    clipboard: Vec<String>,
    rows: Vec<DictationRecord>,
    pill: Vec<Pill>,
}

impl Fake {
    fn advance(&mut self, by: Duration) {
        self.clock = Some(self.now() + by);
    }
}

impl Ports for Fake {
    fn now(&self) -> Instant {
        self.clock.expect("clock set")
    }
    fn wall_clock(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }
    fn start_recording(&mut self) -> Result<(), String> {
        if self.mic_fails {
            return Err("No microphone available".into());
        }
        self.recording = true;
        Ok(())
    }
    fn cut_recording(&mut self) -> RecoveryAudio {
        assert!(self.recording, "cut a recording that is not running");
        Clip::new(std::mem::take(&mut self.heard)).into()
    }
    fn stop_recording(&mut self) -> RecoveryAudio {
        let clip = self.cut_recording();
        self.recording = false;
        clip
    }
    fn discard_recording(&mut self) {
        self.recording = false;
    }
    fn take_shot(&mut self, point: PointId, marks: &[Mark]) -> Result<PathBuf, String> {
        if self.shot_fails {
            return Err("BitBlt failed".into());
        }
        self.shots.push((point, marks.to_vec()));
        Ok(shot(point))
    }
    fn discard_shot(&mut self, shot: &Path) {
        self.discarded.push(shot.into());
    }
    fn transcribe(&mut self, point: PointId, _clip: Arc<RecoveryAudio>) {
        self.transcribing.push(point);
    }
    fn thumbnails(&mut self, thumbnails: Vec<Thumbnail>) {
        self.thumbnails = thumbnails;
    }
    fn copy_text(&mut self, text: &str) -> Result<(), String> {
        self.clipboard.push(text.into());
        Ok(())
    }
    fn record(&mut self, record: DictationRecord) {
        self.rows.push(record);
    }
    fn pill(&mut self, pill: Pill) {
        self.pill.push(pill);
    }
}

fn shot(point: PointId) -> PathBuf {
    PathBuf::from(format!(r"C:\draw\session\{point}.png"))
}

/// `seconds` of speech, as the fake microphone hears it.
fn speech(seconds: usize) -> Vec<i16> {
    vec![900; seconds * 16_000]
}

/// A session started, with `seconds` of speech heard so far.
fn session(seconds: usize) -> Controller<Fake> {
    let fake = Fake {
        clock: Some(Instant::now()),
        heard: speech(seconds),
        ..Fake::default()
    };
    let mut controller = Controller::new(fake, "parakeet", Some("parakeet-tdt-0.6b-v3".into()));
    controller.on_event(DrawEvent::Start);
    controller
}

fn mark() -> Mark {
    Mark {
        monitor: MonitorId { x: -1920, y: 0 },
        path: vec![Pixel { x: 10, y: 20 }, Pixel { x: 40, y: 22 }],
    }
}

fn arrived(point: PointId, text: &str) -> DrawEvent {
    DrawEvent::PointTranscriptArrived {
        point,
        text: text.into(),
    }
}

#[test]
fn each_next_makes_a_point_and_finish_copies_them_in_order_with_their_shots() {
    let mut controller = session(2);
    assert!(controller.ports.recording);
    controller.on_event(DrawEvent::MarkAdded(mark()));
    controller.on_event(DrawEvent::Next);
    // The second Point has no Mark: a plain Shot, and only its own words.
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::Next);
    assert_eq!(controller.ports.shots, [(1, vec![mark()]), (2, Vec::new())]);
    assert_eq!(controller.ports.transcribing, [1, 2]);
    assert!(controller.ports.recording);
    // The open Point: finish does the implicit Next.
    controller.ports.heard = speech(1);
    controller.ports.advance(Duration::from_secs(2));
    controller.on_event(DrawEvent::Finish);
    assert!(!controller.ports.recording);
    assert_eq!(controller.ports.shots.len(), 3);
    assert_eq!(controller.ports.transcribing, [1, 2, 3]);
    assert!(controller.ports.clipboard.is_empty());

    // Transcripts arrive in any order; the Points keep theirs.
    controller.ports.advance(Duration::from_millis(400));
    controller.on_event(arrived(3, "and this one"));
    controller.on_event(arrived(1, " this number is wrong "));
    assert!(!controller.is_over());
    controller.on_event(arrived(2, "move this card"));
    assert!(controller.is_over());
    let text = [
        r"[Shot 1: C:\draw\session\1.png] this number is wrong",
        r"[Shot 2: C:\draw\session\2.png] move this card",
        r"[Shot 3: C:\draw\session\3.png] and this one",
    ]
    .join("\r\n");
    assert_eq!(controller.ports.clipboard, std::slice::from_ref(&text));
    assert_eq!(
        controller.ports.pill,
        [
            Pill::Recording,
            Pill::Points(1),
            Pill::Points(2),
            Pill::Transcribing,
            Pill::Copied {
                shots: 3,
                failed: None
            }
        ]
    );
    let [row] = &controller.ports.rows[..] else {
        panic!("one history row: {:?}", controller.ports.rows.len())
    };
    assert_eq!(row.kind, "draw");
    assert_eq!(row.text, text);
    assert_eq!((row.audio_ms, row.shots), (4_000, Some(3)));
    assert_eq!((row.provider_returned, row.pasted), (Some(400), Some(400)));
    assert_eq!(row.model.as_deref(), Some("parakeet-tdt-0.6b-v3"));
    assert_eq!(row.error, None);
}

#[test]
fn finish_right_after_next_takes_no_extra_shot() {
    let mut controller = session(1);
    controller.on_event(DrawEvent::Next);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(arrived(1, "the header overlaps"));
    assert_eq!(controller.ports.shots.len(), 1);
    assert_eq!(
        controller.ports.clipboard,
        [r"[Shot 1: C:\draw\session\1.png] the header overlaps"]
    );
    // A Mark left open is a pending Point even with nothing said.
    let mut controller = session(1);
    controller.on_event(DrawEvent::Next);
    controller.on_event(DrawEvent::MarkAdded(mark()));
    controller.on_event(DrawEvent::Finish);
    assert_eq!(controller.ports.shots[1], (2, vec![mark()]));
    // Noise after the last Next (the hotkey's own keys) that the engine
    // finds no words in makes no Point, and its Shot leaves the disk.
    let mut controller = session(1);
    controller.on_event(DrawEvent::Next);
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(arrived(1, "the header overlaps"));
    controller.on_event(arrived(2, " "));
    assert_eq!(
        controller.ports.clipboard,
        [r"[Shot 1: C:\draw\session\1.png] the header overlaps"]
    );
    assert_eq!(controller.ports.discarded, [shot(2)]);
    assert_eq!(
        controller.ports.pill.last(),
        Some(&Pill::Copied {
            shots: 1,
            failed: None
        })
    );
    // So a session of noise alone copies nothing.
    let mut controller = session(1);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(arrived(1, ""));
    assert!(controller.ports.clipboard.is_empty() && controller.ports.rows.is_empty());
    assert_eq!(controller.ports.pill.last(), Some(&Pill::NothingToCopy));
    assert_eq!(controller.ports.discarded, [shot(1)]);
}

#[test]
fn a_failed_transcription_keeps_its_shot_and_the_card_says_what_failed() {
    let mut controller = session(1);
    controller.on_event(DrawEvent::Next);
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::CapReached);
    // The hotkey pressed as the cap hits finishes nothing twice.
    controller.on_event(DrawEvent::Finish);
    assert_eq!(controller.ports.transcribing, [1, 2]);
    controller.on_event(DrawEvent::PointTranscriptFailed {
        point: 1,
        error: "xAI timed out".into(),
    });
    controller.on_event(arrived(2, "this works"));
    assert_eq!(
        controller.ports.clipboard,
        [[
            r"[Shot 1: C:\draw\session\1.png] (transcription failed)",
            r"[Shot 2: C:\draw\session\2.png] this works",
        ]
        .join("\r\n")]
    );
    assert_eq!(
        controller.ports.pill.last(),
        Some(&Pill::Copied {
            shots: 2,
            failed: Some("Shot 1: xAI timed out".into())
        })
    );
    assert_eq!(
        controller.ports.rows[0].error.as_deref(),
        Some("Shot 1: xAI timed out")
    );
}

#[test]
fn a_failed_shot_keeps_the_words() {
    let mut controller = session(1);
    controller.ports.shot_fails = true;
    controller.on_event(DrawEvent::Next);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(arrived(1, "the words survive"));
    assert_eq!(controller.ports.clipboard, ["the words survive"]);
    assert_eq!(
        controller.ports.pill.last(),
        Some(&Pill::Copied {
            shots: 0,
            failed: Some("Point 1: no Shot (BitBlt failed)".into())
        })
    );
    // Neither Shot nor words: nothing to copy, the cross, a row with both.
    let mut controller = session(1);
    controller.ports.shot_fails = true;
    controller.on_event(DrawEvent::Finish);
    controller.on_event(DrawEvent::PointTranscriptFailed {
        point: 1,
        error: "xAI timed out".into(),
    });
    assert!(controller.ports.clipboard.is_empty());
    assert_eq!(controller.ports.pill.last(), Some(&Pill::Failed));
    assert_eq!(
        controller.ports.rows[0].error.as_deref(),
        Some("Point 1: no Shot (BitBlt failed); Point 1: xAI timed out")
    );
}

fn thumbnail(point: PointId, number: usize) -> Thumbnail {
    Thumbnail {
        point,
        number,
        shot: shot(point),
    }
}

#[test]
fn a_deleted_point_leaves_the_output_and_the_rest_renumber() {
    let mut controller = session(1);
    controller.on_event(DrawEvent::Next);
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::Next);
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::Next);
    assert_eq!(
        controller.ports.thumbnails,
        [thumbnail(1, 1), thumbnail(2, 2), thumbnail(3, 3)]
    );
    controller.on_event(arrived(1, "keep this"));

    // ✕ on Shot 2: its Shot leaves the disk, Shot 3 becomes Shot 2.
    controller.on_event(DrawEvent::PointDeleted(2));
    assert_eq!(controller.ports.discarded, [shot(2)]);
    assert_eq!(
        controller.ports.thumbnails,
        [thumbnail(1, 1), thumbnail(3, 2)]
    );
    assert_eq!(controller.ports.pill.last(), Some(&Pill::Points(2)));
    // Its late transcript finds nothing, a second ✕ does nothing, and the
    // next Point takes a new id.
    controller.on_event(arrived(2, "drop this"));
    controller.on_event(DrawEvent::PointDeleted(2));
    controller.ports.heard = speech(1);
    controller.on_event(DrawEvent::Next);
    assert_eq!(controller.ports.discarded, [shot(2)]);
    assert_eq!(
        controller.ports.thumbnails,
        [thumbnail(1, 1), thumbnail(3, 2), thumbnail(4, 3)]
    );

    // Finishing hides the stack.
    controller.on_event(DrawEvent::Finish);
    assert!(controller.ports.thumbnails.is_empty());
    controller.on_event(arrived(3, "and this"));
    controller.on_event(arrived(4, "last one"));
    assert_eq!(
        controller.ports.clipboard,
        [[
            r"[Shot 1: C:\draw\session\1.png] keep this",
            r"[Shot 2: C:\draw\session\3.png] and this",
            r"[Shot 3: C:\draw\session\4.png] last one",
        ]
        .join("\r\n")]
    );
    assert_eq!(controller.ports.rows[0].shots, Some(3));
}

#[test]
fn cancel_copies_nothing_and_discards_the_recording() {
    let mut controller = session(2);
    controller.on_event(DrawEvent::Next);
    controller.on_event(DrawEvent::Cancel);
    assert!(controller.is_over());
    assert!(!controller.ports.recording);
    assert_eq!(
        controller.ports.pill,
        [Pill::Recording, Pill::Points(1), Pill::Hidden]
    );
    // Cancelled while transcribing: the late transcript is dropped.
    let mut controller = session(2);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(DrawEvent::Cancel);
    controller.on_event(arrived(1, "too late"));
    assert!(controller.ports.clipboard.is_empty() && controller.ports.rows.is_empty());
}

#[test]
fn an_empty_session_copies_nothing_and_says_so() {
    // Nothing recorded at all: no Shot, no request.
    let mut controller = session(0);
    controller.on_event(DrawEvent::Finish);
    assert!(controller.ports.transcribing.is_empty() && controller.ports.shots.is_empty());
    assert!(controller.ports.clipboard.is_empty() && controller.ports.rows.is_empty());
    assert_eq!(controller.ports.pill.last(), Some(&Pill::NothingToCopy));
    // A microphone that does not start ends the session with its error.
    let fake = Fake {
        clock: Some(Instant::now()),
        mic_fails: true,
        ..Fake::default()
    };
    let mut controller = Controller::new(fake, "openai", None);
    controller.on_event(DrawEvent::Start);
    assert!(controller.is_over());
    assert_eq!(controller.ports.pill, [Pill::Failed]);
    assert_eq!(
        controller.ports.rows[0].error.as_deref(),
        Some("No microphone available")
    );
}
