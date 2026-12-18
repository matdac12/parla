//! The Draw session controller at its seam: fake clock, fake recorder,
//! fake provider (transcripts are fed back as events), fake clipboard,
//! history and pill.
use super::*;
use crate::clip::Clip;
use std::time::Duration;

#[derive(Default)]
struct Fake {
    clock: Option<Instant>,
    mic_fails: bool,
    recording: bool,
    /// Samples the fake microphone hands back at stop.
    heard: Vec<i16>,
    transcribing: Vec<PointId>,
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
    fn stop_recording(&mut self) -> RecoveryAudio {
        assert!(self.recording, "stopped a recording that never started");
        self.recording = false;
        Clip::new(std::mem::take(&mut self.heard)).into()
    }
    fn discard_recording(&mut self) {
        self.recording = false;
    }
    fn transcribe(&mut self, point: PointId, _clip: Arc<RecoveryAudio>) {
        self.transcribing.push(point);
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

/// A session started, with `seconds` of speech heard so far.
fn session(seconds: usize) -> Controller<Fake> {
    let fake = Fake {
        clock: Some(Instant::now()),
        heard: vec![900; seconds * 16_000],
        ..Fake::default()
    };
    let mut controller = Controller::new(fake, "parakeet", Some("parakeet-tdt-0.6b-v3".into()));
    controller.on_event(DrawEvent::Start);
    controller
}

fn mark() -> Mark {
    Mark {
        monitor: MonitorId { x: -1920, y: 0 },
        points: vec![Pixel { x: 10, y: 20 }, Pixel { x: 40, y: 22 }],
    }
}

#[test]
fn the_draw_hotkey_again_copies_the_raw_transcript_and_records_a_draw_row() {
    let mut controller = session(2);
    assert!(controller.ports.recording);
    assert_eq!(controller.ports.pill, [Pill::Recording]);
    // Marks and the Pill's Next change nothing yet.
    controller.on_event(DrawEvent::MarkAdded(mark()));
    controller.on_event(DrawEvent::Next);
    controller.ports.advance(Duration::from_secs(2));
    controller.on_event(DrawEvent::Finish);
    assert!(!controller.ports.recording);
    assert_eq!(controller.ports.transcribing, [1]);
    assert_eq!(controller.ports.clipboard, Vec::<String>::new());
    assert!(!controller.is_over());

    controller.ports.advance(Duration::from_millis(400));
    controller.on_event(DrawEvent::PointTranscriptArrived {
        point: 1,
        text: " this number is wrong ".into(),
    });
    assert!(controller.is_over());
    assert_eq!(controller.ports.clipboard, ["this number is wrong"]);
    assert_eq!(
        controller.ports.pill,
        [
            Pill::Recording,
            Pill::Transcribing,
            Pill::Copied { shots: 0 }
        ]
    );
    let [row] = &controller.ports.rows[..] else {
        panic!("one history row: {:?}", controller.ports.rows.len())
    };
    assert_eq!(row.kind, "draw");
    assert_eq!(row.text, "this number is wrong");
    assert_eq!((row.audio_ms, row.shots), (2_000, Some(0)));
    assert_eq!((row.provider_returned, row.pasted), (Some(400), Some(400)));
    assert_eq!(row.model.as_deref(), Some("parakeet-tdt-0.6b-v3"));
    assert_eq!(row.error, None);
}

#[test]
fn cancel_copies_nothing_and_discards_the_recording() {
    let mut controller = session(2);
    controller.on_event(DrawEvent::Cancel);
    assert!(controller.is_over());
    assert!(!controller.ports.recording);
    assert_eq!(controller.ports.pill, [Pill::Recording, Pill::Hidden]);
    // Cancelled while transcribing: the late transcript is dropped.
    let mut controller = session(2);
    controller.on_event(DrawEvent::Finish);
    controller.on_event(DrawEvent::Cancel);
    controller.on_event(DrawEvent::PointTranscriptArrived {
        point: 1,
        text: "too late".into(),
    });
    assert!(controller.ports.clipboard.is_empty() && controller.ports.rows.is_empty());
}

#[test]
fn an_empty_session_copies_nothing_and_says_so() {
    // Nothing recorded at all: no request is made.
    let mut controller = session(0);
    controller.on_event(DrawEvent::Finish);
    assert!(controller.ports.transcribing.is_empty());
    // Silence: the engine finds no words.
    let mut silent = session(1);
    silent.on_event(DrawEvent::Finish);
    silent.on_event(DrawEvent::PointTranscriptArrived {
        point: 1,
        text: "  ".into(),
    });
    for fake in [&controller.ports, &silent.ports] {
        assert!(fake.clipboard.is_empty() && fake.rows.is_empty());
        assert_eq!(fake.pill.last(), Some(&Pill::NothingToCopy));
    }
}

#[test]
fn the_cap_finishes_like_the_hotkey_and_a_failure_is_recorded() {
    let mut controller = session(3);
    controller.on_event(DrawEvent::CapReached);
    // The hotkey pressed as the cap hits finishes nothing twice.
    controller.on_event(DrawEvent::Finish);
    assert_eq!(controller.ports.transcribing, [1]);
    controller.on_event(DrawEvent::PointTranscriptFailed {
        point: 1,
        error: "xAI timed out".into(),
    });
    assert!(controller.is_over());
    assert!(controller.ports.clipboard.is_empty());
    assert_eq!(controller.ports.pill.last(), Some(&Pill::Failed));
    let [row] = &controller.ports.rows[..] else {
        panic!("one history row")
    };
    assert_eq!(row.kind, "draw");
    assert_eq!(row.error.as_deref(), Some("xAI timed out"));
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
