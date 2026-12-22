//! Spec node VIZ.CAPTURE.TRACK.SAMPLE: a scripted camera and a fake clock. No expected value comes
//! from the sampler: states are logged by the test, counts and intervals are written by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_capture::track::sample::{diff, PatchOp, Sampler, Segment, TrackError, INTERVAL_NS};

const START: u64 = 1 << 60; // beyond what a JSON number holds exactly
const MS: u64 = 1_000_000;

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn canon(v: &CValue) -> Vec<u8> {
    to_canonical_bytes(v).unwrap()
}

/// The state of a scripted view at frame `i`: a turning camera, a highlight that comes and goes, and
/// a list whose length changes.
fn scripted(i: u64) -> CValue {
    let highlight = if i % 7 < 3 { format!(r#""a/b~c":{i},"#) } else { String::new() };
    let hidden: Vec<String> = (0..i % 4).map(|n| n.to_string()).collect();
    json(&format!(
        r#"{{"camera":{{"eye":[{i},2,0.5],"up":[0,0,1]}},"highlight":{{{highlight}"on":true}},"hidden":[{}]}}"#,
        hidden.join(",")
    ))
}

/// AC-1, AC-2: 25 s at a jittery timer give 250 keyframes in three segments, and the patches give
/// every logged state back byte for byte.
#[test]
fn a_script_of_25_seconds_comes_back_byte_for_byte() {
    let mut s = Sampler::new("rec-1", "main", START);
    let (mut segments, mut logged) = (Vec::new(), Vec::new());
    for i in 0..250u64 {
        let now = START + i * INTERVAL_NS + (i * 37 % 10) * MS;
        logged.push((now, canon(&scripted(i))));
        segments.extend(s.sample(now, &scripted(i)));
    }
    segments.extend(s.stop());
    assert_eq!(s.stop(), None);
    let sizes: Vec<_> = segments.iter().map(|x| (x.seq, x.keyframes.len(), x.skipped.len())).collect();
    assert_eq!(sizes, [(0, 100, 0), (1, 100, 0), (2, 50, 0)]);
    let mut back = Vec::new();
    for x in &segments {
        let bytes = x.to_canonical_bytes().unwrap();
        let read = Segment::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(&read, x);
        assert!(read.keyframes[0].ops.is_empty());
        back.extend(read.keyframes.iter().map(|k| k.mono_ns).zip(read.states().unwrap().iter().map(canon)));
    }
    assert_eq!(back, logged);
}

/// AC-3 and AC-4.
#[test]
fn a_still_view_has_empty_patches_and_a_stall_is_noted() {
    let mut s = Sampler::new("r", "v", START);
    let still = scripted(1);
    // One keyframe an interval, however often the timer fires; a time before the last is ignored.
    for ms in [0, 40, 99, 100, 210, 205, 150] {
        assert_eq!(s.sample(START + ms * MS, &still), None);
    }
    // Due at 300 ms and stalled for 350 ms: intervals 3, 4 and 5 pass, 6 is sampled. The camera, the
    // highlight and the hidden list differ.
    s.sample(START + 650 * MS, &scripted(2));
    let seg = s.stop().unwrap();
    let at: Vec<_> = seg.keyframes.iter().map(|k| ((k.mono_ns - START) / MS, k.ops.len())).collect();
    assert_eq!(at, [(0, 0), (100, 0), (210, 0), (650, 3)]);
    assert_eq!(seg.skipped, [(3, 5)]);
    // Two more intervals pass, and nothing is taken from before the recording.
    s.sample(START + 900 * MS, &still);
    assert_eq!(s.sample(START - 1, &still), None);
    let seg = s.stop().unwrap();
    assert_eq!((seg.seq, seg.skipped.as_slice(), &seg.base), (1, &[(7, 8)][..], &still));
}

#[test]
fn patches_are_the_smallest_json_pointer_operations() {
    let (a, b) = (
        json(r#"{"x":{"a/b":1,"k~":2,"same":[1,2]},"l":[1,2]}"#),
        json(r#"{"x":{"a/b":3,"same":[1,5]},"l":[1],"n":null}"#),
    );
    let ops = diff(&a, &b);
    let want = [
        PatchOp::Replace("/l".into(), json("[1]")),
        PatchOp::Replace("/x/a~1b".into(), json("3")),
        PatchOp::Remove("/x/k~0".into()),
        PatchOp::Replace("/x/same/1".into(), json("5")),
        PatchOp::Add("/n".into(), CValue::Null),
    ];
    assert_eq!(ops, want);
    assert_eq!(diff(&a, &a), []);
    assert_eq!(diff(&json("1"), &json("[]")), [PatchOp::Replace(String::new(), json("[]"))]);
}

#[test]
fn a_changed_segment_is_refused() {
    let mut s = Sampler::new("r", "v", START);
    (0..3).for_each(|i| assert!(s.sample(START + i * INTERVAL_NS, &scripted(i)).is_none()));
    let good = String::from_utf8(s.stop().unwrap().to_canonical_bytes().unwrap()).unwrap();
    assert!(Segment::from_canonical_bytes(good.as_bytes()).is_ok());
    let read = |t: &str| Segment::from_canonical_bytes(t.as_bytes()).unwrap_err();
    let first = format!(r#""mono_ns":"{START}""#);
    for (from, to) in [
        ("viewtrack@1", "viewtrack@2"),
        (r#""seq":0"#, r#""seq":0.5"#),
        (r#""seq":0"#, r#""more":1,"seq":0"#),
        (r#""seq":0"#, r#""seq": 0"#),
        (first.as_str(), r#""mono_ns":"9999999999999999999""#), // out of order
        (first.as_str(), r#""mono_ns":"01""#),
    ] {
        assert!(good.contains(from), "{from}");
        assert_eq!(read(&good.replacen(from, to, 1)), TrackError::BadSegment, "{to}");
    }
    // An operation on something that is not there.
    assert_eq!(read(&good.replacen("/camera/eye/0", "/camera/nose", 1)), TrackError::BadPatch);
    assert_eq!(read("{}"), TrackError::BadSegment);
}
