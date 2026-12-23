//! ALN.MODEL.ADOPT: the record names who made, changed and accepted an alignment, and holds nothing back (D-072).
//! What does stand in the way of a release is a fit that is not finished, whoever made it.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Sources},
    workspace::Workspace,
    AlignmentStatus, PrincipalKind, ADOPT_ALIGNMENT, SET_MATRIX, SET_PARENT,
};
use fid_canon::{parse, CValue as V};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

const AGENT: Actor<'static> = Actor { principal: "agent-1", kind: PrincipalKind::Agent, session: Some(7) };
const PERSON: Actor<'static> = Actor { principal: "qa-1", kind: PrincipalKind::Human, session: None };
const SCRIPT: Actor<'static> = Actor { principal: "uid:7", kind: PrincipalKind::Script, session: None };
const AT: &str = "2026-12-22T08:00:00Z";
const DELETE: &str = "align.delete_alignment@1";

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn json(s: &str) -> V {
    parse(s.as_bytes()).unwrap()
}
fn matrix(w: &mut Workspace, n: u8, parent: Option<u8>, by: Actor<'_>) {
    let parent = parent.map_or(String::new(), |p| format!(r#","parent":"{}""#, key(p)));
    let p = format!(
        r#"{{"form":"matrix4","order":"row_major","length_unit":"mm","direction":"data_to_reference",
            "matrix":[1,0,0,{n},0,1,0,0,0,0,1,0,0,0,0,1]{parent}}}"#
    );
    w.run_solver(SET_MATRIX, Some(key(n)), &json(&p), &Sources::default(), by).unwrap();
}
/// A0, A1 and A2 of a person, A3 of the agent, and a result evaluated in each.
fn chain() -> Workspace {
    let mut w = Workspace::default();
    matrix(&mut w, 0, None, PERSON);
    matrix(&mut w, 1, Some(0), PERSON);
    matrix(&mut w, 2, Some(1), PERSON);
    matrix(&mut w, 3, Some(2), AGENT);
    for n in 0..4 {
        w.add_result(key(0x10 + n), key(n)).unwrap();
    }
    w
}
/// What a read shows of who had a part in it.
fn custody(w: &Workspace, n: u8) -> BTreeMap<String, String> {
    let rows = if w.frame(key(n)).is_some() {
        let V::Obj(o) = w.list_frames(&json("{}")).unwrap() else { panic!() };
        o["frames"].clone()
    } else {
        w.read(fid_align::LIST_ALIGNMENTS, &json("{}")).unwrap()
    };
    let V::Arr(rows) = rows else { panic!() };
    let id = V::Str(key(n).to_string());
    let row = rows.into_iter().find_map(|r| if let V::Obj(r) = r { Some(r).filter(|r| r["id"] == id) } else { None });
    let V::Obj(o) = row.unwrap()["custody"].clone() else { panic!() };
    let shown = |v: V| if let V::Str(s) = v { s } else { format!("{v:?}") };
    o.into_iter().map(|(k, v)| (k, shown(v))).collect()
}
fn is(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}
fn blocks(w: &Workspace, n: u8) -> Vec<Uuid> {
    w.release_block(key(n)).unwrap().into_iter().map(|b| b.alignment).collect()
}
fn adoption(w: &Workspace, n: u8) -> V {
    let digest = w.model.get(&key(n)).unwrap().digest();
    json(&format!(r#"{{"alignment":"{}","expected_digest":"{}"}}"#, key(n), digest.as_str()))
}
fn put(w: &mut Workspace, n: u8, parent: &str, by: &Actor<'_>) {
    let p = json(&format!(r#"{{"alignment":"{}","parent":"{parent}"}}"#, key(n)));
    w.execute_by(SET_PARENT, None, &p, Some(by), &BTreeSet::new()).unwrap();
}
fn delete(w: &mut Workspace, n: u8, mode: &str, by: Option<&Actor<'_>>) {
    let p = json(&format!(r#"{{"alignment":"{}","mode":"{mode}"}}"#, key(n)));
    w.execute_by(DELETE, None, &p, by, &BTreeSet::new()).unwrap();
}
/// The journal, opened without solving and replayed exactly: both have the same model, custody and bytes.
fn replays(w: &Workspace) {
    let (mut opened, mut exact) = (Workspace::default(), Workspace::default());
    let results = |w: &mut Workspace, e: &[u8]| {
        // The results were registered after the fourth matrix.
        if w.journal().len() == 4 && String::from_utf8_lossy(e).contains(SET_MATRIX) {
            for n in 0..4 {
                w.add_result(key(0x10 + n), key(n)).unwrap();
            }
        }
    };
    for e in w.journal() {
        if String::from_utf8_lossy(e).contains(r#""place""#) {
            opened.restore_run(e).unwrap();
            exact.replay_run(e, &Sources::default()).unwrap();
        } else {
            opened.replay(e).unwrap();
            exact.replay(e).unwrap();
        }
        results(&mut opened, e);
        results(&mut exact, e);
    }
    for other in [&opened, &exact] {
        assert_eq!((other.journal(), &other.model), (w.journal(), &w.model));
        for a in w.model.iter() {
            assert_eq!(other.custody(a.id()), w.custody(a.id()));
        }
        for k in (0..0x40).map(key) {
            assert_eq!(other.release_block(k), w.release_block(k), "{k}");
        }
    }
}

/// REQ-001 to REQ-007: an agent's work is used like a person's, it may accept its own, and the record says who it was.
#[test]
fn the_record_names_the_true_actor_and_nothing_waits() {
    let mut w = chain();
    let agent = [("kind", "agent"), ("principal", "agent-1"), ("session", "7")];
    assert_eq!((custody(&w, 0), custody(&w, 3)), (is(&[("kind", "human"), ("principal", "qa-1")]), is(&agent)));
    for n in 0..4 {
        assert_eq!((blocks(&w, n), blocks(&w, 0x10 + n)), (vec![], vec![]));
    }
    // Neither the element nor its marks speak of a proposal.
    let read = w.read(fid_align::GET_ALIGNMENT, &json(&format!(r#"{{"id":"{}"}}"#, key(3)))).unwrap();
    assert!(!format!("{read:?}").contains("proposed"), "{read:?}");

    // Refused, for everybody: a stale digest, an unknown alignment, a digest that is none.
    let events = w.journal().len();
    let (good, before) = (adoption(&w, 3), w.model.clone());
    let refused = |w: &mut Workspace, p: &V, by: &Actor<'_>| w.adopt(p, by, AT).unwrap_err().code;
    let stale = json(&format!(r#"{{"alignment":"{}","expected_digest":"sha256:{}"}}"#, key(3), "0".repeat(64)));
    let V::Obj(mut other) = good.clone() else { panic!() };
    other.insert("alignment".into(), V::Str(key(9).to_string()));
    let bad = json(&format!(r#"{{"alignment":"{}","expected_digest":"x"}}"#, key(3)));
    for by in [PERSON, AGENT, SCRIPT] {
        assert_eq!(refused(&mut w, &stale, &by), "digest_mismatch");
        assert_eq!(refused(&mut w, &V::Obj(other.clone()), &by), "not_found");
        assert_eq!(refused(&mut w, &bad, &by), "invalid_params");
    }
    assert_eq!((w.journal().len(), &w.model), (events, &before));

    let V::Obj(result) = w.adopt(&good, &AGENT, AT).unwrap() else { panic!() };
    assert_eq!(result["adopted_by"], V::Str("agent-1".into()));
    let accepted = [("adopted_at", AT), ("adopted_by", "agent-1"), ("adopted_by_kind", "agent")];
    assert_eq!(custody(&w, 3), is(&[&agent[..], &accepted].concat()), "it never says that it was a person");
    assert_eq!(w.journal().len(), events + 1);
    w.adopt(&good, &PERSON, AT).unwrap();
    let accepted = [("adopted_at", AT), ("adopted_by", "qa-1"), ("adopted_by_kind", "human")];
    assert_eq!(custody(&w, 3), is(&[&agent[..], &accepted].concat()));
    replays(&w);

    // It was for that content. Who changed it is on record, and who made it stays.
    put(&mut w, 3, &key(1).to_string(), &PERSON);
    let changed = [("changed_by", "qa-1"), ("changed_by_kind", "human")];
    assert_eq!(custody(&w, 3), is(&[&agent[..], &changed].concat()));
    put(&mut w, 2, "root", &AGENT);
    let person = [("kind", "human"), ("principal", "qa-1")];
    let changed = [("changed_by", "agent-1"), ("changed_by_kind", "agent")];
    assert_eq!(custody(&w, 2), is(&[&person[..], &changed].concat()));
    // An edit that changes nothing is no change.
    put(&mut w, 0, "root", &AGENT);
    assert_eq!(custody(&w, 0), is(&person));
    assert!((0..4).all(|n| blocks(&w, n).is_empty()));
    replays(&w);
    // By a deletion too.
    delete(&mut w, 1, "re_parent", Some(&AGENT));
    let changed = [("changed_by", "agent-1"), ("changed_by_kind", "agent")];
    assert_eq!(custody(&w, 3), is(&[&agent[..], &changed].concat()));
    replays(&w);
    // An event from before callers were recorded.
    let mut old = chain();
    delete(&mut old, 2, "re_parent", None);
    assert!(!String::from_utf8_lossy(old.journal().last().unwrap()).contains("actor"));
    assert_eq!(custody(&old, 3), is(&agent));
}

/// An acceptance that the version before D-072 recorded, byte for byte: it still reads, and the same call by a person
/// still gives it.
#[test]
fn an_adoption_recorded_before_reads_back() {
    let mut w = chain();
    let digest = w.model.get(&key(3)).unwrap().digest();
    let old = format!(
        r#"{{"actor":{{"kind":"human","principal":"qa-1"}},"command":"align.adopt_alignment@1","entity":null,"params":{{"alignment":"{0}","expected_digest":"{1}"}},"result":{{"adopted_at":"{AT}","adopted_by":"qa-1","adopted_digest":"{1}","alignment":"{0}","state":"adopted"}}}}"#,
        key(3),
        digest.as_str()
    );
    let mut opened = w.clone();
    opened.replay(old.as_bytes()).unwrap();
    assert_eq!(custody(&opened, 3)["adopted_by"], "qa-1");
    w.adopt(&adoption(&w, 3), &PERSON, AT).unwrap();
    assert_eq!(String::from_utf8(w.journal().last().unwrap().clone()).unwrap(), old);
}

/// D-072: whoever may make an alignment may accept it, also their own, and the record says who and what they are.
#[test]
fn an_agent_and_a_script_accept_and_are_named() {
    for (by, kind) in [(AGENT, "agent"), (SCRIPT, "script"), (PERSON, "human")] {
        let mut w = chain();
        let V::Obj(result) = w.adopt(&adoption(&w, 3), &by, AT).unwrap() else { panic!() };
        assert_eq!(
            (&result["adopted_by"], &result["adopted_by_kind"]),
            (&V::Str(by.principal.into()), &V::Str(kind.into()))
        );
        let shown = custody(&w, 3);
        assert_eq!((shown["kind"].as_str(), shown["adopted_by_kind"].as_str()), ("agent", kind));
        assert_eq!(blocks(&w, 0x13), vec![]);
        replays(&w);
    }
    // What a script makes is of a script, and never of an agent or a person.
    let mut w = Workspace::default();
    matrix(&mut w, 0, None, SCRIPT);
    assert_eq!(custody(&w, 0), is(&[("kind", "script"), ("principal", "uid:7")]));
    // It changes what a person made: that stays the person's, and the script is on record.
    matrix(&mut w, 1, None, PERSON);
    put(&mut w, 1, &key(0).to_string(), &SCRIPT);
    let shown = [("changed_by", "uid:7"), ("changed_by_kind", "script"), ("kind", "human"), ("principal", "qa-1")];
    assert_eq!(custody(&w, 1), is(&shown));
}

/// AC-6: the call of an agent runs, like every other one.
#[test]
fn an_agent_accepts_without_asking() {
    use fid_bus::{policy::projection::*, principal::ChannelKind};
    let defs = fid_align::runs::command_defs().unwrap();
    for d in &defs {
        assert!(!d.human_only, "{}", d.id);
        assert!(matches!(authorise_projection(ChannelKind::Mcp, d), Ok(Projected::Run)), "{}", d.id);
    }
    assert!(defs.iter().any(|d| format!("{}@{}", d.id, d.major) == ADOPT_ALIGNMENT));
}

/// The alignment that an agent makes active is the active one, and a read says who chose it.
#[test]
fn an_agents_choice_counts_and_has_its_name() {
    let mut w = chain();
    for (by, principal, kind) in [(&AGENT, "agent-1", "agent"), (&PERSON, "qa-1", "human")] {
        let p = json(&format!(r#"{{"alignment":"{}"}}"#, key(2)));
        w.execute_by(fid_align::SET_ACTIVE, None, &p, Some(by), &BTreeSet::new()).unwrap();
        assert_eq!(w.active(), Some(key(2)));
        assert_eq!(w.stamp_for_evaluation(true).unwrap().unwrap().warnings(), Vec::<&str>::new());
        let read = |n: u8| {
            let id = json(&format!(r#"{{"id":"{}"}}"#, key(n)));
            let V::Obj(o) = w.read(fid_align::GET_ALIGNMENT, &id).unwrap() else { panic!() };
            o.get("active_set_by").cloned()
        };
        assert_eq!(read(2), Some(json(&format!(r#"{{"kind":"{kind}","principal":"{principal}"}}"#))));
        assert_eq!(read(1), None);
    }
    replays(&w);
}

/// REQ-010: a frame has a maker too, and what is made with an agent's frame is not marked.
#[test]
fn a_frame_has_a_maker() {
    let nested = format!(r#""mode":"nested","parent_alignment":"{}","translate":[1,0,0]"#, key(1));
    let mut w = chain();
    frame_by(&mut w, 0x20, &nested, Some(&AGENT));
    locked(&mut w, 5, "f32");
    let mut used = w.clone();
    used.add_result(key(0x31), key(0x20)).unwrap();
    for k in [0x20, 5, 0x31] {
        assert_eq!(blocks(&used, k), [], "{k:x}");
    }
    assert_eq!(w.frame_marks(key(0x20))["warnings"], V::Arr(vec![]));
    let agent = [("kind", "agent"), ("principal", "agent-1"), ("session", "7")];
    assert_eq!(custody(&w, 0x20), is(&agent));
    let digest = w.frame_digest(key(0x20)).unwrap();
    let p = json(&format!(r#"{{"alignment":"{}","expected_digest":"{digest}"}}"#, key(0x20)));
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!(custody(&w, 0x20)["adopted_by"], "qa-1");
    replays(&w);
    // Moved, it has a content that nobody accepted.
    delete(&mut w, 1, "re_parent", Some(&PERSON));
    assert_eq!(custody(&w, 0x20), is(&agent));
    // An earlier version did not record who made a frame.
    let mut w = chain();
    frame_by(&mut w, 0x20, &nested, None);
    assert_eq!((custody(&w, 0x20), w.made_by(key(0x20))), (is(&[]), None));
}

/// A run of the time before D-072 says that nobody had accepted the frame of its locks. Its journal opens, and the
/// exact replay gives the same bytes.
#[test]
fn a_run_from_before_the_decision_replays_as_it_is() {
    let mut w = chain();
    frame_by(&mut w, 0x20, r#""mode":"nested","translate":[1,0,0]"#, Some(&AGENT));
    let before = w.clone();
    locked(&mut w, 5, "f32");
    let event = String::from_utf8(w.journal().last().unwrap().clone()).unwrap();
    assert!(!event.contains("lock_frame_adopted"));
    let V::Obj(mut o) = json(&event) else { panic!() };
    let Some(V::Obj(result)) = o.get_mut("result") else { panic!() };
    result.insert("lock_frame_adopted".into(), V::Bool(false));
    let old = fid_canon::to_canonical_bytes(&V::Obj(o)).unwrap();
    let (mut opened, mut exact) = (before.clone(), before);
    opened.restore_run(&old).unwrap();
    exact.replay_run(&old, &Sources::default()).unwrap();
    assert_eq!((exact.journal(), &exact.model), (opened.journal(), &opened.model));
    assert_eq!(exact.journal().last().unwrap(), &old);
}

/// The library asks nobody: what an agent saved, replaced or took away counts, and the recalled alignment is that of
/// whoever recalled it.
#[test]
fn a_saved_method_counts_whoever_saved_it() {
    let mut w = chain();
    save(&mut w, 0, "", &PERSON);
    matrix(&mut w, 4, None, AGENT);
    save(&mut w, 4, r#","replace":true"#, &AGENT);
    delete(&mut w, 4, "re_parent", Some(&AGENT));
    recall(&mut w, 0x20, PERSON);
    assert_eq!((custody(&w, 0x20), blocks(&w, 0x20)), (is(&[("kind", "human"), ("principal", "qa-1")]), vec![]));
    replays(&w);
}

fn frame(w: &mut Workspace, n: u8, how: &str) {
    frame_by(w, n, how, Some(&PERSON));
}
fn frame_by(w: &mut Workspace, n: u8, how: &str, by: Option<&Actor<'_>>) {
    let p = json(&format!(r#"{{"name":"f{n}",{how}}}"#));
    w.execute_by("align.create_frame@1", Some(key(n)), &p, by, &BTreeSet::new()).unwrap();
}
fn snapshot(w: &mut Workspace, n: u8, source: u8) {
    frame(w, n, &format!(r#""mode":"from_alignment","source":"{}""#, key(source)));
}
/// An alignment of a person with a turn locked in the frame `lock`.
fn locked(w: &mut Workspace, n: u8, lock: &str) {
    let pair = |a: [i32; 3]| format!(r#"{{"measured":{a:?},"reference":{a:?}}}"#);
    let pairs = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(pair).join(",");
    let run = format!(r#"{{"pairs":[{pairs}],"dof_locks":["rz"],"lock_frame":"{lock}"}}"#);
    w.run_solver(fid_align::RUN_POINT_PAIRS, Some(key(n)), &json(&run), &Sources::default(), PERSON).unwrap();
}

/// REQ-003: nothing unknown looks released, and a fit that is not finished blocks what was made from it, also when it
/// is changed or gone. The block says whether it is about the content that the alignment has now.
#[test]
fn an_unfinished_fit_blocks_whoever_made_it() {
    let mut w = Workspace::default();
    for (n, e) in chain().journal().iter().enumerate() {
        let e = String::from_utf8(e.clone()).unwrap();
        let e = if n == 3 { e.replace(r#""status":"ok""#, r#""status":"not_converged""#) } else { e };
        w.restore_run(e.as_bytes()).unwrap();
    }
    w.add_result(key(0x13), key(3)).unwrap();
    snapshot(&mut w, 0x20, 3);
    snapshot(&mut w, 0x21, 2);
    let found = |w: &Workspace, n: u8| {
        let all = w.release_block(key(n)).unwrap();
        all.iter().map(|b| (b.alignment, b.current, b.status)).collect::<Vec<_>>()
    };
    let bad = |current| vec![(key(3), current, AlignmentStatus::NotConverged)];
    assert_eq!((found(&w, 3), found(&w, 0x13), found(&w, 0x20)), (bad(true), bad(true), bad(true)));
    assert_eq!((found(&w, 2), found(&w, 0x21)), (vec![], vec![]));
    // Nobody can accept that away.
    for by in [&AGENT, &PERSON] {
        w.adopt(&adoption(&w, 3), by, AT).unwrap();
        assert_eq!(found(&w, 3), bad(true));
    }
    put(&mut w, 3, "root", &PERSON);
    assert_eq!(found(&w, 0x20), bad(false));
    delete(&mut w, 3, "re_parent", Some(&PERSON));
    assert_eq!((found(&w, 0x13), found(&w, 0x20)), (bad(false), bad(false)));
    assert_eq!(w.release_block(key(0x77)).unwrap_err().code, "not_found");
}

/// A fit that did not converge stays one when it becomes outdated, and in all that was moved out of it.
#[test]
fn outdated_does_not_hide_a_bad_fit() {
    let mut start = Workspace::default();
    matrix(&mut start, 0, None, PERSON);
    matrix(&mut start, 1, None, PERSON);
    matrix(&mut start, 2, Some(1), PERSON);
    let mut w = Workspace::default();
    for (n, e) in start.journal().iter().enumerate() {
        let e = String::from_utf8(e.clone()).unwrap();
        let e = if n == 1 { e.replace(r#""status":"ok""#, r#""status":"not_converged""#) } else { e };
        w.restore_run(e.as_bytes()).unwrap();
    }
    let bad = |w: &Workspace, n: u8| {
        let found = w.release_block(key(n)).unwrap();
        found.iter().map(|b| (b.alignment, b.status)).collect::<Vec<_>>()
    };
    let expected = [(key(1), AlignmentStatus::NotConverged)];
    assert_eq!((bad(&w, 1), bad(&w, 2)), (expected.to_vec(), expected.to_vec()));
    let mut changed = w.clone();
    changed
        .execute(SET_PARENT, None, &json(&format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(1), key(0))))
        .unwrap();
    assert_eq!(changed.model.get(&key(1)).unwrap().status(), AlignmentStatus::Outdated);
    assert_eq!((bad(&changed, 1), bad(&changed, 2)), (expected.to_vec(), expected.to_vec()));
    delete(&mut w, 1, "re_parent", Some(&PERSON));
    assert_eq!(bad(&w, 2), expected);
    // Adopting the numbers does not finish the fit.
    let p = adoption(&w, 2);
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!(bad(&w, 2), expected);
}

/// Deleting one alignment does not look at what has nothing to do with it.
#[test]
fn unrelated_frames_do_not_slow_a_deletion() {
    let mut w = chain();
    for n in 0..300u16 {
        let id = Uuid::parse(&format!("0190a3b2-0000-7000-8000-00000001{n:04x}")).unwrap();
        let p = format!(r#"{{"name":"g{n}","mode":"from_alignment","source":"{}"}}"#, key(0));
        w.execute("align.create_frame@1", Some(id), &json(&p)).unwrap();
    }
    let started = std::time::Instant::now();
    delete(&mut w, 3, "cascade", Some(&PERSON));
    let took = started.elapsed();
    assert!(took.as_millis() < 500, "{took:?}");
    eprintln!("300 frames: {took:?}");
}

/// A list of frames says `changed` also when a parent of the source has moved.
#[test]
fn a_frame_says_that_its_source_has_moved() {
    let mut w = chain();
    snapshot(&mut w, 0x20, 2);
    let state = |w: &Workspace| {
        let V::Obj(o) = w.list_frames(&json("{}")).unwrap() else { panic!() };
        let V::Arr(rows) = &o["frames"] else { panic!() };
        let V::Obj(row) = &rows[0] else { panic!() };
        row["source_state"].clone()
    };
    assert_eq!(state(&w), V::Str("current".into()));
    put(&mut w, 1, "root", &PERSON);
    assert_eq!(state(&w), V::Str("changed".into()));
    delete(&mut w, 2, "re_parent", Some(&PERSON));
    assert_eq!(state(&w), V::Str("deleted".into()));
}

fn save(w: &mut Workspace, n: u8, more: &str, by: &Actor<'_>) {
    let p = json(&format!(r#"{{"alignment":"{}","name":"jig"{more}}}"#, key(n)));
    w.save_alignment(&p, by, &|_| None).unwrap();
}
fn recall(w: &mut Workspace, n: u8, by: Actor<'_>) {
    let plan = w.plan_recall(&json(r#"{"name":"jig"}"#), &|_| vec![]).unwrap();
    w.recall(&plan, Some(key(n)), &Sources::default(), by).unwrap();
}

/// The event of every command names its caller, and opens with it.
#[test]
fn every_event_names_its_caller() {
    let mut w = chain();
    let p = json(&format!(r#"{{"name":"f","mode":"nested","parent_alignment":"{}"}}"#, key(1)));
    w.execute_by("align.create_frame@1", Some(key(0x30)), &p, Some(&AGENT), &BTreeSet::new()).unwrap();
    let p = json(&format!(r#"{{"alignment":"{}"}}"#, key(2)));
    w.execute_by(fid_align::SET_ACTIVE, None, &p, Some(&PERSON), &BTreeSet::new()).unwrap();
    save(&mut w, 0, "", &AGENT);
    let callers: Vec<_> = w.journal()[4..]
        .iter()
        .map(|e| String::from_utf8(e.clone()).unwrap())
        .map(|e| (e.contains("agent-1") && e.contains(r#""session":"7""#), e.contains("qa-1")))
        .collect();
    assert_eq!(callers, [(true, false), (false, true), (true, false)]);
    replays(&w);
}

/// REQ-009: where branches come together an adoption can meet another content, or no alignment. It counts as not given
/// then, and the project stays readable.
#[test]
fn an_adoption_of_another_content_is_not_given() {
    let mut w = chain();
    w.adopt(&adoption(&w, 3), &PERSON, AT).unwrap();
    let adopted = w.journal().last().unwrap().clone();
    let open = |change: &dyn Fn(&mut Workspace)| {
        let mut other = chain();
        change(&mut other);
        other.replay(&adopted).unwrap();
        other
    };
    let mut other = open(&|o| put(o, 3, &key(1).to_string(), &AGENT));
    let shown = custody(&other, 3);
    assert!(!shown.contains_key("adopted_by") && shown["adoption_not_given"].contains("qa-1"), "{shown:?}");
    replays(&other);
    // Accepted as it is now.
    other.adopt(&adoption(&other, 3), &AGENT, AT).unwrap();
    let shown = custody(&other, 3);
    assert!(shown["adopted_by"] == "agent-1" && !shown.contains_key("adoption_not_given"), "{shown:?}");
    replays(&other);

    let gone = open(&|o| delete(o, 3, "cascade", Some(&AGENT)));
    assert!(gone.model.get(&key(3)).is_none());
    replays(&gone);
}
