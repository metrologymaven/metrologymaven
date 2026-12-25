//! Acceptance tests of `RPT.BALLOON.SHEET.CARRY` (AC-1..AC-4) over the real drawing store and
//! the real balloon register. Expected balloons come from the Python oracle
//! `fixtures/rpt/balloon/carry_two_revs/make_fixtures.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_gdt::chars::dprof::CharId;
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::Uuid;
use fid_replay::ReplayOutcome;
use fid_report::balloon::register::{
    self, AddBalloonParams, Balloon, BalloonEvent, BalloonRegister, MoveBalloonParams, RegisterEnv, RegisterSink,
};
use fid_report::balloon::sheet::{
    self, add_drawing_balloon, carry_drawing_balloon, command_defs, execute_carry, AddDrawingParams, BalloonId,
    BalloonSink, BalloonView, CarryError, CarryParams, CarryResult, DeterministicV7Gen, DrawingEvent, DrawingRevId,
    DrawingStore, ImportEnv, MemoryDrawingBlobs, NotCarriedReason, RevisionId, SetSizeParams, SheetError, SheetId,
    SheetInfo, SheetPoint, SinkError, SizeSpec, UuidV7Gen, CARRY_DRAWING_BALLOON,
};

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities here")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

// ------------------------------------------------------------------ fixture access

fn fixtures(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)
}

fn fixture() -> CValue {
    parse(&std::fs::read(fixtures("rpt/balloon/carry_two_revs/carry_two_revs.json")).unwrap()).unwrap()
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    match v {
        CValue::Obj(m) => m.get(k).unwrap_or_else(|| panic!("missing key {k}")),
        _ => panic!("not an object looking for {k}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("not a string: {other:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("not an array: {other:?}"),
    }
}

fn num<T: std::str::FromStr>(v: &CValue) -> T {
    st(v).parse().unwrap_or_else(|_| panic!("not a number: {v:?}"))
}

fn point(v: &CValue) -> SheetPoint {
    SheetPoint::new(num(&arr(v)[0]), num(&arr(v)[1]))
}

/// A balloon without its ID: number, sheet index, characteristic, anchor, label, zone.
type Row = (u32, usize, String, SheetPoint, SheetPoint, Option<String>);

fn row(v: &CValue) -> Row {
    let zone = match get(v, "zone") {
        CValue::Null => None,
        z => Some(st(z).to_string()),
    };
    let char = st(get(v, "characteristic")).to_string();
    (num(get(v, "number")), num(get(v, "sheet")), char, point(get(v, "anchor")), point(get(v, "label")), zone)
}

// ------------------------------------------------------------------ the project under test

fn part(seq: u8) -> RevisionId {
    let b = [0x01, 0x93, 0, 0, 0, 0xab, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, seq];
    RevisionId::new(Uuid::from_bytes(b)).unwrap()
}

struct Project {
    store: DrawingStore,
    register: BalloonRegister,
    chars: BTreeSet<CharId>,
    ids: DeterministicV7Gen,
    blobs: MemoryDrawingBlobs,
    imported: u32,
}

impl Project {
    /// The fixture's source revision with its ten balloons, and the ID of that revision.
    fn new(fx: &CValue) -> (Project, DrawingRevId) {
        let rows: Vec<Row> = arr(get(fx, "balloons")).iter().map(row).collect();
        let mut p = Project {
            store: DrawingStore::new(),
            register: BalloonRegister::new(),
            chars: rows.iter().map(|r| CharId::parse(&r.2).unwrap()).collect(),
            ids: DeterministicV7Gen::new(1_760_000_000_000),
            blobs: MemoryDrawingBlobs::new(),
            imported: 0,
        };
        let from = p.import("root://carry/rev_b.pdf", part(1));
        for r in rows {
            p.add(from, r);
        }
        (p, from)
    }

    fn import(&mut self, file: &str, part_rev: RevisionId) -> DrawingRevId {
        let mut roots = RootSet::new();
        for (id, rel) in [("carry", "rpt/balloon/carry_two_revs"), ("draw", "io/reg/plugin/draw")] {
            roots.insert(RootId::new(id).unwrap(), RootAccess::Import, fixtures(rel));
        }
        self.imported += 1;
        let params = AddDrawingParams {
            part_rev,
            file: file.to_string(),
            drawing_number: "D-100".to_string(),
            revision_label: format!("R{}", self.imported),
            title: None,
            dry_run: false,
        };
        let mut env =
            ImportEnv { roots: &roots, principal: Principal::Agent, blobs: &mut self.blobs, ids: &mut self.ids };
        add_drawing_balloon(&mut self.store, &mut env, &params).unwrap().drawing_rev.id
    }

    fn sheets(&self, rev: DrawingRevId) -> Vec<SheetId> {
        self.store.get_revision(rev).unwrap().sheets.clone()
    }

    fn add(&mut self, rev: DrawingRevId, r: Row) -> BalloonId {
        let params = AddBalloonParams {
            drawing_rev: rev,
            sheet: self.sheets(rev)[r.1],
            characteristic: CharId::parse(&r.2).unwrap(),
            anchor: r.3,
            label: r.4,
            number: Some(r.0),
            insert: false,
            zone: r.5,
        };
        let env = RegisterEnv { sheets: &self.store, chars: &self.chars };
        self.register.add_balloon(&env, &mut self.ids, &params).unwrap().id
    }

    fn carry(&mut self, p: &CarryParams) -> Result<CarryResult, CarryError> {
        let mut sink = RegisterSink { register: &mut self.register, chars: &self.chars };
        carry_drawing_balloon(&mut self.store, &mut sink, &mut self.ids, p)
    }

    fn rows(&self, rev: DrawingRevId) -> Vec<Row> {
        let sheets = self.sheets(rev);
        let of = |b: Balloon| {
            let zone = b.zone.map(|z| z.untrusted_value().as_str().to_string());
            let index = sheets.iter().position(|s| *s == b.sheet).unwrap();
            (b.number, index, b.characteristic.as_str().to_string(), b.anchor, b.label, zone)
        };
        self.register.list(rev).into_iter().map(of).collect()
    }

    /// Everything a failed command must leave alone.
    fn state(&self) -> (Vec<CValue>, BalloonRegister) {
        (
            sheet::list_drawing_balloon(&self.store, &sheet::ListDrawingParams { part_rev: None })
                .iter()
                .map(|r| r.to_value())
                .chain(self.store.journal().iter().map(DrawingEvent::to_value))
                .collect(),
            self.register.clone(),
        )
    }

    /// Replays both projections from the wire form of their events and compares the result.
    fn assert_replays(&self) {
        let events: Vec<DrawingEvent> =
            self.store.journal().iter().map(|e| DrawingEvent::from_value(&e.to_value()).unwrap()).collect();
        assert_eq!(events, self.store.journal());
        let drawings = sheet::replay_exact(&events, &self.blobs);
        assert_eq!((drawings.outcome, drawings.first_mismatch), (ReplayOutcome::Identical, None));

        let events: Vec<BalloonEvent> =
            self.register.journal().iter().map(|e| BalloonEvent::from_value(&e.to_value()).unwrap()).collect();
        assert_eq!(events, self.register.journal());
        let env = RegisterEnv { sheets: &drawings.store, chars: &self.chars };
        let balloons = register::replay_exact(&events, &env);
        assert_eq!((balloons.outcome, balloons.first_mismatch), (ReplayOutcome::Identical, None));
        assert_eq!(balloons.register, self.register);

        let replayed = Project {
            store: drawings.store,
            register: balloons.register,
            chars: self.chars.clone(),
            ids: self.ids.clone(),
            blobs: self.blobs.clone(),
            imported: 0,
        };
        assert_eq!(replayed.state(), self.state());
    }
}

fn params(from: DrawingRevId, to: DrawingRevId) -> CarryParams {
    CarryParams { from, to, sheet_map: None, dry_run: false }
}

fn target_invalid(reason: &'static str) -> Result<CarryResult, CarryError> {
    Err(CarryError::TargetInvalid { reason })
}

// ------------------------------------------------------------------ AC-1, AC-2, AC-4

/// Every scenario of the oracle: balloons on the target, balloons left behind, predecessors,
/// an unchanged source, one event, and exact replay.
#[test]
fn ac1_ac2_ac4_oracle_scenarios() {
    let fx = fixture();
    for sc in arr(get(&fx, "scenarios")) {
        let name = st(get(sc, "name"));
        let (mut p, from) = Project::new(&fx);
        let target = st(get(sc, "target"));
        let to = p.import(&format!("root://carry/{target}.pdf"), part(1));
        // The imported sheets have the sizes the oracle worked with.
        for (rev, file) in [(from, "rev_b"), (to, target)] {
            let sizes: Vec<(i64, i64)> = p.sheets(rev).iter().map(|s| p.store.bounds(*s).unwrap()).collect();
            let want: Vec<(i64, i64)> =
                arr(get(get(&fx, "sheets"), file)).iter().map(|s| (num(&arr(s)[0]), num(&arr(s)[1]))).collect();
            assert_eq!(sizes, want, "{name}: {file}");
        }
        let (old, new) = (p.sheets(from), p.sheets(to));
        let sheet_map = match get(sc, "sheet_map") {
            CValue::Null => None,
            pairs => Some(
                arr(pairs)
                    .iter()
                    .map(|x| (old[num::<usize>(&arr(x)[0])], new[num::<usize>(&arr(x)[1])]))
                    .collect::<Vec<_>>(),
            ),
        };
        let source = p.register.list(from);
        let source_rev = p.store.get_revision(from).unwrap().clone();
        let by_number: BTreeMap<u32, BalloonId> = source.iter().map(|b| (b.number, b.id)).collect();
        let journals = (p.store.journal().len(), p.register.journal().len());

        let res = p.carry(&CarryParams { sheet_map, ..params(from, to) }).unwrap();

        assert!(res.committed);
        let want: Vec<Row> = arr(get(sc, "carried")).iter().map(row).collect();
        assert_eq!(p.rows(to), want, "{name}: balloons on the target");
        let want_left: Vec<(BalloonId, &str)> = arr(get(sc, "not_carried"))
            .iter()
            .map(|x| (by_number[&num(get(x, "number"))], st(get(x, "reason"))))
            .collect();
        let left: Vec<(BalloonId, &str)> = res.not_carried.iter().map(|(id, why)| (*id, why.as_str())).collect();
        assert_eq!(left, want_left, "{name}: not carried");

        // The result pairs each source balloon with its copy, by number (REQ-001), and the
        // target revision keeps the same pairs (REQ-002).
        let pairs: Vec<(BalloonId, BalloonId)> =
            p.register.list(to).iter().map(|b| (by_number[&b.number], b.id)).collect();
        assert_eq!(res.carried, pairs, "{name}: pairs");
        let predecessors: BTreeMap<BalloonId, BalloonId> = pairs.iter().map(|(a, b)| (*b, *a)).collect();
        assert_eq!(p.store.get_revision(to).unwrap().carried_from, predecessors, "{name}: carried_from");
        let old_ids: BTreeSet<BalloonId> = source.iter().map(|b| b.id).collect();
        assert!(predecessors.keys().all(|id| !old_ids.contains(id)), "{name}: new IDs");

        // REQ-005: the source is as it was.
        assert_eq!(p.register.list(from), source, "{name}: source balloons");
        assert_eq!(p.store.get_revision(from).unwrap(), &source_rev, "{name}: source revision");

        // One event, the same one in both projections.
        assert_eq!((p.store.journal().len(), p.register.journal().len()), (journals.0 + 1, journals.1 + 1));
        let (a, b) = (p.store.journal().last().unwrap(), p.register.journal().last().unwrap());
        assert_eq!((a.kind(), b.kind()), (CARRY_DRAWING_BALLOON, CARRY_DRAWING_BALLOON));
        assert_eq!(a.to_value(), b.to_value());

        p.assert_replays();
    }
}

/// Carried balloons are ordinary balloons: later commands work on them and still replay.
#[test]
fn carried_balloons_can_be_edited_and_carried_again() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let mid = p.import("root://carry/rev_c.pdf", part(1));
    let res = p.carry(&params(from, mid)).unwrap();
    let moved = res.carried[0].1;
    let env = RegisterEnv { sheets: &p.store, chars: &p.chars };
    let mv = MoveBalloonParams { balloon: moved, anchor: Some(SheetPoint::new(7, 8)), label: None, sheet: None };
    p.register.move_balloon(&env, &mv).unwrap();
    p.register.remove_balloon(res.carried[1].1).unwrap();

    let last = p.import("root://carry/rev_c.pdf", part(1));
    let res = p.carry(&params(mid, last)).unwrap();
    assert_eq!(res.carried.len(), 9);
    assert_eq!(p.register.get(res.carried[0].1).unwrap().anchor, SheetPoint::new(7, 8));
    assert_eq!(p.store.get_revision(last).unwrap().carried_from[&res.carried[0].1], moved);
    p.assert_replays();
}

/// A target whose balloons were all removed is empty again (REQ-004), and the predecessors of
/// the removed balloons stay on record.
#[test]
fn an_emptied_target_can_be_carried_into_again() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c.pdf", part(1));
    let first = p.carry(&params(from, to)).unwrap();
    for (_, id) in &first.carried {
        p.register.remove_balloon(*id).unwrap();
    }
    let second = p.carry(&params(from, to)).unwrap();
    let want: BTreeMap<BalloonId, BalloonId> =
        first.carried.iter().chain(&second.carried).map(|(a, b)| (*b, *a)).collect();
    assert_eq!(want.len(), 20);
    assert_eq!(p.store.get_revision(to).unwrap().carried_from, want);
    p.assert_replays();
}

// ------------------------------------------------------------------ AC-3 and the other errors

#[test]
fn ac3_refusals_change_and_journal_nothing() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let done = p.import("root://carry/rev_c.pdf", part(1));
    let empty = p.import("root://carry/rev_c.pdf", part(1));
    let other_part = p.import("root://carry/rev_c.pdf", part(2));
    let unsized_raster = p.import("root://draw/nodpi.png", part(1));
    p.carry(&params(from, done)).unwrap();
    let unknown = DrawingRevId::new(p.ids.next_v7().unwrap()).unwrap();
    let (b, c) = (p.sheets(from), p.sheets(empty));
    let before = p.state();

    // AC-3 and REQ-004.
    assert_eq!(p.carry(&params(from, done)), target_invalid("target_has_balloons"));
    assert_eq!(p.carry(&params(from, other_part)), target_invalid("different_part_revision"));
    assert_eq!(p.carry(&params(from, unsized_raster)), target_invalid("sheet_not_ready"));
    assert_eq!(p.carry(&params(from, from)), target_invalid("same_revision"));
    assert_eq!(p.carry(&params(unknown, empty)), Err(CarryError::NotFound("source drawing revision")));
    assert_eq!(p.carry(&params(from, unknown)), Err(CarryError::NotFound("target drawing revision")));

    // Sheet maps that name a sheet of the wrong revision, or a source sheet twice.
    for pairs in [vec![(c[0], c[0])], vec![(b[0], b[0])], vec![(b[0], c[0]), (b[0], c[1])]] {
        let e = p.carry(&CarryParams { sheet_map: Some(pairs), ..params(from, empty) }).unwrap_err();
        assert_eq!(e.code(), "report.bad_params");
    }

    // The register refuses the ninth of ten balloons: its error comes through, and the eight
    // before it are not added.
    let gone = CharId::parse("C9").unwrap();
    assert!(p.chars.remove(&gone));
    let e = p.carry(&params(from, empty)).unwrap_err();
    assert_eq!((e.code(), e.to_string()), ("report.not_found", "report.not_found: characteristic".to_string()));
    let dry = p.carry(&CarryParams { dry_run: true, ..params(from, empty) }).unwrap_err();
    assert_eq!(dry, e);
    p.chars.insert(gone);

    assert_eq!(p.state(), before);
    p.assert_replays();
}

/// An ID generator that repeats, or returns the ID of a balloon that exists, is refused.
#[test]
fn a_faulty_id_generator_is_refused() {
    struct Fixed(Uuid);
    impl UuidV7Gen for Fixed {
        fn next_v7(&mut self) -> Result<Uuid, sheet::SheetError> {
            Ok(self.0)
        }
    }
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c.pdf", part(1));
    let fresh = p.ids.next_v7().unwrap();
    let before = p.state();
    for id in [fresh, p.register.list(from)[9].id.uuid(), Uuid::from_bytes([0; 16])] {
        let mut sink = RegisterSink { register: &mut p.register, chars: &p.chars };
        let e = carry_drawing_balloon(&mut p.store, &mut sink, &mut Fixed(id), &params(from, to)).unwrap_err();
        assert_eq!(e.code(), "report.store_invalid");
    }
    assert_eq!(p.state(), before);
}

#[test]
fn dry_run_reports_the_same_lists_and_commits_nothing() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c_narrow.pdf", part(1));
    let before = p.state();
    let dry = p.carry(&CarryParams { dry_run: true, ..params(from, to) }).unwrap();
    assert!(!dry.committed);
    assert_eq!(p.state(), before);
    let run = p.carry(&params(from, to)).unwrap();
    assert_eq!(dry.not_carried, run.not_carried);
    let sources = |r: &CarryResult| r.carried.iter().map(|(a, _)| *a).collect::<Vec<_>>();
    assert_eq!(sources(&dry), sources(&run));
}

// ------------------------------------------------------------------ replay refuses other events

/// Changes one thing in the carry event and checks which projection refuses it.
#[test]
fn ac4_a_changed_event_diverges() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c_narrow.pdf", part(1));
    p.carry(&params(from, to)).unwrap();
    let DrawingEvent::CarryDrawingBalloon(good) = p.store.journal().last().unwrap().clone() else { panic!() };

    // (drawing store refuses, register refuses)
    let diverges = |change: &dyn Fn(&mut sheet::CarryEvent)| {
        let mut ev = (*good).clone();
        change(&mut ev);
        let mut drawings = p.store.journal().to_vec();
        *drawings.last_mut().unwrap() = ev.clone().into();
        let a = sheet::replay_exact(&drawings, &p.blobs);
        let mut balloons = p.register.journal().to_vec();
        *balloons.last_mut().unwrap() = BalloonEvent::Carry(Box::new(ev));
        let b = register::replay_exact(&balloons, &RegisterEnv { sheets: &p.store, chars: &p.chars });
        for (outcome, at, len) in
            [(&a.outcome, a.first_mismatch, drawings.len()), (&b.outcome, b.first_mismatch, balloons.len())]
        {
            let want = if at.is_some() { ReplayOutcome::Divergent } else { ReplayOutcome::Identical };
            assert_eq!(*outcome, want);
            assert!(at.is_none_or(|i| i == len - 1));
        }
        (a.first_mismatch.is_some(), b.first_mismatch.is_some())
    };
    let digest = sheet::digest_bytes(b"other");
    assert_eq!(diverges(&|_| {}), (false, false));
    assert_eq!(diverges(&|e| e.result_digest = digest), (true, false));
    assert_eq!(diverges(&|e| e.balloons_digest = digest), (false, true));
    assert_eq!(diverges(&|e| e.default_map = false), (false, false), "the same map, named explicitly");
    assert_eq!(diverges(&|e| e.sheet_map.reverse()), (true, false), "the map is stored in order");
    assert_eq!(diverges(&|e| e.sheet_map.truncate(1)), (true, true));
    assert_eq!(diverges(&|e| std::mem::swap(&mut e.from, &mut e.to)), (true, true));
    assert_eq!(diverges(&|e| e.carried.truncate(1)), (true, true));
    assert_eq!(diverges(&|e| e.carried[1].1 = e.carried[0].1), (true, true));
    assert_eq!(diverges(&|e| e.carried[0].1 = e.carried[0].0), (true, true));
    assert_eq!(diverges(&|e| e.target_sheets.truncate(1)), (true, true));
    assert_eq!(diverges(&|e| e.target_sheets[0].width_cmm += 1), (true, false), "no balloon is that far out");
    assert_eq!(diverges(&|e| e.target_sheets[1].width_cmm = 32001), (true, true));
    assert_eq!(diverges(&|e| e.target_sheets.reverse()), (true, false), "the sheets are stored in order");
    assert_eq!(diverges(&|e| e.not_carried[0].1 = NotCarriedReason::NoMappedSheet), (true, true));

    // A second carry event into a revision that has balloons.
    let mut twice = p.register.journal().to_vec();
    twice.push(BalloonEvent::Carry(good.clone()));
    let run = register::replay_exact(&twice, &RegisterEnv { sheets: &p.store, chars: &p.chars });
    assert_eq!((run.outcome, run.first_mismatch), (ReplayOutcome::Divergent, Some(twice.len() - 1)));
}

/// A carry event that is right in itself, into a revision that has another balloon.
#[test]
fn replay_refuses_a_carry_into_a_revision_with_balloons() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c.pdf", part(1));
    p.chars.insert(CharId::parse("X1").unwrap());
    let sources = p.register.clone();
    p.carry(&params(from, to)).unwrap();
    let carry = p.register.journal().last().unwrap().clone();

    p.register = sources;
    let mut events = p.register.journal().to_vec();
    events.push(carry.clone());
    let replay = |p: &Project, events: &[BalloonEvent]| {
        let run = register::replay_exact(events, &RegisterEnv { sheets: &p.store, chars: &p.chars });
        (run.outcome, run.first_mismatch)
    };
    assert_eq!(replay(&p, &events), (ReplayOutcome::Identical, None));

    p.add(to, (99, 0, "X1".to_string(), SheetPoint::new(1, 1), SheetPoint::new(2, 2), None));
    let mut events = p.register.journal().to_vec();
    assert_eq!(replay(&p, &events), (ReplayOutcome::Identical, None));
    events.push(carry);
    assert_eq!(replay(&p, &events), (ReplayOutcome::Divergent, Some(events.len() - 1)));
}

/// The drawing store refuses a second carry that gives a balloon ID a second predecessor.
#[test]
fn a_new_id_is_used_by_one_carry_only() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let first = p.import("root://carry/rev_c.pdf", part(1));
    let second = p.import("root://carry/rev_c.pdf", part(1));
    let used = p.carry(&params(from, first)).unwrap().carried;
    p.carry(&params(from, second)).unwrap();
    let mut events = p.store.journal().to_vec();
    let Some(DrawingEvent::CarryDrawingBalloon(ev)) = events.last_mut() else { panic!() };
    ev.carried = used;
    let result = CarryResult { carried: ev.carried.clone(), not_carried: Vec::new(), committed: true };
    ev.result_digest = sheet::digest_bytes(&fid_canon::to_canonical_bytes(&result.to_value()).unwrap());
    let run = sheet::replay_exact(&events, &p.blobs);
    assert_eq!((run.outcome, run.first_mismatch), (ReplayOutcome::Divergent, Some(events.len() - 1)));
}

// ------------------------------------------------------------------ raster sheets, other sinks

fn try_width(p: &mut Project, sheet: SheetId, cmm: i64) -> Result<sheet::DrawingSheet, SheetError> {
    try_size(p, sheet, SizeSpec::Width { cmm })
}

fn try_size(p: &mut Project, sheet: SheetId, size: SizeSpec) -> Result<sheet::DrawingSheet, SheetError> {
    let balloons = RegisterSink { register: &mut p.register, chars: &p.chars };
    sheet::set_size_drawing_balloon(&mut p.store, &balloons, &SetSizeParams { sheet, size })
}

fn set_width(p: &mut Project, sheet: SheetId, cmm: i64) {
    try_width(p, sheet, cmm).unwrap();
}

/// RPT.BALLOON.SHEET.IMPORT AC-7: the balloons of a scan would point at other places after it got another
/// size, so it keeps its size until they are gone.
#[test]
fn a_sheet_with_balloons_keeps_its_size() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/scan_nodpi.tif", part(1));
    let sheets = p.sheets(to);
    for s in &sheets {
        set_width(&mut p, *s, 42_000);
    }
    assert_eq!(p.carry(&params(from, to)).unwrap().carried.len(), 10);
    let on = |p: &Project, s: SheetId| p.register.list(to).iter().filter(|b| b.sheet == s).count();
    assert_eq!(sheets.iter().map(|s| on(&p, *s)).sum::<usize>(), 10);
    for s in &sheets {
        let before = p.state();
        let refused = Err(SheetError::SheetHasBalloons { balloons: on(&p, *s) });
        assert_eq!(try_width(&mut p, *s, 41_999), refused);
        assert_eq!(try_width(&mut p, *s, 84_000), refused);
        assert_eq!(p.state(), before);
        // The size it has changes nothing.
        assert_eq!(try_width(&mut p, *s, 42_000).unwrap().width_cmm, 42_000);
    }
    // Only its own balloons count, and not those that were removed.
    for b in p.register.list(to).iter().filter(|b| b.sheet == sheets[0]) {
        p.register.remove_balloon(b.id).unwrap();
    }
    assert_eq!(try_width(&mut p, sheets[0], 84_000).unwrap().width_cmm, 84_000);
    let refused = try_width(&mut p, sheets[1], 84_000).unwrap_err();
    assert_eq!(refused.code(), "report.sheet_has_balloons");
    p.assert_replays();
}

/// AC-7 in each direction: a resolution can change the height alone, or the width alone.
#[test]
fn a_sheet_with_balloons_keeps_its_width_and_its_height() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/scan_nodpi.tif", part(1));
    let sheets = p.sheets(to);
    for s in &sheets {
        // 40 x 30 pixels.
        let sheet = try_size(&mut p, *s, SizeSpec::Dpi { x: 2, y: 2 }).unwrap();
        assert_eq!((sheet.width_cmm, sheet.height_cmm), (50_800, 38_100));
    }
    assert_eq!(p.carry(&params(from, to)).unwrap().carried.len(), 10);
    let before = p.state();
    for (x, y) in [(2, 1), (1, 2), (2, 3), (3, 2)] {
        let refused = try_size(&mut p, sheets[0], SizeSpec::Dpi { x, y }).unwrap_err();
        assert_eq!(refused.code(), "report.sheet_has_balloons", "{x} x {y}");
    }
    assert_eq!(p.state(), before);
    try_size(&mut p, sheets[0], SizeSpec::Dpi { x: 2, y: 2 }).unwrap();
}

/// Every sheet of the target must have a size, also the last one (REQ-004).
#[test]
fn every_target_sheet_must_be_ready() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/scan_nodpi.tif", part(1));
    let sheets = p.sheets(to);
    assert_eq!(sheets.len(), 2);
    // Also when no balloon goes to the sheet without a size.
    let one = CarryParams { sheet_map: Some(vec![(p.sheets(from)[0], sheets[0])]), ..params(from, to) };
    for sized in [None, Some(0)] {
        if let Some(i) = sized {
            set_width(&mut p, sheets[i], 42_000);
        }
        let before = p.state();
        assert_eq!(p.carry(&params(from, to)), target_invalid("sheet_not_ready"));
        assert_eq!(p.carry(&one), target_invalid("sheet_not_ready"));
        assert_eq!(p.state(), before);
    }
    set_width(&mut p, sheets[1], 42_000);
    assert_eq!(p.carry(&params(from, to)).unwrap().carried.len(), 10);
    p.assert_replays();
}

/// The size of a raster sheet is stated again after a carry, larger or smaller: the journal
/// still replays, because the event has the size that the carry used.
#[test]
fn ac4_replay_uses_the_sheet_sizes_of_the_carry() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/scan_nodpi.tif", part(1));
    let sheets = p.sheets(to);
    for s in &sheets {
        set_width(&mut p, *s, 50);
    }
    let none = p.carry(&params(from, to)).unwrap();
    assert_eq!((none.carried.len(), none.not_carried.len()), (0, 10));
    p.assert_replays();
    for s in &sheets {
        set_width(&mut p, *s, 42_000);
    }
    p.assert_replays();
    assert_eq!(p.carry(&params(from, to)).unwrap().carried.len(), 10);
    p.assert_replays();
    for b in p.register.list(to) {
        p.register.remove_balloon(b.id).unwrap();
    }
    for s in &sheets {
        set_width(&mut p, *s, 100);
    }
    p.assert_replays();
}

/// A register may list balloons in any order; the result is in number order all the same.
#[test]
fn the_order_of_the_sink_does_not_matter() {
    struct Reversed<'a>(RegisterSink<'a>);
    impl BalloonSink for Reversed<'_> {
        fn list(&self, rev: DrawingRevId) -> Vec<BalloonView> {
            self.0.list(rev).into_iter().rev().collect()
        }
        fn check_add(&self, s: &dyn SheetInfo, rev: DrawingRevId, b: &[BalloonView]) -> Result<(), SinkError> {
            self.0.check_add(s, rev, b)
        }
        fn commit_add(&mut self, balloons: Vec<BalloonView>, event: &sheet::CarryEvent) {
            self.0.commit_add(balloons, event)
        }
    }
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c_narrow.pdf", part(1));
    let (mut q, want) = (p.ids.clone(), p.carry(&CarryParams { dry_run: true, ..params(from, to) }).unwrap());
    let mut sink = Reversed(RegisterSink { register: &mut p.register, chars: &p.chars });
    let got = carry_drawing_balloon(&mut p.store, &mut sink, &mut q, &params(from, to)).unwrap();
    assert_eq!(got, CarryResult { committed: true, ..want });
    p.assert_replays();
}

#[test]
fn event_reader_takes_only_the_exact_form() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c_narrow.pdf", part(1));
    p.carry(&params(from, to)).unwrap();
    let CValue::Obj(good) = p.store.journal().last().unwrap().to_value() else { panic!() };
    for key in good.keys() {
        for change in [None, Some(CValue::Null), Some(CValue::Str("x".into())), Some(CValue::Arr(vec![CValue::Null]))] {
            let mut m = good.clone();
            match change {
                None => drop(m.remove(key)),
                Some(v) => drop(m.insert(key.clone(), v)),
            }
            let v = CValue::Obj(m);
            assert!(DrawingEvent::from_value(&v).is_err(), "{key}: {v:?}");
            assert!(BalloonEvent::from_value(&v).is_err(), "{key}: {v:?}");
        }
    }
    // A sheet size has one form.
    let sized = |width: &str| {
        let sheet = arr(&good["target_sheets"])[0].clone();
        let CValue::Obj(mut sheet) = sheet else { panic!() };
        sheet.insert("width_cmm".to_string(), CValue::Str(width.to_string()));
        let mut m = good.clone();
        m.insert("target_sheets".to_string(), CValue::Arr(vec![CValue::Obj(sheet)]));
        DrawingEvent::from_value(&CValue::Obj(m)).is_ok()
    };
    assert!(sized("21000"));
    for bad in ["+21000", "021000", "0", "-1", "", "2.1e4", "99999999999999999999"] {
        assert!(!sized(bad), "{bad}");
    }
    let mut extra = good;
    extra.insert("extra".to_string(), CValue::Null);
    assert!(DrawingEvent::from_value(&CValue::Obj(extra)).is_err());
}

// ------------------------------------------------------------------ registry command

#[test]
fn command_definition_and_json_form() {
    let def = command_defs().unwrap().into_iter().find(|d| d.id.as_str() == "report.carry_drawing_balloon").unwrap();
    let params_schema = Compiled::compile(&def.params_schema).unwrap();
    let result_schema = Compiled::compile(&def.result_schema).unwrap();

    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    let to = p.import("root://carry/rev_c_narrow.pdf", part(1));
    let (b, c) = (p.sheets(from), p.sheets(to));
    let json = |text: &str| parse(text.as_bytes()).unwrap();
    let full = json(&format!(
        r#"{{"dry_run":true,"from":"{from}","sheet_map":[{{"from":"{}","to":"{}"}}],"to":"{to}"}}"#,
        b[0], c[0]
    ));
    let mut run = |v: &CValue| {
        let mut sink = RegisterSink { register: &mut p.register, chars: &p.chars };
        execute_carry(v, &mut p.store, &mut sink, &mut p.ids)
    };
    // `dry_run` comes from the host, not from the caller: the CLI has a flag of that name.
    assert!(params_schema.evaluate(&full, &NoHooks).is_err());
    let CValue::Obj(mut given) = full.clone() else { panic!("object") };
    given.remove("dry_run");
    assert!(params_schema.evaluate(&CValue::Obj(given), &NoHooks).is_ok());
    let dry = run(&full).unwrap();
    assert!(result_schema.evaluate(&dry, &NoHooks).is_ok());
    assert_eq!(get(&dry, "committed"), &CValue::Bool(false));
    assert_eq!((arr(get(&dry, "carried")).len(), arr(get(&dry, "not_carried")).len()), (4, 6));

    // Both the schema and the reader refuse these.
    for bad in [
        "[]".to_string(),
        "{}".to_string(),
        format!(r#"{{"from":"{from}"}}"#),
        format!(r#"{{"from":"{from}","to":"nope"}}"#),
        format!(r#"{{"from":"{from}","to":"01930000-00ab-4000-8000-000000000001"}}"#),
        format!(r#"{{"from":"{from}","to":"01930000-00ab-7000-0000-000000000001"}}"#),
        format!(r#"{{"from":"{from}","to":"{to}","extra":true}}"#),
        format!(r#"{{"from":"{from}","to":"{to}","dry_run":"yes"}}"#),
        format!(r#"{{"from":"{from}","to":"{to}","sheet_map":{{}}}}"#),
        format!(r#"{{"from":"{from}","to":"{to}","sheet_map":[{{"from":"{}"}}]}}"#, b[0]),
    ] {
        let v = json(&bad);
        assert!(params_schema.evaluate(&v, &NoHooks).is_err(), "{bad}");
        assert_eq!(run(&v).unwrap_err().code(), "report.bad_params", "{bad}");
    }

    let plain = json(&format!(r#"{{"from":"{from}","sheet_map":null,"to":"{to}"}}"#));
    assert!(params_schema.evaluate(&plain, &NoHooks).is_ok());
    let done = run(&plain).unwrap();
    assert!(result_schema.evaluate(&done, &NoHooks).is_ok());
    assert_eq!(get(&done, "committed"), &CValue::Bool(true));
}

/// 2000 balloons (the spec's budget is 50 ms, measured in a release build; this bound only
/// catches a wrong order of growth).
#[test]
fn carries_2000_balloons() {
    let fx = fixture();
    let (mut p, from) = Project::new(&fx);
    for i in 13..=2002u32 {
        let char = format!("P{i}");
        p.chars.insert(CharId::parse(&char).unwrap());
        p.add(from, (i, 1, char, SheetPoint::new(i64::from(i), 10), SheetPoint::new(10, i64::from(i)), None));
    }
    let to = p.import("root://carry/rev_c.pdf", part(1));
    let t = Instant::now();
    let res = p.carry(&params(from, to)).unwrap();
    let took = t.elapsed();
    assert_eq!(res.carried.len(), 2000);
    println!("carried 2000 balloons in {took:?}");
    assert!(took.as_millis() < 2000, "{took:?}");
    let mut sink_rows = RegisterSink { register: &mut p.register, chars: &p.chars }.list(to);
    sink_rows.sort_by_key(|b| b.number);
    assert_eq!(sink_rows.len(), 2000);
}
