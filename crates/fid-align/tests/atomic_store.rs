//! The 3-2-1, matrix and point-pair commands store an alignment, its edges and its report together
//! or not at all, on a run and on a replay (`ALN.RPS.CLASSIC` AC-6, `ALN.XFM.MATRIX` AC-7,
//! `ALN.XFM.PAIRS` AC-6).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::hier::MAX_HIERARCHY_DEPTH;
use fid_align::matrix::{SetMatrixForm, SetMatrixParams};
use fid_align::model::MAX_ALIGNMENTS;
use fid_align::{
    replay_321, replay_point_pairs, replay_set_matrix, run_321, run_point_pairs, set_matrix, Alignment, AlignmentModel,
    PointPairInput, PrincipalKind, ResidualStore, Rps321Elements, Run321Mode, Run321Params, RunPointPairsParams,
};
use fid_align_solve::matrix::{MatrixOrder, TransformDirection};
use fid_align_solve::{Disposition, Entry, EntryKind, EntryRef, ReportBuilder, ResidualReport, SignedAxis};
use fid_canon::CValue;
use fid_dep::EdgeIndex;
use fid_geo_frame::FrameTree;
use fid_project::{Bits, IdService, Observation, ReplaySource};
use fid_uuid::Uuid;
use std::collections::BTreeSet;

#[derive(Default)]
struct Stores {
    model: AlignmentModel,
    edges: EdgeIndex,
    reports: ResidualStore,
}

#[derive(Clone, Copy, Debug)]
enum Command {
    Classic,
    Matrix,
    Pairs,
}

const COMMANDS: [Command; 3] = [Command::Classic, Command::Matrix, Command::Pairs];

struct Outcome {
    id: Uuid,
    report_id: Uuid,
    event: Vec<u8>,
    alignment_digest: String,
}

fn source(n: u128) -> ReplaySource {
    let per_id = |i: u128| {
        [Observation::NowMs(1_763_600_000_000 + i as u64), Observation::RandomBits(Bits::new(74, 0x100 + i).unwrap())]
    };
    ReplaySource::new((0..n).flat_map(per_id).collect::<Vec<_>>())
}

/// Runs the command; on refusal gives the error code.
fn run(command: Command, s: &mut Stores, ids: &mut IdService<'_>, parent: Option<Uuid>) -> Result<Outcome, String> {
    let (principal, principal_kind) = ("operator:alice".to_owned(), PrincipalKind::Human);
    match command {
        Command::Classic => {
            let params = Run321Params {
                mode: Run321Mode::ThreePoints { points: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] },
                primary_axis: SignedAxis::PosX,
                secondary_axis: SignedAxis::PosY,
                parent,
                principal,
                principal_kind,
            };
            let elements = Rps321Elements::new();
            run_321(&mut s.model, &mut s.edges, &mut s.reports, &elements, ids, &params)
                .map(|c| Outcome {
                    id: c.alignment.id(),
                    report_id: c.alignment.report().id,
                    event: c.event.to_canonical_bytes().unwrap(),
                    alignment_digest: c.alignment.digest().as_str().to_owned(),
                })
                .map_err(|e| e.code().to_owned())
        }
        Command::Matrix => {
            let entries = ["1", "0", "0", "2", "0", "1", "0", "3", "0", "0", "1", "4", "0", "0", "0", "1"];
            let params = SetMatrixParams {
                form: SetMatrixForm::Matrix4 {
                    entries: entries.map(str::to_owned),
                    order: MatrixOrder::RowMajor,
                    length_unit: "mm".to_owned(),
                    scale_declared: false,
                },
                direction: TransformDirection::DataToReference,
                source: "test".to_owned(),
                parent,
                principal,
                principal_kind,
            };
            set_matrix(&mut s.model, &mut s.edges, &mut s.reports, ids, &params)
                .map(|c| Outcome {
                    id: c.alignment.id(),
                    report_id: c.alignment.report().id,
                    event: c.event.to_canonical_bytes().unwrap(),
                    alignment_digest: c.alignment.digest().as_str().to_owned(),
                })
                .map_err(|e| e.code().to_owned())
        }
        Command::Pairs => {
            let pair = |p: [f64; 3]| PointPairInput { measured: p, reference: [p[0] + 0.5, p[1], p[2]], weight: None };
            let params = RunPointPairsParams {
                pairs: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(pair).to_vec(),
                dof_locks: Vec::new(),
                lock_frame: None,
                start_pose: None,
                parent,
                principal,
                principal_kind,
            };
            run_point_pairs(&mut s.model, &mut s.edges, &mut s.reports, &FrameTree::new(), ids, &params)
                .map(|c| Outcome {
                    id: c.alignment.id(),
                    report_id: c.alignment.report().id,
                    event: c.event.to_canonical_bytes().unwrap(),
                    alignment_digest: c.alignment.digest().as_str().to_owned(),
                })
                .map_err(|e| e.code().to_owned())
        }
    }
}

fn replay(command: Command, s: &mut Stores, event: &[u8]) -> Result<Uuid, String> {
    match command {
        Command::Classic => replay_321(&mut s.model, &mut s.edges, &mut s.reports, &Rps321Elements::new(), event)
            .map(|c| c.alignment.id())
            .map_err(|e| e.to_string()),
        Command::Matrix => replay_set_matrix(&mut s.model, &mut s.edges, &mut s.reports, event)
            .map(|c| c.alignment.id())
            .map_err(|e| e.to_string()),
        Command::Pairs => replay_point_pairs(&mut s.model, &mut s.edges, &mut s.reports, &FrameTree::new(), event)
            .map(|c| c.alignment.id())
            .map_err(|e| e.to_string()),
    }
}

fn some_report() -> ResidualReport {
    report_of(0.0)
}

fn another_report() -> ResidualReport {
    report_of(1e-3)
}

fn report_of(residual_m: f64) -> ResidualReport {
    let mut b = ReportBuilder::new();
    let entry = Entry {
        reference: EntryRef { input: 0, item: 0 },
        kind: EntryKind::Feature,
        residual_m,
        vector_m: None,
        weight: None,
    };
    b.push(entry, Disposition::Used).unwrap();
    b.finish().unwrap()
}

#[test]
fn a_divergent_replay_stores_nothing() {
    for command in COMMANDS {
        let (mut src, existing) = (source(1), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let done = run(command, &mut Stores::default(), &mut ids, None).unwrap();

        let altered = String::from_utf8(done.event.clone()).unwrap();
        let altered = altered.replace(&done.alignment_digest, &format!("sha256:{}", "0".repeat(64)));
        assert_ne!(altered.as_bytes(), done.event);
        let mut fresh = Stores::default();
        assert_eq!(replay(command, &mut fresh, altered.as_bytes()).unwrap_err(), "bad_params{replay_divergent}");
        assert!(fresh.model.is_empty() && fresh.reports.is_empty() && !fresh.edges.contains(&done.id), "{command:?}");
        // So the true event can still be replayed.
        assert_eq!(replay(command, &mut fresh, &done.event).unwrap(), done.id);
        assert_eq!((fresh.model.len(), fresh.reports.len()), (1, 1));
    }
}

/// The same alignment under another ID (the content digest does not cover the ID).
fn with_id(alignment: &Alignment, id: Uuid) -> Alignment {
    let CValue::Obj(mut element) = alignment.to_value() else { panic!("not an object") };
    element.insert("id".into(), CValue::Str(id.to_string()));
    Alignment::from_json(&fid_canon::to_canonical_bytes(&CValue::Obj(element)).unwrap()).unwrap()
}

#[test]
fn a_full_model_refuses_the_run_before_anything_is_stored() {
    let (mut src, existing) = (source(1), BTreeSet::new());
    let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
    let mut one = Stores::default();
    let id = run(Command::Matrix, &mut one, &mut ids, None).unwrap().id;
    let mut full = AlignmentModel::new();
    for i in 0..MAX_ALIGNMENTS {
        full.insert_stored(with_id(one.model.get(&id).unwrap(), Uuid::from_u128(i as u128 + 1))).unwrap();
    }
    for command in COMMANDS {
        let (mut src, existing) = (source(1), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let mut s = Stores { model: full.clone(), ..Stores::default() };
        assert_eq!(run(command, &mut s, &mut ids, None).err().unwrap(), "input_limit", "{command:?}");
        // The source holds one ID. The refused run did not draw it.
        let done = run(command, &mut Stores::default(), &mut ids, None).unwrap();

        assert!(replay(command, &mut s, &done.event).unwrap_err().starts_with("input_limit"), "{command:?}");
        assert!(s.reports.is_empty() && !s.edges.contains(&done.id) && s.model.len() == MAX_ALIGNMENTS);
    }
}

#[test]
fn a_full_report_store_refuses_the_run_before_anything_is_stored() {
    let report = some_report();
    let mut full = ResidualStore::new();
    for i in 0..MAX_ALIGNMENTS {
        full.insert(Uuid::from_u128(i as u128 + 1), report.clone()).unwrap();
    }
    for command in COMMANDS {
        let (mut src, existing) = (source(1), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let mut s = Stores { reports: full.clone(), ..Stores::default() };
        assert_eq!(run(command, &mut s, &mut ids, None).err().unwrap(), "input_limit");
        // The source holds one ID. The refused run did not draw it.
        let done = run(command, &mut Stores::default(), &mut ids, None).unwrap();

        assert!(replay(command, &mut s, &done.event).unwrap_err().starts_with("input_limit"));
        assert!(s.model.is_empty() && !s.edges.contains(&done.id), "{command:?}");
        // With room again, the same event replays.
        s.reports = ResidualStore::new();
        assert_eq!(replay(command, &mut s, &done.event).unwrap(), done.id);
    }
}

/// A replay may find its report already held, as after loading the reports of a project. The same
/// report is accepted, even when the store is full; another one under its ID is refused.
#[test]
fn a_replay_accepts_its_own_report_and_refuses_another_one() {
    for command in COMMANDS {
        let (mut src, existing) = (source(1), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let mut first = Stores::default();
        let done = run(command, &mut first, &mut ids, None).unwrap();

        let mut full = first.reports.clone();
        for i in 0..MAX_ALIGNMENTS - 1 {
            full.insert(Uuid::from_u128(i as u128 + 1), some_report()).unwrap();
        }
        assert_eq!(full.len(), MAX_ALIGNMENTS);
        let mut s = Stores { reports: full, ..Stores::default() };
        assert_eq!(replay(command, &mut s, &done.event).unwrap(), done.id, "{command:?}");

        let mut other = ResidualStore::new();
        other.insert(done.report_id, another_report()).unwrap();
        let mut s = Stores { reports: other, ..Stores::default() };
        assert!(replay(command, &mut s, &done.event).unwrap_err().starts_with("id_collision"), "{command:?}");
        assert!(s.model.is_empty() && !s.edges.contains(&done.id) && s.reports.len() == 1);
    }
}

#[test]
fn a_parent_at_the_depth_limit_is_refused() {
    for command in COMMANDS {
        let (mut src, existing) = (source(MAX_HIERARCHY_DEPTH as u128), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let mut s = Stores::default();
        let mut parent = None;
        for _ in 0..MAX_HIERARCHY_DEPTH {
            parent = Some(run(command, &mut s, &mut ids, parent).unwrap().id);
        }
        assert_eq!(run(command, &mut s, &mut ids, parent).err().unwrap(), "hierarchy_too_deep", "{command:?}");
        assert_eq!((s.model.len(), s.reports.len()), (MAX_HIERARCHY_DEPTH, MAX_HIERARCHY_DEPTH));
    }
}

/// No command makes such a chain, but a stored project could hold one.
#[test]
fn a_parent_below_the_depth_limit_is_refused() {
    for command in COMMANDS {
        let (mut src, existing) = (source(MAX_HIERARCHY_DEPTH as u128 + 2), BTreeSet::new());
        let mut ids = IdService::new(Uuid::from_u128(1), &mut src, &existing);
        let mut s = Stores::default();
        let top = run(command, &mut s, &mut ids, None).unwrap().id;
        let second = run(command, &mut s, &mut ids, Some(top)).unwrap().id;
        let first = run(command, &mut s, &mut ids, None).unwrap().id;
        let mut last = first;
        for _ in 1..MAX_HIERARCHY_DEPTH {
            last = run(command, &mut s, &mut ids, Some(last)).unwrap().id;
        }
        // Hang the whole chain under `top`: its first alignment takes the place of `second`.
        let mut model = AlignmentModel::new();
        for a in s.model.iter().filter(|a| a.id() != second) {
            let moved = if a.id() == first { with_id(s.model.get(&second).unwrap(), first) } else { a.clone() };
            model.insert_stored(moved).unwrap();
        }
        s.model = model;
        let before = (s.model.clone(), s.reports.len());
        assert_eq!(run(command, &mut s, &mut ids, Some(last)).err().unwrap(), "hierarchy_too_deep", "{command:?}");
        assert_eq!((s.model, s.reports.len()), before);
    }
}
