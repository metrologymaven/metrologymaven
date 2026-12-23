//! `VIZ.CAPTURE.TRACK.SAMPLE` AC-1 to AC-5 with a fake clock, on a scripted camera around
//! `fixtures/viz/golden-cube`. Storing and attaching is tested in `fid-compose` (`tests/recording.rs`).
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
use fid_canon::{parse, CValue as V};
use fid_capture::anim::{turntable, Axis};
use fid_capture::track::patch::{apply, diff, Op};
use fid_capture::track::sample::{read, Sampler, TrackError, TrackSegment, INTERVAL_NS};
use fid_view_state::state::{parse_canonical, ViewState};
use serde_json::Value;

const START: u64 = 7_000_000_123;

fn cube() -> ViewState {
    parse_canonical(include_bytes!("../../../fixtures/viz/golden-cube/view.json")).unwrap()
}
fn sampler() -> Sampler {
    Sampler::new("0190a3b2-0000-7000-8000-000000000001".into(), "main".into(), START)
}
fn ops(segment: &TrackSegment) -> Vec<usize> {
    let doc: Value = serde_json::from_slice(&segment.bytes).unwrap();
    doc["keyframes"].as_array().unwrap().iter().map(|k| k["ops"].as_array().unwrap().len()).collect()
}
/// Every value against `schema/viewtrack.schema.json`, by the keywords that it uses.
fn valid(schema: &Value, v: &Value) -> bool {
    let Some(rules) = schema.as_object() else { return false };
    rules.iter().all(|(key, rule)| match key.as_str() {
        "$schema" | "$id" | "title" | "description" | "additionalProperties" => true,
        "const" => v == rule,
        "enum" => rule.as_array().unwrap().contains(v),
        "type" => match rule.as_str().unwrap() {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.),
            _ => panic!("{rule}"),
        },
        "required" => rule.as_array().unwrap().iter().all(|k| v.get(k.as_str().unwrap()).is_some()),
        "properties" => {
            let known = rule.as_object().unwrap();
            let closed = rules.get("additionalProperties") == Some(&Value::Bool(false));
            v.as_object().unwrap().iter().all(|(k, x)| known.get(k).map_or(!closed, |s| valid(s, x)))
        }
        "items" => v.as_array().unwrap().iter().all(|x| valid(rule, x)),
        "minItems" => v.as_array().unwrap().len() as u64 >= rule.as_u64().unwrap(),
        "maxItems" => v.as_array().unwrap().len() as u64 <= rule.as_u64().unwrap(),
        "minLength" => v.as_str().unwrap().len() as u64 >= rule.as_u64().unwrap(),
        "maxLength" => v.as_str().unwrap().len() as u64 <= rule.as_u64().unwrap(),
        "minimum" => v.as_f64() >= rule.as_f64(),
        "maximum" => v.as_f64() <= rule.as_f64(),
        "pattern" => {
            assert_eq!(rule, "^(0|[1-9][0-9]{0,19})$");
            let s = v.as_str().unwrap();
            s == "0" || (s.len() <= 20 && !s.starts_with('0') && !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        }
        other => panic!("this check does not know the keyword {other}"),
    })
}

/// AC-1, AC-2 and AC-5: 25 s of a moving camera, asked more often than it is due.
#[test]
fn ac1_ac2_ac5_25_seconds_are_three_segments_that_rebuild_every_state() {
    let cameras = turntable(&cube(), &Axis::parse("0,0,0:0,0,1").unwrap(), 360., 250).unwrap();
    let (mut s, mut logged, mut segments) = (sampler(), vec![], vec![]);
    for (i, view) in cameras.iter().enumerate() {
        let mut view = view.clone();
        // Things come and go as well, and one clip appears half way.
        if i >= 125 {
            let clipped = include_bytes!("../../../fixtures/viz/golden-cube/clipped.json");
            view.clips = parse_canonical(clipped).unwrap().clips;
        }
        let t = START + i as u64 * INTERVAL_NS + 3_000_000;
        logged.push((t, view.to_canonical_bytes().unwrap()));
        segments.extend(s.sample(t, &view).unwrap());
        assert_eq!(s.sample(t + INTERVAL_NS / 2, &view), Ok(None), "one keyframe for one interval");
    }
    segments.extend(s.finish().unwrap());
    assert_eq!(s.finish(), Ok(None));
    assert_eq!(segments.iter().map(|s| (s.seq, ops(s).len())).collect::<Vec<_>>(), [(0, 100), (1, 100), (2, 50)]);
    let schema: Value = serde_json::from_str(include_str!("../../../schema/viewtrack.schema.json")).unwrap();
    let mut states = vec![];
    for s in &segments {
        assert_eq!(s.digest, fid_types::Digest::from_bytes(fid_canon::digest_bytes(&s.bytes).0));
        assert!(valid(&schema, &serde_json::from_slice(&s.bytes).unwrap()));
        // The first keyframe is the full state, the others are changes only.
        assert_eq!(ops(s)[0], 0);
        assert!(ops(s)[1..].iter().all(|&n| (1..=12).contains(&n)), "{:?}", ops(s));
        let track = read(&s.bytes).unwrap();
        assert_eq!((track.seq, track.viewport.as_str()), (s.seq, "main"));
        states.extend(track.states);
    }
    assert_eq!(states, logged);
}

#[test]
fn ac3_a_still_scene_has_empty_patches() {
    let mut s = sampler();
    for i in 0..20 {
        assert_eq!(s.sample(START + i * INTERVAL_NS, &cube()), Ok(None));
    }
    let segment = s.finish().unwrap().unwrap();
    assert_eq!(ops(&segment), [0; 20]);
}

#[test]
fn ac4_a_stall_is_three_skipped_intervals_and_never_two_keyframes() {
    let mut s = sampler();
    s.sample(START, &cube()).unwrap();
    assert_eq!(s.due_ns(), START + INTERVAL_NS);
    // Due at 100 ms, it comes 350 ms late: 100, 200 and 300 have gone by.
    s.sample(START + 450_000_000, &cube()).unwrap();
    s.sample(START + 499_999_999, &cube()).unwrap();
    s.sample(START + 500_000_000, &cube()).unwrap();
    assert_eq!(s.sample(START, &cube()), Err(TrackError::TimeRegressed));
    let segment = s.finish().unwrap().unwrap();
    let doc: Value = serde_json::from_slice(&segment.bytes).unwrap();
    let ns = |v: &Value| v.as_str().unwrap().parse::<u64>().unwrap() - START;
    let spans: Vec<_> = doc["skipped"].as_array().unwrap().iter().map(|r| (ns(&r[0]), ns(&r[1]))).collect();
    assert_eq!(spans, [(INTERVAL_NS, 4 * INTERVAL_NS)]);
    let times: Vec<_> = doc["keyframes"].as_array().unwrap().iter().map(|k| ns(&k["mono_ns"])).collect();
    assert_eq!(times, [0, 450_000_000, 500_000_000]);
}

#[test]
fn patches_escape_keys_and_refuse_what_does_not_fit() {
    let doc = |s: &str| parse(s.as_bytes()).unwrap();
    for (a, b, n) in [
        (r#"{"a/b":{"~":1},"k":[1,2]}"#, r#"{"a/b":{"~":2},"k":[1,3]}"#, 2),
        (r#"{"a":1}"#, r#"{"b":1}"#, 2),
        (r#"{"k":[1,2]}"#, r#"{"k":[1]}"#, 1),
        (r#"{"k":{"x":null}}"#, r#"{"k":[]}"#, 1),
        (r#"{}"#, r#"[]"#, 1),
        (r#"{"":{"":1}}"#, r#"{"":{"":2}}"#, 1),
    ] {
        let (a, b) = (doc(a), doc(b));
        let ops = diff(&a, &b);
        assert_eq!(ops.len(), n, "{ops:?}");
        assert_eq!(apply(&a, &ops), Some(b));
        assert_eq!(ops.iter().map(|o| Op::from_value(&o.to_value())).collect::<Option<Vec<_>>>(), Some(ops));
    }
    let a = doc(r#"{"k":[1]}"#);
    for op in [
        Op::Remove("/x".into()),
        Op::Add("/k".into(), V::Null),
        Op::Replace("/k/1".into(), V::Null),
        Op::Replace("/k/0/0".into(), V::Null),
        Op::Remove(String::new()),
        Op::Remove("k".into()),
    ] {
        assert_eq!(apply(&a, std::slice::from_ref(&op)), None, "{op:?}");
    }
    assert_eq!(read(b"{}"), Err(TrackError::Malformed));
}
