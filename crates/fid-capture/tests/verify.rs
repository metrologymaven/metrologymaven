//! `VIZ.CAPTURE.VIDEO.VERIFY` AC-1 to AC-4 on a journal and store of three video and three track
//! segments, written by this test. The command is tested in `fid-compose` (`tests/capture.rs`).
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_capture::verify::{verify_recording, VerifyError};
use fid_journal::{
    build, AiAssistance, CommandDraft, DraftBody, Entry, EntryDraft, EntryTime, Field, Manifests, PrincipalDraft,
    PrincipalKind, RecordedSalts, Salt,
};
use fid_store::{cas::PutOpts, OpenMode, Store, Value};
use fid_types::{Determinism, Digest, SideEffect};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const REC: &str = "0190a3b2-0000-7000-8000-000000000001";

fn text(s: &str) -> V {
    V::Str(s.into())
}
fn entry(seq: u64, prev: fid_canon::Digest, id: &str, args: V, events: Vec<V>) -> Entry {
    let draft = EntryDraft {
        promoted: None,
        stream: "record".into(),
        branch: "main".into(),
        logical_parent: (seq > 1).then_some(prev),
        time: EntryTime { utc: format!("2026-12-22T00:00:{seq:02}Z"), mono_ns: seq, sync: "unknown".into() },
        principal: PrincipalDraft { kind: PrincipalKind::Human, identity: text("tester"), on_behalf_of: None },
        ai_assistance: AiAssistance::None,
        manifests: Manifests {
            registry: fid_canon::Digest([1; 32]),
            kernel: fid_canon::Digest([2; 32]),
            kernel_state: None,
        },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: id.into(),
            major: 1,
            class: SideEffect::W2,
            determinism: Determinism::D0,
            seed: 0,
            args,
            events,
            inputs: vec![],
            consumed_r1: vec![],
            outputs: vec![],
            algorithms: vec![],
            replay: None,
            event_sources: vec![],
            replay: None,
        }),
    };
    let salts = [Field::Args, Field::Events, Field::Identity].into_iter().map(|f| (f, Salt([seq as u8; 16])));
    build(&draft, seq, prev, &mut RecordedSalts(salts.collect())).unwrap()
}
fn commit(store: &Store, e: &Entry) {
    let payload = to_canonical_bytes(&e.payload.to_value()).unwrap();
    let payload = store.blobs().put(&payload[..], PutOpts { durable: true }).unwrap().digest();
    let hash = Value::Text(e.header.hash.to_string());
    let mut txn = store.transaction();
    txn.insert(
        "entries",
        &[
            ("seq", Value::Integer(e.header.seq as i64)),
            ("hash", hash.clone()),
            ("stream", Value::Text("record".into())),
            ("branch", Value::Text("main".into())),
            ("kind", Value::Text("command".into())),
            ("prev_hash", Value::Text(e.header.prev.to_string())),
            ("header", Value::Blob(to_canonical_bytes(&e.header.to_value()).unwrap())),
        ],
    );
    let role = Value::Text("payload".into());
    let digest = Value::Text(payload.as_str().to_string());
    txn.insert("entry_blobs", &[("entry_hash", hash), ("role", role), ("digest", digest)]);
    txn.commit().unwrap();
}

/// Entries for video 0, 1, 2 and track 0, 1, 2, in recording order; `without` leaves some out of
/// the journal as if they had never been attached, `cut` as if somebody had removed them.
struct Recording {
    dir: PathBuf,
    store: Store,
    video: Vec<Digest>,
}
fn recording(name: &str, without: &[usize], cut: &[usize]) -> Recording {
    let dir = std::env::temp_dir().join(format!("fid-capture-verify-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::create(&dir.join("p")).unwrap();
    let put = |t: String| store.blobs().put(t.as_bytes(), PutOpts { durable: true }).unwrap().digest();
    let (mut prev, mut seq, mut video) = (fid_journal::GENESIS_PREV, 0, vec![]);
    for i in 0..6 {
        let (track, n) = (i % 2 == 1, i / 2);
        let segment = put(format!("segment {i}"));
        let mut args = BTreeMap::from([
            ("recording_id".to_owned(), text(REC)),
            ("seq".to_owned(), V::Num(n as f64)),
            ("segment".to_owned(), text(segment.as_str())),
        ]);
        if track {
            args.insert("viewport".into(), text("main"));
        } else {
            video.push(segment);
            args.insert("source".into(), text("viewport"));
            args.insert("manifest".into(), text(put(format!("manifest {i}")).as_str()));
        }
        if without.contains(&i) {
            continue;
        }
        seq += 1;
        let e = entry(
            seq,
            prev,
            if track { "capture.attach_track_segment" } else { "capture.attach_segment" },
            V::Obj(args),
            vec![],
        );
        prev = e.header.hash;
        if !cut.contains(&i) {
            commit(&store, &e);
        }
    }
    Recording { dir, store, video }
}
impl Recording {
    fn report(&self) -> BTreeMap<String, V> {
        let V::Obj(r) = verify_recording(&self.store, "record", REC).unwrap() else { panic!() };
        r
    }
    /// `source/seq=state` of every segment that is not entirely ok, and the number of rows.
    fn faults(&self) -> (usize, Vec<String>) {
        let V::Arr(rows) = &self.report()["segments"] else { panic!() };
        let bad = rows.iter().filter_map(|r| {
            let V::Obj(r) = r else { panic!() };
            let get = |k: &str| if let Some(V::Str(s)) = r.get(k) { s.as_str() } else { "ok" };
            let V::Num(seq) = r["seq"] else { panic!() };
            let (segment, manifest) = (get("segment"), get("manifest"));
            (segment != "ok" || manifest != "ok").then(|| format!("{}/{seq}={segment}/{manifest}", get("source")))
        });
        (rows.len(), bad.collect())
    }
    fn file(&self, d: &Digest) -> PathBuf {
        self.store.blobs().path_of(d)
    }
    fn end(self) {
        drop(self.store);
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}
fn rewrite(path: &Path, bytes: &[u8]) {
    // Stored files are read-only; whoever tampers with them is not stopped by that.
    std::fs::remove_file(path).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn ac1_ac4_untouched_media_is_ok_in_order_and_the_report_repeats() {
    let r = recording("ok", &[], &[]);
    assert_eq!(r.faults(), (6, vec![]));
    let report = V::Obj(r.report());
    let expected = "view_track:main/0 view_track:main/1 view_track:main/2 viewport/0 viewport/1 viewport/2";
    let V::Obj(o) = &report else { panic!() };
    let V::Arr(rows) = &o["segments"] else { panic!() };
    let order: Vec<_> = rows
        .iter()
        .map(|r| match r {
            V::Obj(r) => match (&r["source"], &r["seq"]) {
                (V::Str(s), V::Num(n)) => format!("{s}/{n}"),
                _ => panic!(),
            },
            _ => panic!(),
        })
        .collect();
    assert_eq!(order.join(" "), expected);
    assert_eq!((&o["chain"], &o["gaps"]), (&text("ok"), &V::Arr(vec![])));
    let bytes = to_canonical_bytes(&report).unwrap();
    assert_eq!(digest_bytes(&bytes), digest_bytes(&to_canonical_bytes(&V::Obj(r.report())).unwrap()));
    let other = verify_recording(&r.store, "record", "0190a3b2-0000-7000-8000-000000000002");
    assert_eq!(other, Err(VerifyError::UnknownRecording));
    r.end();
}

#[test]
fn ac2_ac3_a_changed_file_is_tampered_and_a_deleted_one_missing() {
    let r = recording("changed", &[], &[]);
    let path = r.file(&r.video[1]);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[3] ^= 1;
    rewrite(&path, &bytes);
    assert_eq!(r.faults(), (6, vec!["viewport/1=tampered/ok".to_owned()]));
    std::fs::remove_file(r.file(&r.video[2])).unwrap();
    assert_eq!(r.faults(), (6, vec!["viewport/1=tampered/ok".to_owned(), "viewport/2=missing/ok".to_owned()]));
    r.end();
}

#[test]
fn ac3_a_removed_entry_breaks_the_chain_and_a_number_never_used_is_a_gap() {
    // Entry 3 of 6 is taken out of the journal: nothing in it is vouched for any more.
    let r = recording("cut", &[], &[2]);
    let report = r.report();
    assert_eq!((&report["chain"], &report["segments"]), (&text("chain_invalid"), &V::Arr(vec![])));
    r.end();

    let r = recording("gap", &[2], &[]);
    let gap = V::Obj(BTreeMap::from([("seq".into(), V::Num(1.)), ("source".into(), text("viewport"))]));
    assert_eq!((r.faults(), &r.report()["gaps"]), ((5, vec![]), &V::Arr(vec![gap])));
    // Opened by somebody who may only read.
    let dir = r.dir.clone();
    drop(r);
    let store = Store::open(&dir.join("p"), OpenMode::Read).unwrap();
    assert!(verify_recording(&store, "record", REC).is_ok());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// An animation names its segments, so the last one cannot go missing unnoticed either.
#[test]
fn a_segment_that_was_made_but_never_attached_is_a_gap() {
    let r = recording("animation", &[0, 1, 2, 3, 4, 5], &[]);
    let obj = |fields: Vec<(&str, V)>| V::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    let made = [0., 1., 2.].map(|n| obj(vec![("seq", V::Num(n)), ("segment", text("x"))]));
    let body = obj(vec![("recording_id", text(REC)), ("segments", V::Arr(made.to_vec()))]);
    let event = obj(vec![("type", text("ProjectOperation")), ("body", body)]);
    let first = entry(1, fid_journal::GENESIS_PREV, "capture.render_animation", obj(vec![]), vec![event]);
    commit(&r.store, &first);
    let gaps = |r: &Recording| {
        let V::Arr(gaps) = r.report()["gaps"].clone() else { panic!() };
        gaps.iter().map(|g| if let V::Obj(g) = g { g["seq"].clone() } else { panic!() }).collect::<Vec<_>>()
    };
    assert_eq!(gaps(&r), [V::Num(0.), V::Num(1.), V::Num(2.)], "none was attached");
    let args = obj(vec![
        ("recording_id", text(REC)),
        ("source", text("animation")),
        ("seq", V::Num(0.)),
        ("segment", text(r.video[0].as_str())),
    ]);
    commit(&r.store, &entry(2, first.header.hash, "capture.attach_segment", args, vec![]));
    assert_eq!((r.faults(), gaps(&r)), ((1, vec![]), vec![V::Num(1.), V::Num(2.)]));
    r.end();
}

/// A journal can be written by anybody. The number of gaps that are listed is bounded in all.
#[test]
fn many_small_jumps_do_not_add_up_to_an_endless_list() {
    let r = recording("jumps", &[0, 1, 2, 3, 4, 5], &[]);
    let mut prev = fid_journal::GENESIS_PREV;
    for i in 1..=4u64 {
        let args = BTreeMap::from([
            ("recording_id".to_owned(), text(REC)),
            ("source".to_owned(), text("viewport")),
            ("seq".to_owned(), V::Num(i as f64 * 40_000.)),
            ("segment".to_owned(), text(r.video[0].as_str())),
        ]);
        let e = entry(i, prev, "capture.attach_segment", V::Obj(args), vec![]);
        prev = e.header.hash;
        commit(&r.store, &e);
    }
    let result = verify_recording(&r.store, "record", REC);
    assert!(matches!(&result, Err(VerifyError::Storage(why)) if why.contains("jump")), "{result:?}");
    r.end();
}
