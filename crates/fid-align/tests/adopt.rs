//! ALN.MODEL.ADOPT: what an agent makes or changes is a proposal until a person adopts that content.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Sources},
    workspace::Workspace,
    AlignmentStatus, PrincipalKind, ProvenanceState, ADOPT_ALIGNMENT, SET_MATRIX, SET_PARENT,
};
use fid_canon::{parse, CValue as V};
use fid_uuid::Uuid;
use std::collections::BTreeSet;

const AGENT: Actor<'static> = Actor { principal: "agent-1", kind: PrincipalKind::Agent, session: Some(7) };
const PERSON: Actor<'static> = Actor { principal: "qa-1", kind: PrincipalKind::Human, session: None };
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
fn state(w: &Workspace, n: u8) -> ProvenanceState {
    w.model.get(&key(n)).unwrap().provenance().state()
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

/// AC-1 to AC-5.
#[test]
fn a_person_adopts_what_an_agent_made() {
    let mut w = chain();
    assert_eq!([0, 1, 2, 3].map(|n| state(&w, n).as_str()), ["human", "human", "human", "proposed"]);
    assert_eq!(w.custody(key(3)).unwrap().session, Some(7));
    assert_eq!((blocks(&w, 0x13), blocks(&w, 0x12)), (vec![key(3)], vec![]));

    // Refused: an agent, a stale digest, an unknown alignment, a digest that is none.
    let events = w.journal().len();
    let (good, before) = (adoption(&w, 3), w.model.clone());
    let refused = |w: &mut Workspace, p: &V, by: &Actor<'_>| w.adopt(p, by, AT).unwrap_err().code;
    assert_eq!(refused(&mut w, &good, &AGENT), "adopter_not_human");
    let stale = json(&format!(r#"{{"alignment":"{}","expected_digest":"sha256:{}"}}"#, key(3), "0".repeat(64)));
    assert_eq!(refused(&mut w, &stale, &PERSON), "digest_mismatch");
    let V::Obj(mut other) = good.clone() else { panic!() };
    other.insert("alignment".into(), V::Str(key(9).to_string()));
    assert_eq!(refused(&mut w, &V::Obj(other), &PERSON), "not_found");
    let bad = json(&format!(r#"{{"alignment":"{}","expected_digest":"x"}}"#, key(3)));
    assert_eq!(refused(&mut w, &bad, &PERSON), "invalid_params");
    assert_eq!((w.journal().len(), &w.model), (events, &before));

    let V::Obj(result) = w.adopt(&good, &PERSON, AT).unwrap() else { panic!() };
    assert_eq!((&result["state"], &result["adopted_by"]), (&V::Str("adopted".into()), &V::Str("qa-1".into())));
    assert_eq!((state(&w, 3), blocks(&w, 0x13)), (ProvenanceState::Adopted, vec![]));
    assert_eq!(w.journal().len(), events + 1);
    let event = String::from_utf8(w.journal().last().unwrap().clone()).unwrap();
    assert!(event.contains(ADOPT_ALIGNMENT) && event.contains("qa-1") && event.contains(AT), "{event}");
    assert_eq!(w.model.get(&key(3)).unwrap().digest(), before.get(&key(3)).unwrap().digest());

    put(&mut w, 3, &key(1).to_string(), &AGENT);
    assert_eq!((state(&w, 3), blocks(&w, 0x13)), (ProvenanceState::Proposed, vec![key(3)]));
    assert_eq!(w.custody(key(3)).unwrap().adopted, None);
    replays(&w);
}

/// REQ-001, REQ-002: who changes decides, and an adoption holds only for the content that was adopted.
#[test]
fn a_change_ends_an_adoption() {
    let mut w = chain();
    put(&mut w, 3, "root", &PERSON);
    assert_eq!(state(&w, 3).as_str(), "proposed", "a person's edit adopts nothing");
    let p = adoption(&w, 3);
    w.adopt(&p, &PERSON, AT).unwrap();
    put(&mut w, 3, &key(2).to_string(), &PERSON);
    assert_eq!(state(&w, 3).as_str(), "proposed", "the digest that was adopted is gone");
    // An agent moves an alignment of a person: the agent's proposal now.
    put(&mut w, 2, "root", &PERSON);
    assert_eq!(state(&w, 2).as_str(), "human");
    put(&mut w, 2, &key(1).to_string(), &AGENT);
    let from = w.model.get(&key(2)).unwrap().provenance();
    assert_eq!((from.state().as_str(), from.principal()), ("proposed", "agent-1"));
    assert_eq!(blocks(&w, 0x13), [key(2), key(3)]);
    replays(&w);
}

/// A deletion is no way round an adoption, neither for what moves up nor for a frame.
#[test]
fn a_deletion_adopts_nothing() {
    let mut w = chain();
    matrix(&mut w, 4, Some(3), PERSON);
    let frame = |w: &mut Workspace, n: u8, source: u8| {
        let p = format!(r#"{{"name":"f{n}","mode":"from_alignment","source":"{}"}}"#, key(source));
        w.execute_by("align.create_frame@1", Some(key(n)), &json(&p), Some(&PERSON), &BTreeSet::new()).unwrap();
    };
    frame(&mut w, 0x20, 3);
    frame(&mut w, 0x21, 2);
    assert_eq!((blocks(&w, 4), blocks(&w, 0x20), blocks(&w, 0x21)), (vec![key(3)], vec![key(3)], vec![]));
    delete(&mut w, 3, "re_parent", Some(&PERSON));
    assert_eq!((state(&w, 4).as_str(), blocks(&w, 4)), ("proposed", vec![key(3), key(4)]));
    assert_eq!((blocks(&w, 0x20), blocks(&w, 0x21)), (vec![key(3)], vec![]));
    // A result that was evaluated in it stays, and keeps what it was evaluated in.
    assert_eq!(blocks(&w, 0x13), [key(3)]);
    // Who adopts what moved up takes over what went into it.
    let p = adoption(&w, 4);
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!((blocks(&w, 4), blocks(&w, 0x20)), (vec![], vec![key(3)]));
    // A person deletes what a person made: nothing becomes a proposal.
    delete(&mut w, 1, "re_parent", Some(&PERSON));
    assert_eq!(state(&w, 2).as_str(), "human");
    // The same by an agent.
    delete(&mut w, 0, "re_parent", Some(&AGENT));
    assert_eq!(state(&w, 2).as_str(), "proposed");
    replays(&w);
    // An event from before callers were recorded.
    let mut old = chain();
    delete(&mut old, 3, "cascade", None);
    assert!(!String::from_utf8_lossy(old.journal().last().unwrap()).contains("actor"));
}

/// AC-6, the rule that the bus applies to a call from MCP: an agent can only ask a person.
#[test]
fn on_mcp_the_adoption_is_a_request() {
    use fid_bus::{policy::projection::*, principal::ChannelKind};
    let defs = fid_align::runs::command_defs().unwrap();
    let of = |id: &str| defs.iter().find(|d| format!("{}@{}", d.id, d.major) == id).unwrap();
    assert!(of(ADOPT_ALIGNMENT).human_only);
    let asked = authorise_projection(ChannelKind::Mcp, of(ADOPT_ALIGNMENT));
    assert!(matches!(asked, Ok(Projected::PendingRequest)));
    assert!(matches!(authorise_projection(ChannelKind::Mcp, of(SET_MATRIX)), Ok(Projected::Run)));
}

/// REQ-003: a frame that locks are named in counts, so does a bad status, and nothing unknown looks released.
#[test]
fn everything_behind_a_result_counts() {
    let mut w = chain();
    let p = format!(r#"{{"name":"axes","mode":"from_alignment","source":"{}"}}"#, key(3));
    w.execute_by("align.create_frame@1", Some(key(0x20)), &json(&p), Some(&PERSON), &BTreeSet::new()).unwrap();
    let pair = |a: [i32; 3]| format!(r#"{{"measured":{a:?},"reference":{a:?}}}"#);
    let pairs = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(pair).join(",");
    let run = format!(r#"{{"pairs":[{pairs}],"dof_locks":["rz"],"lock_frame":"axes"}}"#);
    w.run_solver(fid_align::RUN_POINT_PAIRS, Some(key(5)), &json(&run), &Sources::default(), PERSON).unwrap();
    assert_eq!((state(&w, 5).as_str(), blocks(&w, 5)), ("human", vec![key(3)]));
    assert_eq!(w.release_block(key(0x77)).unwrap_err().code, "not_found");

    let e = String::from_utf8(w.journal()[2].clone()).unwrap();
    let mut bad = Workspace::default();
    for (n, e) in [
        w.journal()[0].clone(),
        w.journal()[1].clone(),
        e.replace(r#""status":"ok""#, r#""status":"not_converged""#).into(),
    ]
    .iter()
    .enumerate()
    {
        bad.restore_run(e).unwrap();
        assert!(bad.model.get(&key(n as u8)).is_some());
    }
    let found = bad.release_block(key(2)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].proposed, found[0].status), (false, Some(AlignmentStatus::NotConverged)));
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

/// The frame that locks were named in is gone, or has another meaning: what went into the pose has not.
#[test]
fn what_a_lock_took_outlives_its_frame() {
    // A frame below the proposal, deleted with it.
    let mut w = chain();
    frame(&mut w, 0x20, &format!(r#""mode":"nested","parent_alignment":"{}""#, key(3)));
    locked(&mut w, 5, "f32");
    delete(&mut w, 3, "cascade", Some(&AGENT));
    assert!(w.frame(key(0x20)).is_none());
    assert_eq!((state(&w, 5).as_str(), blocks(&w, 5)), ("human", vec![key(3)]));
    // Another frame takes the name, from an alignment of a person.
    snapshot(&mut w, 0x21, 2);
    assert_eq!(blocks(&w, 5), [key(3)]);
    replays(&w);
    // The frame of the alignment itself, which nothing depends on.
    let mut w = chain();
    locked(&mut w, 5, &format!("alignment:{}", key(3)));
    delete(&mut w, 3, "cascade", Some(&AGENT));
    assert_eq!(blocks(&w, 5), [key(3)]);
    // A person can take over the pose with all that went into it.
    let p = adoption(&w, 5);
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!(blocks(&w, 5), []);
    replays(&w);
}

/// A proposal further back goes along when what stands between is deleted.
#[test]
fn a_proposal_further_back_goes_along() {
    let mut w = chain();
    snapshot(&mut w, 0x20, 3);
    locked(&mut w, 5, "f32");
    matrix(&mut w, 6, Some(5), PERSON);
    assert_eq!(blocks(&w, 6), [key(3)]);
    delete(&mut w, 5, "re_parent", Some(&PERSON));
    assert_eq!((state(&w, 6).as_str(), blocks(&w, 6)), ("proposed", vec![key(3), key(6)]));
    replays(&w);
}

/// An adoption is for one content. What was made from an earlier one is not adopted with it.
#[test]
fn an_adoption_does_not_reach_back() {
    let mut w = chain();
    snapshot(&mut w, 0x20, 3);
    locked(&mut w, 5, "f32");
    put(&mut w, 3, &key(1).to_string(), &AGENT);
    let p = adoption(&w, 3);
    w.adopt(&p, &PERSON, AT).unwrap();
    assert!(w.source_changed(key(0x20)).unwrap());
    assert_eq!((blocks(&w, 3), blocks(&w, 0x20), blocks(&w, 5)), (vec![], vec![key(3)], vec![key(3)]));
    replays(&w);
}

/// What is still there can be adopted later, also for a frame whose own source is deleted.
#[test]
fn a_block_goes_when_its_alignment_is_adopted() {
    let mut w = Workspace::default();
    matrix(&mut w, 1, None, AGENT);
    matrix(&mut w, 2, Some(1), PERSON);
    snapshot(&mut w, 0x20, 2);
    delete(&mut w, 2, "reject", Some(&PERSON));
    assert_eq!(blocks(&w, 0x20), [key(1)]);
    let p = adoption(&w, 1);
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!(blocks(&w, 0x20), []);
    // An edit that changes nothing ends no adoption.
    put(&mut w, 1, "root", &PERSON);
    assert_eq!(state(&w, 1).as_str(), "adopted");
    replays(&w);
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
    let expected = [(key(1), Some(AlignmentStatus::NotConverged))];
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

/// A snapshot is stored relative to its owner, so that what the owner was then is in it too.
#[test]
fn a_snapshot_has_what_its_owner_was() {
    let mut w = Workspace::default();
    matrix(&mut w, 1, None, AGENT);
    matrix(&mut w, 2, Some(1), PERSON);
    matrix(&mut w, 3, None, PERSON);
    let how = r#""mode":"from_alignment","source":"{s}","parent_alignment":"{p}""#;
    frame(&mut w, 0x20, &how.replace("{s}", &key(3).to_string()).replace("{p}", &key(2).to_string()));
    assert_eq!(blocks(&w, 0x20), [key(1)]);
    put(&mut w, 2, "root", &PERSON);
    assert_eq!(blocks(&w, 0x20), [key(1)], "the inverse of the proposal is in the frame");
    replays(&w);
}

/// An agent that moves an alignment away and back proposes it, but puts nothing in doubt that was made from
/// the content a person stands behind.
#[test]
fn a_content_that_a_person_accepted_stays_accepted() {
    let mut w = Workspace::default();
    matrix(&mut w, 1, None, PERSON);
    matrix(&mut w, 2, None, PERSON);
    snapshot(&mut w, 0x20, 1);
    w.add_result(key(0x31), key(1)).unwrap();
    put(&mut w, 1, &key(2).to_string(), &AGENT);
    put(&mut w, 1, "root", &AGENT);
    let found = w.release_block(key(1)).unwrap();
    assert_eq!((found[0].proposed, found[0].current), (true, true));
    assert_eq!((blocks(&w, 0x20), blocks(&w, 0x31)), (vec![], vec![key(1)]));
    // Deleted, the alignment blocks nothing: its last content was that person's.
    delete(&mut w, 1, "re_parent", Some(&AGENT));
    assert_eq!((blocks(&w, 0x20), blocks(&w, 0x31)), (vec![], vec![]));
}

/// A block about an earlier content says so: adopting the alignment again does not clear it.
#[test]
fn a_block_says_which_content_it_is_about() {
    let mut w = chain();
    snapshot(&mut w, 0x20, 3);
    assert!(w.release_block(key(0x20)).unwrap()[0].current);
    put(&mut w, 3, "root", &AGENT);
    let p = adoption(&w, 3);
    w.adopt(&p, &PERSON, AT).unwrap();
    let found = w.release_block(key(0x20)).unwrap();
    assert_eq!((found.len(), found[0].alignment, found[0].current), (1, key(3), false));
}

/// What was evaluated in a proposal and then used as an input goes along.
#[test]
fn an_input_brings_what_it_was_evaluated_in() {
    let mut w = chain();
    let measured = |n: usize| format!(r#"{{"element":"{}","index":{n}}}"#, key(0x13));
    let nominal = [[0, 0, 0], [1, 0, 0], [0, 1, 0]];
    let pairs: Vec<_> = nominal
        .iter()
        .enumerate()
        .map(|(n, p)| format!(r#"{{"measured":{},"reference":{p:?}}}"#, measured(n)))
        .collect();
    let points = nominal.map(|p| p.map(f64::from));
    let points = fid_geo_types::PointSet::from_points(fid_geo_types::FrameRef::from_bytes([0; 16]), &points).unwrap();
    let mut sources = Sources::default();
    let cloud = fid_align::rps_run::Cloud { digest: fid_geo_types::digest_point_set(&points).into(), points };
    sources.points.insert(key(0x13), std::sync::Arc::new(cloud));
    let run = json(&format!(r#"{{"pairs":[{}]}}"#, pairs.join(",")));
    w.run_solver(fid_align::runs::PICK_PAIRS, Some(key(5)), &run, &sources, PERSON).unwrap();
    snapshot(&mut w, 0x20, 5);
    assert_eq!((blocks(&w, 5), blocks(&w, 0x20)), (vec![key(3)], vec![key(3)]));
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

/// REQ-008: the library is no way around an adoption. An agent puts its own numbers in the place of a
/// person's definition and deletes the alignment they came from; a person recalls the name.
#[test]
fn a_definition_brings_who_made_it() {
    let mut w = chain();
    save(&mut w, 0, "", &PERSON);
    recall(&mut w, 0x20, PERSON);
    assert_eq!((state(&w, 0x20), blocks(&w, 0x20)), (ProvenanceState::Human, vec![]));

    matrix(&mut w, 4, None, AGENT);
    save(&mut w, 4, r#","replace":true"#, &AGENT);
    delete(&mut w, 4, "cascade", Some(&AGENT));
    recall(&mut w, 0x21, PERSON);
    assert_eq!((state(&w, 0x21), blocks(&w, 0x21)), (ProvenanceState::Proposed, vec![key(4), key(0x21)]));
    // What was recalled before is not in doubt.
    assert_eq!(blocks(&w, 0x20), vec![]);

    // Saved again by the person, the numbers are still the agent's, until the person adopts them.
    save(&mut w, 0x21, r#","replace":true"#, &PERSON);
    recall(&mut w, 0x22, PERSON);
    assert_eq!((state(&w, 0x22), blocks(&w, 0x22)), (ProvenanceState::Proposed, vec![key(4), key(0x21), key(0x22)]));
    w.adopt(&adoption(&w, 0x21), &PERSON, AT).unwrap();
    assert_eq!(blocks(&w, 0x21), vec![]);
    recall(&mut w, 0x23, PERSON);
    assert_eq!((state(&w, 0x23), blocks(&w, 0x23)), (ProvenanceState::Human, vec![]));
    replays(&w);
}

/// REQ-008: a name that an agent gave to a person's alignment is the agent's choice.
#[test]
fn an_agent_does_not_choose_for_a_person() {
    let mut w = chain();
    save(&mut w, 0, "", &AGENT);
    recall(&mut w, 0x20, PERSON);
    assert_eq!((state(&w, 0x20), blocks(&w, 0x20)), (ProvenanceState::Proposed, vec![key(0), key(0x20)]));
    // The same definition from a person is the same promise, and that person makes it.
    save(&mut w, 0, r#","replace":true"#, &PERSON);
    recall(&mut w, 0x21, PERSON);
    assert_eq!(blocks(&w, 0x21), vec![]);
    recall(&mut w, 0x22, AGENT);
    assert_eq!(blocks(&w, 0x22), vec![key(0x22)]);
    replays(&w);
}

/// REQ-008: a definition holds no result, so a bad fit it was saved from does not count, and an event of an
/// earlier build, which does not say who saved it, gives nobody.
#[test]
fn a_definition_without_a_saver_counts_as_a_proposal() {
    let mut w = chain();
    save(&mut w, 0, "", &PERSON);
    let mut old = Workspace::default();
    for e in w.journal() {
        let V::Obj(mut o) = parse(e).unwrap() else { panic!() };
        if o.contains_key("definition") {
            assert!(o.remove("actor").is_some());
            old.replay(&fid_canon::to_canonical_bytes(&V::Obj(o)).unwrap()).unwrap();
        } else {
            old.restore_run(e).unwrap();
        }
    }
    recall(&mut old, 0x20, PERSON);
    assert_eq!((state(&old, 0x20), blocks(&old, 0x20)), (ProvenanceState::Proposed, vec![key(0), key(0x20)]));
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

/// Where branches come together an adoption can meet another content, or no alignment. It counts as not given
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
    assert_eq!((state(&other, 3), blocks(&other, 0x13)), (ProvenanceState::Proposed, vec![key(3)]));
    let custody = other.custody(key(3)).unwrap().clone();
    assert_eq!((custody.adopted, custody.lapsed.map(|a| a.by)), (None, Some("qa-1".to_string())));
    replays(&other);
    // A person looks at the content it has, and that counts.
    other.adopt(&adoption(&other, 3), &PERSON, AT).unwrap();
    // The result stays blocked: it was evaluated in the content that nobody stands behind.
    assert_eq!(blocks(&other, 0x13), vec![key(3)]);
    assert_eq!((blocks(&other, 3), other.custody(key(3)).unwrap().lapsed.as_ref()), (vec![], None));
    replays(&other);

    let gone = open(&|o| delete(o, 3, "cascade", Some(&AGENT)));
    assert!(gone.model.get(&key(3)).is_none());
    replays(&gone);

    // An adoption that is not a person's is refused as before.
    let text = String::from_utf8(adopted.clone()).unwrap();
    let forged = text.replace(r#""kind":"human""#, r#""kind":"agent""#);
    assert_ne!(forged, text);
    assert_eq!(chain().replay(forged.as_bytes()).unwrap_err().code, "adopter_not_human");
}

/// A frame counts like an alignment: an agent's blocks what was made with it until a person adopts it.
#[test]
fn a_frame_has_a_maker() {
    let nested = |of: u8| format!(r#""mode":"nested","parent_alignment":"{}","translate":[1,0,0]"#, key(of));
    let row = |w: &Workspace| {
        let V::Obj(o) = w.list_frames(&json("{}")).unwrap() else { panic!() };
        let V::Arr(rows) = &o["frames"] else { panic!() };
        let V::Obj(row) = rows[0].clone() else { panic!() };
        let V::Obj(custody) = row["custody"].clone() else { panic!() };
        let warned = row["warnings"] == V::Arr(vec![V::Str("frame_not_adopted".into())]);
        (custody["state"].clone(), warned, row["digest"].clone())
    };
    let adopted = |w: &mut Workspace| {
        let V::Str(digest) = row(w).2 else { panic!() };
        let p = json(&format!(r#"{{"alignment":"{}","expected_digest":"{digest}"}}"#, key(0x20)));
        w.adopt(&p, &PERSON, AT).unwrap();
    };
    let is = |state: &str, warned: bool| (V::Str(state.into()), warned);
    let shown = |w: &Workspace| (row(w).0, row(w).1);

    let mut w = chain();
    frame_by(&mut w, 0x20, &nested(1), Some(&AGENT));
    locked(&mut w, 5, "f32");
    w.add_result(key(0x31), key(0x20)).unwrap();
    assert_eq!(shown(&w), is("proposed", true));
    for k in [0x20, 5, 0x31] {
        assert_eq!(blocks(&w, k), [key(0x20)], "{k:x}");
    }
    let event = String::from_utf8(w.journal().last().unwrap().clone()).unwrap();
    assert!(event.contains(r#""lock_frame_adopted":false"#), "the run says so");
    adopted(&mut w);
    assert_eq!(shown(&w), is("adopted", false));
    for k in [0x20, 5, 0x31] {
        assert_eq!(blocks(&w, k), [], "{k:x}");
    }
    // Moved out of a parent that a person made, it is still what the person adopted. Out of a proposal, not.
    let mut w = chain();
    frame_by(&mut w, 0x20, &nested(1), Some(&AGENT));
    adopted(&mut w);
    delete(&mut w, 1, "re_parent", Some(&AGENT));
    assert_eq!((shown(&w), blocks(&w, 0x20)), (is("adopted", false), vec![]));
    replays(&w);

    // A person's frame below a proposal is a person's; the proposal blocks. Deleted, it still does.
    let mut w = chain();
    frame_by(&mut w, 0x20, &nested(3), Some(&PERSON));
    assert_eq!((shown(&w), blocks(&w, 0x20)), (is("human", false), vec![key(3)]));
    delete(&mut w, 3, "re_parent", Some(&PERSON));
    assert_eq!((shown(&w), blocks(&w, 0x20)), (is("human", false), vec![key(3)]));
    // The person can take over the place it has now.
    adopted(&mut w);
    assert_eq!((shown(&w), blocks(&w, 0x20)), (is("adopted", false), vec![]));
    replays(&w);

    // An earlier version did not record who made a frame.
    let mut w = chain();
    frame_by(&mut w, 0x20, &nested(1), None);
    locked(&mut w, 5, "f32");
    assert_eq!((shown(&w), blocks(&w, 5)), (is("not_known", true), vec![key(0x20)]));
    let event = String::from_utf8(w.journal().last().unwrap().clone()).unwrap();
    assert!(!event.contains("lock_frame_adopted"), "an old run replays as it is");
}

fn save_as(w: &mut Workspace, n: u8, name: &str, by: &Actor<'_>) {
    let p = json(&format!(r#"{{"alignment":"{}","name":"{name}","replace":true}}"#, key(n)));
    w.save_alignment(&p, by, &|_| None).unwrap();
}
fn recall_as(w: &mut Workspace, n: u8, name: &str, by: Actor<'_>) {
    let plan = w.plan_recall(&json(&format!(r#"{{"name":"{name}"}}"#)), &|_| vec![]).unwrap();
    w.recall(&plan, Some(key(n)), &Sources::default(), by).unwrap();
}

/// REQ-008: an agent that puts back what a person has replaced has chosen, though the person had once saved the
/// same. What the person recalled before stays sound.
#[test]
fn an_agent_does_not_undo_a_replacement() {
    let mut w = chain();
    matrix(&mut w, 5, None, PERSON);
    save_as(&mut w, 0, "jig", &PERSON);
    recall_as(&mut w, 0x20, "jig", PERSON);
    save_as(&mut w, 5, "jig", &PERSON);
    save_as(&mut w, 0, "jig", &AGENT);
    recall_as(&mut w, 0x21, "jig", PERSON);
    assert_eq!((state(&w, 0x21), blocks(&w, 0x21)), (ProvenanceState::Proposed, vec![key(0), key(0x21)]));
    assert_eq!((state(&w, 0x20), blocks(&w, 0x20)), (ProvenanceState::Human, vec![]));
    replays(&w);
}

/// REQ-008: a definition names its parent by a name, and who gives that name to another alignment chooses the
/// place of all that is recalled below it.
#[test]
fn who_names_the_parent_counts() {
    for alias in [false, true] {
        let mut w = chain();
        matrix(&mut w, 5, None, PERSON);
        save_as(&mut w, 0, "base", &PERSON);
        if alias {
            // It comes before the name of the person, so that the child is saved below it.
            save_as(&mut w, 0, "a", &AGENT);
        }
        save_as(&mut w, 1, "child", &PERSON);
        if !alias {
            recall_as(&mut w, 0x20, "child", PERSON);
            assert_eq!((state(&w, 0x20), blocks(&w, 0x20)), (ProvenanceState::Human, vec![]));
        }
        save_as(&mut w, 5, if alias { "a" } else { "base" }, &AGENT);
        recall_as(&mut w, 0x21, "child", PERSON);
        assert_eq!(w.model.get(&key(0x21)).unwrap().parent().unwrap().id, key(5));
        assert_eq!((state(&w, 0x21), blocks(&w, 0x21)), (ProvenanceState::Proposed, vec![key(5), key(0x21)]));
        // Who names the parent in the call has chosen it.
        let p = json(&format!(r#"{{"name":"child","parent":"{}"}}"#, key(5)));
        let plan = w.plan_recall(&p, &|_| vec![]).unwrap();
        w.recall(&plan, Some(key(0x22)), &Sources::default(), PERSON).unwrap();
        assert_eq!((state(&w, 0x22), blocks(&w, 0x22)), (ProvenanceState::Human, vec![]));
        replays(&w);
    }
}

/// REQ-008: only the parameters are in a definition. That the alignment it was saved from is no good fit says
/// nothing about a run on other data.
#[test]
fn a_definition_does_not_bring_the_result_of_its_source() {
    let mut start = Workspace::default();
    matrix(&mut start, 0, None, PERSON);
    let mut w = Workspace::default();
    let e = String::from_utf8(start.journal()[0].clone()).unwrap();
    w.restore_run(e.replace(r#""status":"ok""#, r#""status":"not_converged""#).as_bytes()).unwrap();
    save_as(&mut w, 0, "bad", &PERSON);
    recall_as(&mut w, 0x20, "bad", PERSON);
    assert_eq!((blocks(&w, 0), blocks(&w, 0x20)), (vec![key(0)], vec![]));
}

/// REQ-008: two alignments of a person stand for a parent's name, so a recall below it asks which. An agent that
/// takes one of them away has chosen the other one.
#[test]
fn an_agent_does_not_narrow_the_choice() {
    let two = || {
        let mut w = chain();
        save_as(&mut w, 0, "base", &PERSON);
        recall_as(&mut w, 0x20, "base", PERSON);
        save_as(&mut w, 1, "child", &PERSON);
        assert!(w.plan_recall(&json(r#"{"name":"child"}"#), &|_| vec![]).is_err());
        w
    };
    let alias = |w: &mut Workspace, by: &Actor<'_>| save_as(w, 0, "a", by);
    let gone = |w: &mut Workspace, by: &Actor<'_>| delete(w, 0, "re_parent", Some(by));
    for narrow in [&alias as &dyn Fn(&mut Workspace, &Actor<'_>), &gone] {
        for (by, state_now) in [(&AGENT, ProvenanceState::Proposed), (&PERSON, ProvenanceState::Human)] {
            let mut w = two();
            narrow(&mut w, by);
            recall_as(&mut w, 0x21, "child", PERSON);
            assert_eq!(w.model.get(&key(0x21)).unwrap().parent().unwrap().id, key(0x20));
            assert_eq!(state(&w, 0x21), state_now, "{}", by.principal);
            assert_eq!(blocks(&w, 0x21).is_empty(), by.kind == PrincipalKind::Human);
            // The definition itself is still the person's.
            recall_as(&mut w, 0x22, "base", PERSON);
            assert_eq!(state(&w, 0x22), ProvenanceState::Human);
            delete(&mut w, 0x22, "reject", Some(&PERSON));
            // A person who gives the name again has chosen.
            save_as(&mut w, 0x20, "base", &PERSON);
            recall_as(&mut w, 0x23, "child", PERSON);
            assert_eq!((state(&w, 0x23), blocks(&w, 0x23)), (ProvenanceState::Human, vec![]));
            replays(&w);
        }
    }
}

/// REQ-008: an agent that takes away what it had made itself has chosen nothing: what stands is what stood before.
#[test]
fn an_agent_may_tidy_up_after_itself() {
    let mut w = chain();
    save_as(&mut w, 0, "base", &PERSON);
    save_as(&mut w, 1, "child", &PERSON);
    recall_as(&mut w, 0x20, "base", AGENT);
    delete(&mut w, 0x20, "reject", Some(&AGENT));
    recall_as(&mut w, 0x21, "child", PERSON);
    assert_eq!((state(&w, 0x21), blocks(&w, 0x21)), (ProvenanceState::Human, vec![]));
    delete(&mut w, 0x21, "reject", Some(&PERSON));

    // One of a person that the agent has changed first is not its own.
    recall_as(&mut w, 0x22, "base", PERSON);
    put(&mut w, 0x22, &key(2).to_string(), &AGENT);
    delete(&mut w, 0x22, "reject", Some(&AGENT));
    recall_as(&mut w, 0x23, "child", PERSON);
    assert_eq!(state(&w, 0x23), ProvenanceState::Proposed);
    replays(&w);
}

/// REQ-008: a person had a part in an alignment that is a proposal too: recalled from what an agent had saved, or put
/// elsewhere. An agent that takes it away has narrowed the choice.
#[test]
fn a_proposal_of_a_person_is_no_agents_own() {
    for recalled in [true, false] {
        let mut w = chain();
        if recalled {
            save_as(&mut w, 0, "base", &AGENT);
            recall_as(&mut w, 0x20, "base", PERSON);
        }
        save_as(&mut w, 0, "base", &PERSON);
        save_as(&mut w, 1, "child", &PERSON);
        if !recalled {
            recall_as(&mut w, 0x20, "base", AGENT);
            put(&mut w, 0x20, &key(2).to_string(), &PERSON);
        }
        assert_eq!(state(&w, 0x20), ProvenanceState::Proposed);
        assert!(w.plan_recall(&json(r#"{"name":"child"}"#), &|_| vec![]).is_err());
        delete(&mut w, 0x20, "reject", Some(&AGENT));
        recall_as(&mut w, 0x21, "child", PERSON);
        assert_eq!(state(&w, 0x21), ProvenanceState::Proposed, "{recalled}");
        replays(&w);
    }
}

/// REQ-003: what a frame was taken from is known after the frames in between are gone, and an adoption is shown only
/// while nothing unadopted came in after it.
#[test]
fn a_frame_remembers_the_frames_behind_it() {
    let shown = |w: &Workspace, n: u8| {
        let marks = w.frame_marks(key(n));
        let V::Obj(custody) = &marks["custody"] else { panic!() };
        (custody["state"].clone(), marks["warnings"] == V::Arr(vec![V::Str("frame_not_adopted".into())]))
    };
    let is = |state: &str, warned: bool| (V::Str(state.into()), warned);
    // The snapshot of a person stands in a frame of the agent, which goes with the alignment below it.
    let mut w = chain();
    frame_by(
        &mut w,
        0x20,
        &format!(r#""mode":"nested","parent_alignment":"{}","translate":[1,0,0]"#, key(1)),
        Some(&AGENT),
    );
    let taken = format!(r#""mode":"from_alignment","source":"{}","parent_frame":"{}""#, key(0), key(0x20));
    frame_by(&mut w, 0x21, &taken, Some(&PERSON));
    assert_eq!((shown(&w, 0x21), blocks(&w, 0x21)), (is("human", true), vec![key(0x20)]));
    delete(&mut w, 1, "cascade", Some(&PERSON));
    assert!(w.frame(key(0x20)).is_none());
    assert_eq!((shown(&w, 0x21), blocks(&w, 0x21)), (is("human", true), vec![key(0x20)]));
    replays(&w);

    // Adopted in a proposal and moved out of it, it has a place that nobody has looked at.
    let mut w = chain();
    frame_by(
        &mut w,
        0x20,
        &format!(r#""mode":"nested","parent_alignment":"{}","translate":[1,0,0]"#, key(3)),
        Some(&AGENT),
    );
    let digest = w.frame_digest(key(0x20)).unwrap();
    let p = json(&format!(r#"{{"alignment":"{}","expected_digest":"{digest}"}}"#, key(0x20)));
    w.adopt(&p, &PERSON, AT).unwrap();
    assert_eq!((shown(&w, 0x20), blocks(&w, 0x20)), (is("adopted", false), vec![key(3)]));
    delete(&mut w, 3, "re_parent", Some(&AGENT));
    assert_eq!((shown(&w, 0x20), blocks(&w, 0x20)), (is("proposed", false), vec![key(3)]));
    replays(&w);
}
