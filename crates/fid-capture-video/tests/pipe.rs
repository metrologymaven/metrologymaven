//! `VIZ.CAPTURE.VIDEO.PIPE` with a fake encoder and a fake store: segments, manifests, refusals.
//! The journal entry itself is tested in `fid-compose` (`tests/capture.rs`).
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
use fid_canon::CValue as V;
use fid_capture_video::encode::{EncodeError, EncodeParams, EncodedSegment, Preset, SegmentEncoder, TimedFrame};
use fid_capture_video::pipe::*;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const MS: u64 = 1_000_000;
const PARAMS: EncodeParams = EncodeParams { width: 2, height: 2, fps_hint: 30, preset: Preset::Realtime, threads: 1 };

/// Writes the times of its frames as the file. `gate` holds it at every frame until released.
#[derive(Default)]
struct Fake {
    times: Vec<u64>,
    gate: Option<mpsc::Receiver<()>>,
    fail_at: Option<u64>,
}
impl SegmentEncoder for Fake {
    fn begin(&mut self, _: EncodeParams) -> Result<(), EncodeError> {
        self.times.clear();
        Ok(())
    }
    fn push(&mut self, frame: &TimedFrame) -> Result<(), EncodeError> {
        if let Some(gate) = &self.gate {
            let _ = gate.recv();
        }
        if self.fail_at == Some(frame.mono_ns) {
            return Err(EncodeError::FrameSizeChanged);
        }
        self.times.push(frame.mono_ns);
        Ok(())
    }
    fn finish(&mut self) -> Result<EncodedSegment, EncodeError> {
        Ok(EncodedSegment {
            webm: self.times.iter().flat_map(|t| t.to_le_bytes()).collect(),
            frame_count: self.times.len() as u32,
            first_mono_ns: self.times[0],
            last_mono_ns: self.times[self.times.len() - 1],
            encoder_id: "fake".into(),
        })
    }
}
#[derive(Clone, Default)]
struct Shelf {
    kept: Arc<Mutex<Vec<Finished>>>,
    full: bool,
}
impl Sink for Shelf {
    fn attach(&mut self, segment: &Finished) -> Result<(), StopReason> {
        if self.full {
            return Err(StopReason::StorageFull);
        }
        self.kept.lock().unwrap().push(segment.clone());
        Ok(())
    }
}
fn start(encoder: Fake, shelf: &Shelf) -> VideoPipeline {
    VideoPipeline::start(SegmentWriter::new(encoder, PARAMS, "rec".into(), Source::Viewport), shelf.clone()).unwrap()
}
fn frame(mono_ns: u64) -> TimedFrame {
    TimedFrame { mono_ns, width: 2, height: 2, rgba: vec![0; 16].into() }
}
/// Pushes as a source that may wait: the encoder decides the pace.
fn feed(p: &mut VideoPipeline, t: u64, meta: FrameMeta) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match p.push(frame(t), meta) {
            Ok(()) => return,
            Err(PushError::Busy) if Instant::now() < deadline => std::thread::sleep(Duration::from_micros(50)),
            Err(e) => panic!("{t}: {e:?}"),
        }
    }
}
fn manifest(f: &Finished) -> std::collections::BTreeMap<String, V> {
    let V::Obj(m) = fid_canon::parse(&f.manifest).unwrap() else { panic!() };
    m
}
fn times(f: &Finished) -> Vec<u64> {
    let V::Arr(rows) = &manifest(f)["frame_mono_ns"] else { panic!() };
    rows.iter().map(|r| if let V::Str(s) = r { s.parse().unwrap() } else { panic!() }).collect()
}

/// AC-1, AC-2 and AC-4: 750 frames at 30 fps, with 2 s missing before one of them.
#[test]
fn ac1_ac2_ac4_25_seconds_are_three_segments_that_list_every_frame_once() {
    let at = |i: u64| 5_000 * MS + i * 1_000_000_000 / 30;
    let shelf = Shelf::default();
    let mut p = start(Fake::default(), &shelf);
    for i in 0..750 {
        feed(&mut p, at(i), FrameMeta::default());
    }
    let (digests, reason) = p.stop();
    assert_eq!(reason, None);
    let kept = shelf.kept.lock().unwrap().clone();
    assert_eq!(kept.iter().map(|f| f.seq).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(kept.iter().map(|f| times(f).len()).collect::<Vec<_>>(), [300, 300, 150]);
    assert_eq!(kept.iter().flat_map(times).collect::<Vec<_>>(), (0..750).map(at).collect::<Vec<_>>());
    for (f, digest) in kept.iter().zip(digests) {
        assert_eq!((f.segment_digest, f.manifest_digest), (sha256(&f.webm), sha256(&f.manifest)));
        assert_eq!(f.segment_digest, digest);
    }

    let shelf = Shelf::default();
    let mut p = start(Fake::default(), &shelf);
    feed(&mut p, 1_000 * MS, FrameMeta::default());
    let gap = (1_000 * MS, 3_000 * MS);
    feed(&mut p, 3_000 * MS, FrameMeta { dropped_before: Some(gap), redactions: 2 });
    p.stop();
    let m = manifest(&shelf.kept.lock().unwrap()[0]);
    let text = |v: u64| V::Str(v.to_string());
    assert_eq!(m["dropped"], V::Arr(vec![V::Arr(vec![text(gap.0), text(gap.1)])]));
    assert_eq!(m["redactions"], V::Num(2.));
}

#[test]
fn ac3_a_frame_of_the_same_time_is_refused_and_the_recording_goes_on() {
    let shelf = Shelf::default();
    let mut p = start(Fake::default(), &shelf);
    feed(&mut p, 10, FrameMeta::default());
    assert_eq!(p.push(frame(10), FrameMeta::default()), Err(PushError::NonMonotonicFrame));
    assert_eq!(p.push(frame(9), FrameMeta::default()), Err(PushError::NonMonotonicFrame));
    feed(&mut p, 11, FrameMeta::default());
    assert_eq!(p.stop().1, None);
    assert_eq!(times(&shelf.kept.lock().unwrap()[0]), [10, 11]);
}

#[test]
fn ac6_the_ninth_waiting_frame_is_busy_at_once_and_none_is_lost() {
    let (open, gate) = mpsc::channel();
    let shelf = Shelf::default();
    let mut p = start(Fake { gate: Some(gate), ..Fake::default() }, &shelf);
    for t in 1..=8 {
        assert_eq!(p.push(frame(t), FrameMeta::default()), Ok(()));
    }
    // The fastest of several, so that a busy computer does not decide the result.
    let fastest = (0..20).map(|_| {
        let from = Instant::now();
        assert_eq!(p.push(frame(9), FrameMeta::default()), Err(PushError::Busy));
        from.elapsed()
    });
    assert!(fastest.min().unwrap() < Duration::from_millis(1));
    drop(open);
    assert_eq!(p.stop().1, None);
    assert_eq!(times(&shelf.kept.lock().unwrap()[0]), (1..=8).collect::<Vec<_>>());
}

/// The segment before a failure is kept, and the source learns the reason.
#[test]
fn an_early_end_names_its_reason() {
    let shelf = Shelf::default();
    let mut p = start(Fake { fail_at: Some(3), ..Fake::default() }, &shelf);
    let mut t = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    let refused = loop {
        t += 1;
        match p.push(frame(t), FrameMeta::default()) {
            Ok(()) | Err(PushError::Busy) if Instant::now() < deadline => std::thread::sleep(Duration::from_micros(50)),
            other => break other,
        }
    };
    let reason = StopReason::Encode(EncodeError::FrameSizeChanged);
    assert_eq!(refused, Err(PushError::Stopped(reason.clone())));
    let (digests, stopped) = p.stop();
    assert_eq!((digests.len(), stopped), (1, Some(reason)));
    assert_eq!(times(&shelf.kept.lock().unwrap()[0]), [1, 2]);

    let mut p = start(Fake::default(), &Shelf { full: true, ..Shelf::default() });
    feed(&mut p, 1, FrameMeta::default());
    assert_eq!(p.stop(), (vec![], Some(StopReason::StorageFull)));
}

/// The frame that closes a segment may be the one that cannot be encoded, as after a change of size.
#[test]
fn a_full_segment_survives_the_failure_of_the_frame_that_closed_it() {
    let shelf = Shelf::default();
    let mut p = start(Fake { fail_at: Some(SEGMENT_NS), ..Fake::default() }, &shelf);
    feed(&mut p, 0, FrameMeta::default());
    feed(&mut p, 5, FrameMeta::default());
    feed(&mut p, SEGMENT_NS, FrameMeta::default());
    let (digests, stopped) = p.stop();
    assert_eq!((digests.len(), stopped), (1, Some(StopReason::Encode(EncodeError::FrameSizeChanged))));
    assert_eq!(times(&shelf.kept.lock().unwrap()[0]), [0, 5]);
    // Nothing at all could be encoded: there is no segment, and that is not another error.
    let shelf = Shelf::default();
    let mut p = start(Fake { fail_at: Some(7), ..Fake::default() }, &shelf);
    feed(&mut p, 7, FrameMeta::default());
    assert_eq!(p.stop(), (vec![], Some(StopReason::Encode(EncodeError::FrameSizeChanged))));
}
