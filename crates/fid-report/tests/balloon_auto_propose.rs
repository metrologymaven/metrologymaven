//! Acceptance criteria of spec node RPT.BALLOON.AUTO.PROPOSE. What is expected for each callout of
//! `vector_bracket.pdf` is written down here by hand from the drawing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{CreateEnv, GdtState};
use fid_gdt::chars::dprof::{Branch, CharId, KeyVocabulary};
use fid_gdt::chars::model::charac::ExtAttribute;
use fid_gdt::chars::model::{CharacteristicInput, Note, Text, Wire};
use fid_gdt::chars::qpid::{CounterRng, QpidAssigner};
use fid_gdt::chars::spec::{load_project, PlanId};
use fid_gdt::dmt_flow::roster::Dialect;
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_project::Uuid;
use fid_replay::ReplayOutcome;
use fid_report::balloon::auto_parse::Unit;
use fid_report::balloon::auto_propose::{
    adopt, command_defs, execute, propose_balloons, Accepted, Adoption, OcrCandidate, Origin, Proposal, Proposals,
    ProposeBalloons, ProposeEnv, ProposeError, ProposeEvent, Remark, ZoneGrid, BALLOON_RADIUS_CMM, CLEARANCE_CMM,
    MAX_OCR_CANDIDATES, MAX_PROPOSALS, PROPOSE_BALLOONS, RASTER_NEEDS_OCR,
};
use fid_report::balloon::auto_text::{extract_drawing_text, ExtractDrawingTextParams, SheetRect};
use fid_report::balloon::char::{replay, CharBalloon, CharBalloonEnv, ReplaySources};
use fid_report::balloon::register::{AddBalloonParams, BalloonRegister, MoveBalloonParams, RegisterEnv, SheetPoint};
use fid_report::balloon::sheet::{
    add_drawing_balloon, AddDrawingParams, DeterministicV7Gen, DrawingRevId, DrawingStore, ImportEnv,
    MemoryDrawingBlobs, RevisionId, SheetId, SheetInfo,
};
use fid_report::doc::text::Untrusted;

type Map = BTreeMap<String, CValue>;

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

fn fixtures(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)
}

fn read(name: &str) -> CValue {
    parse(&std::fs::read(fixtures(name)).unwrap()).unwrap()
}

fn obj(v: &CValue) -> &Map {
    match v {
        CValue::Obj(m) => m,
        _ => panic!("not an object: {v:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("not a list: {v:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("not a string: {v:?}"),
    }
}

fn s(t: &str) -> CValue {
    CValue::Str(t.to_string())
}

fn json(t: &str) -> CValue {
    parse(t.as_bytes()).unwrap()
}

fn at(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| obj(&v)[*k].clone())
}

fn vocab() -> KeyVocabulary {
    KeyVocabulary::new(arr(&obj(&read("gdt/dprof/vocabulary.json"))["keys"]).iter().map(st)).unwrap()
}

fn start() -> GdtState {
    let project = to_canonical_bytes(&read("gdt/spec/plan_asme.fidproj")).unwrap();
    let (specs, dprof) = load_project(&project, &vocab()).unwrap();
    GdtState::new(specs, dprof)
}

struct Project {
    drawings: DrawingStore,
    blobs: MemoryDrawingBlobs,
    gdt: GdtState,
    register: BalloonRegister,
    plans: BTreeSet<PlanId>,
    rng: CounterRng,
    ids: DeterministicV7Gen,
    rev: DrawingRevId,
}

impl Project {
    fn new(file: &str) -> Project {
        let mut p = Project {
            drawings: DrawingStore::new(),
            blobs: MemoryDrawingBlobs::new(),
            gdt: start(),
            register: BalloonRegister::new(),
            plans: [PlanId::parse("plan-1").unwrap()].into(),
            rng: CounterRng::new(7, 1_760_000_100_000),
            ids: DeterministicV7Gen::new(1_760_000_100_000),
            rev: DrawingRevId::parse("01930000-0000-7000-8000-000000000001").unwrap(),
        };
        let mut roots = RootSet::new();
        roots.insert(RootId::new("auto").unwrap(), RootAccess::Import, fixtures("rpt/balloon/auto"));
        let params = AddDrawingParams {
            part_rev: RevisionId::parse("01930000-0000-7000-8000-0000000000aa").unwrap(),
            file: format!("root://auto/{file}"),
            drawing_number: "BRK-01".into(),
            revision_label: "A".into(),
            title: None,
            dry_run: false,
        };
        let mut env = ImportEnv { roots: &roots, principal: Principal::Agent, blobs: &mut p.blobs, ids: &mut p.ids };
        p.rev = add_drawing_balloon(&mut p.drawings, &mut env, &params).unwrap().sheets[0].drawing_rev;
        p
    }

    fn sheet(&self) -> SheetId {
        self.drawings.get_revision(self.rev).unwrap().sheets[0]
    }

    fn env(&self) -> ProposeEnv<'_> {
        ProposeEnv { drawings: &self.drawings, blobs: &self.blobs, register: &self.register }
    }

    fn asme(&self) -> ProposeBalloons {
        let mut p = ProposeBalloons::new(self.rev);
        p.dialect = Some(Dialect::Asme);
        p.default_unit = Some(Unit::Mm);
        p
    }

    fn propose(&self, p: &ProposeBalloons) -> Proposals {
        propose_balloons(&self.env(), p).unwrap()
    }

    fn adopt(
        &mut self,
        who: Principal,
        proposals: &Proposals,
        dialect: Option<Dialect>,
        accepted: Vec<Accepted>,
    ) -> Result<Vec<CharBalloon>, ProposeError> {
        let taken: Vec<Uuid> = Vec::new();
        let mut ids = QpidAssigner::new(Uuid::NIL, &mut self.rng, &taken);
        let mut env = CharBalloonEnv {
            gdt: CreateEnv { ids: &mut ids, plans: &self.plans },
            sheets: &self.drawings,
            balloon_ids: &mut self.ids,
        };
        let adoption = Adoption { plan: "plan-1".into(), dialect, accepted };
        let event = ProposeEvent::new(ProposeBalloons::new(self.rev), proposals).unwrap();
        adopt(&mut self.gdt, &mut self.register, &mut env, who, (&event, proposals), adoption)
    }

    /// A text of 3.5 mm height that a vision program read at this place.
    fn ocr(&self, text: &str, x: i64, y: i64) -> OcrCandidate {
        let width = 210 * i64::try_from(text.chars().count()).unwrap();
        OcrCandidate {
            sheet: self.sheet(),
            text: Untrusted::text(text).unwrap(),
            bbox: SheetRect::new(x, y, x + width, y + 350),
            font_h_cmm: 350,
            angle_mdeg: 0,
        }
    }

    /// The one proposal for a text.
    fn one(&self, text: &str, dialect: Option<Dialect>) -> Proposal {
        let mut p = self.asme();
        p.dialect = dialect;
        p.ocr_candidates = vec![self.ocr(text, 5000, 5000)];
        let mut got = self.propose(&p).proposals;
        assert_eq!(got.len(), 1, "{text}");
        got.remove(0)
    }
}

fn raw(p: &Proposal) -> &str {
    p.callout.raw_text.untrusted_value().as_str()
}

fn kind(c: &CharacteristicInput) -> String {
    st(&at(&c.to_value(), &["kind", "qif"])).to_string()
}

fn input(t: &str) -> CharacteristicInput {
    CharacteristicInput::from_value(&json(t)).unwrap()
}

const GRID: ZoneGrid =
    ZoneGrid { columns: 8, rows: 4, numbers_from_right: false, letters_from_bottom: false, area: None };

/// AC-1: number, zone, text, kind of the ready characteristic and remarks of all 15 callouts.
#[test]
fn the_bracket_gives_fifteen_proposals() {
    use Remark::{KindAssumed, KindNotSupported, MissingLimits, SeveralFeatures};
    let p = Project::new("vector_bracket.pdf");
    let mut params = p.asme();
    params.zone_grid = Some(GRID);
    let (got, event) = execute(&p.env(), &params.to_value()).unwrap();
    let want: [(&str, &str, Option<&str>, &[Remark]); 15] = [
        ("A2", "120.0 ±0.1", Some("Length"), &[KindAssumed]),
        ("A3", "60.00 ±0.05", Some("Length"), &[KindAssumed]),
        ("A5", "Ø12.00 ±0.05", Some("Diameter"), &[]),
        ("A7", "2X Ø6.50 H7", Some("Diameter"), &[SeveralFeatures]),
        ("B2", "45.00 +0.02/-0.01", Some("Length"), &[KindAssumed]),
        ("B3", "30.00", None, &[MissingLimits]),
        ("B5", "18.50 ±0.05", Some("Length"), &[KindAssumed]),
        ("B7", "8.00 ±0.02", Some("Length"), &[KindAssumed]),
        ("C1", "R4.0", None, &[MissingLimits]),
        ("C3", "M6x1.0-6H", None, &[KindNotSupported]),
        ("C5", "2x45°", None, &[KindNotSupported]),
        ("C7", "Ra 1.6", None, &[KindNotSupported]),
        ("C2", "⌖ | Ø0.05 M | A | B | C", Some("Position"), &[]),
        ("C4", "⊥ | 0.02 | A", Some("Perpendicularity"), &[]),
        ("C6", "⏥ | 0.01", Some("Flatness"), &[]),
    ];
    for (i, (p, (zone, text, ready, remarks))) in got.proposals.iter().zip(want).enumerate() {
        let is = (p.number, p.zone.as_deref(), raw(p), p.characteristic.as_ref().map(kind), p.remarks.as_slice());
        assert_eq!(is, (u32::try_from(i).unwrap() + 1, Some(zone), text, ready.map(String::from), remarks));
        assert_eq!(p.origin, Origin::VectorParse);
    }
    assert_eq!(got.proposals.len(), 15);
    assert_eq!((got.sheets.len(), got.sheets[0].diagnostics.len()), (1, 0));
    assert_places_are_free(&p, &got.proposals);

    // The tolerance as written, and the modifier of the frame.
    let hole = got.proposals[4].characteristic.as_ref().unwrap().to_value();
    let mm = |t: &str| json(&format!(r#"{{"text":"{t}","unit":"mm"}}"#));
    let limits = at(&hole, &["dimension", "limits", "linear"]);
    assert_eq!((&obj(&limits)["max"], &obj(&limits)["min"]), (&mm("+0.02"), &mm("-0.01")));
    let position = at(&got.proposals[12].characteristic.as_ref().unwrap().to_value(), &["fcf", "segments"]);
    let segment = obj(&arr(&position)[0]);
    assert_eq!((&segment["tolerance"], st(&segment["material"])), (&mm("0.05"), "MAXIMUM"));

    // AC-4: the same again, byte for byte, and from the event.
    let again = execute(&p.env(), &params.to_value()).unwrap();
    assert_eq!(to_canonical_bytes(&again.0.to_value()).unwrap(), to_canonical_bytes(&got.to_value()).unwrap());
    assert_eq!(event.replay(&p.env()), ReplayOutcome::Identical);
}

/// No balloon on a text, on another balloon, on a leader line or over the edge, except where the
/// remark says so.
fn assert_places_are_free(p: &Project, proposals: &[Proposal]) {
    let (w, h) = p.drawings.bounds(p.sheet()).unwrap();
    let read = ExtractDrawingTextParams { sheet: p.sheet(), include_frame_boxes: false };
    let map = extract_drawing_text(&p.drawings, &p.blobs, &read).unwrap();
    let texts: Vec<SheetRect> =
        map.runs.iter().map(|r| r.bbox).chain(proposals.iter().map(|p| p.callout.bbox)).collect();
    // Squares of the distance from a point to a rectangle and to a line.
    let to_rect =
        |q: SheetPoint, r: &SheetRect| (q.x - q.x.clamp(r.x0, r.x1)).pow(2) + (q.y - q.y.clamp(r.y0, r.y1)).pow(2);
    let to_line = |q: SheetPoint, a: SheetPoint, b: SheetPoint| {
        let on = |i: i64| SheetPoint::new(a.x + (b.x - a.x) * i / 100, a.y + (b.y - a.y) * i / 100);
        (0..=100).map(on).map(|s| (q.x - s.x).pow(2) + (q.y - s.y).pow(2)).min().unwrap()
    };
    let r = BALLOON_RADIUS_CMM;
    for (i, a) in proposals.iter().enumerate() {
        let c = a.callout.bbox;
        assert!(a.anchor.inside(w, h) && a.label.inside(w, h));
        assert!((c.x0..=c.x1).contains(&a.anchor.x) && (c.y0..=c.y1).contains(&a.anchor.y), "{}", raw(a));
        if a.remarks.contains(&Remark::NoFreePlace) {
            continue;
        }
        assert!(a.label.x >= r && a.label.y >= r && a.label.x <= w - r && a.label.y <= h - r, "{}", raw(a));
        assert!(texts.iter().all(|t| to_rect(a.label, t) > r * r), "{} is on a text", raw(a));
        for (_, b) in proposals.iter().enumerate().filter(|(j, _)| *j != i) {
            if b.remarks.contains(&Remark::NoFreePlace) {
                continue;
            }
            let apart = to_line(a.label, b.label, b.label);
            assert!(apart > (2 * r + CLEARANCE_CMM / 2).pow(2), "{} and {}", raw(a), raw(b));
            assert!(to_line(a.label, b.anchor, b.label) >= r * r, "{} on the line of {}", raw(a), raw(b));
        }
    }
}

/// AC-2: ten are adopted as they are and two completed, by a person, an agent or a script; the journal replays.
#[test]
fn everybody_adopts_proposals() {
    let mut p = Project::new("vector_bracket.pdf");
    let mut params = p.asme();
    params.zone_grid = Some(GRID);
    let proposals = p.propose(&params);
    let ready = proposals.proposals.iter().filter(|p| p.characteristic.is_some());
    let mut accepted: Vec<Accepted> = ready.map(|p| Accepted::unchanged(p.number)).collect();
    assert_eq!(accepted.len(), 10);
    let edited = |number, kind: &str, nominal: &str, dev: &str| Accepted {
        number,
        characteristic: Some(input(&format!(
            r#"{{"kind":{{"qif":"{kind}"}},"definition":{{}},
                "dimension":{{"limits":{{"linear":{{"max":{{"text":"+{dev}","unit":"mm"}},
                    "min":{{"text":"-{dev}","unit":"mm"}},"as_limits":false}}}}}},
                "nominal":{{"target":{{"length":{{"text":"{nominal}","unit":"mm"}}}}}}}}"#
        ))),
        label: (number == 9).then_some(SheetPoint::new(1000, 1000)),
    };
    accepted.push(edited(9, "Radius", "4.0", "0.2"));
    let mut six = edited(6, "Thickness", "30.00", "0.1");
    // An own attribute stays, but none can say that the drawing has another text.
    let named = |n: &str| ExtAttribute { name: Text::parse(n).unwrap(), value: Some(Note::parse("31.00").unwrap()) };
    six.characteristic.as_mut().unwrap().ext_attrs = vec![named("drawing_text"), named("checked_by")];
    accepted.push(six);

    let before = (p.gdt.clone(), p.register.clone());
    // An agent and a script can adopt them as well (D-072).
    for who in [Principal::Agent, Principal::Script] {
        let made = p.adopt(who, &proposals, None, accepted.clone()).unwrap();
        assert_eq!((made.len(), p.register.list(p.rev).len()), (12, 12), "{who:?}");
        (p.gdt, p.register) = before.clone();
    }

    let made = p.adopt(Principal::Human, &proposals, None, accepted).unwrap();
    let numbers: Vec<u32> = made.iter().map(|m| m.balloon().number).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7, 8, 9, 13, 14, 15]);
    assert_eq!(p.register.list(p.rev).len(), 12);
    let nine = made[8].balloon();
    assert_eq!(nine.label, SheetPoint::new(1000, 1000));
    assert_eq!(nine.zone.as_ref().map(|z| z.untrusted_value().as_str()), Some("C1"));

    // Where it comes from goes with the characteristic.
    let held = |i: usize| p.gdt.get(Branch::Working, &made[i].balloon().characteristic).unwrap().characteristic();
    let attrs_of = |v: CValue| -> Vec<(String, String)> {
        let pair = |a| (st(&obj(a)["name"]).to_string(), st(&obj(a)["value"]).to_string());
        arr(&obj(&v)["ext_attrs"]).iter().map(pair).collect()
    };
    let (three, five) = (attrs_of(held(3).to_value()), attrs_of(held(5).to_value()));
    let attrs: Vec<(&str, &str)> = three.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    let of = |name: &str| five.iter().filter(|(n, _)| n == name).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
    assert_eq!((of("drawing_text"), of("checked_by")), (vec!["30.00"], vec!["31.00"]));
    let area = proposals.proposals[3].callout.bbox;
    let area = format!("{} {} {} {}", area.x0, area.y0, area.x1, area.y1);
    let want = [
        ("drawing_text", "2X Ø6.50 H7"),
        ("drawing_area", area.as_str()),
        ("drawing_origin", "vector_parse"),
        ("drawing_count", "2"),
    ];
    assert_eq!(attrs, want);

    let journal: Vec<Vec<u8>> = made.iter().map(|m| m.event().unwrap().canonical_bytes().unwrap()).collect();
    let (from, vocabs) = (start(), vocab());
    let sources = ReplaySources { sheets: &p.drawings, content: &from.dprof, vocabs: &vocabs };
    let out = replay(&from, &journal, sources);
    assert_eq!((out.outcome, &out.gdt, &out.register), (ReplayOutcome::Identical, &p.gdt, &p.register));

    // What has a balloon is not proposed again; the rest is, with new numbers.
    let rest = p.propose(&params);
    let left: Vec<(u32, &str)> = rest.proposals.iter().map(|p| (p.number, raw(p))).collect();
    assert_eq!(left, [(16, "M6x1.0-6H"), (17, "2x45°"), (18, "Ra 1.6")]);
    assert_eq!(rest.sheets[0].already_ballooned, 12);
}

const THREAD: &str = r#"{"kind":{"qif":"Thread"},"definition":{}}"#;

/// A refused adoption changes nothing, also if it is the last one that is refused.
#[test]
fn an_adoption_is_all_or_nothing() {
    let mut p = Project::new("vector_bracket.pdf");
    let proposals = p.propose(&p.asme());
    let mut undecided = proposals.clone();
    undecided.dialect = None;
    let ok = Accepted::unchanged;
    let before = (p.gdt.clone(), p.register.clone());
    let (asme, iso) = (Some(Dialect::Asme), Some(Dialect::Iso));
    let off = Accepted { label: Some(SheetPoint::new(-1, 0)), ..ok(2) };
    let thread = Accepted { characteristic: Some(input(THREAD)), ..ok(10) };
    let cases = [
        (&proposals, None, vec![], "report.bad_params"),
        (&proposals, None, vec![ok(1), ok(1)], "report.bad_params"),
        (&proposals, None, vec![ok(1), ok(16)], "report.not_found"),
        (&proposals, None, vec![ok(1), ok(6)], "report.proposal_incomplete"),
        (&proposals, iso, vec![ok(1)], "report.bad_params"),
        (&undecided, None, vec![ok(1)], "report.dialect_missing"),
        // The plan of this project is for ASME.
        (&undecided, iso, vec![ok(1)], "report.dialect_conflict"),
        (&proposals, asme, vec![ok(1), off], "report.balloon_off_sheet"),
        (&proposals, asme, vec![ok(1), thread], "report.char_type_unsupported"),
    ];
    for (from, dialect, accepted, code) in cases {
        let e = p.adopt(Principal::Human, from, dialect, accepted).unwrap_err();
        assert_eq!(e.code(), code, "{e}");
        assert!(e.to_string().contains(code), "{e}");
        assert_eq!((&before.0, &before.1), (&p.gdt, &p.register), "{code}");
    }
    // Given with the adoption, the dialect is enough.
    assert_eq!(p.adopt(Principal::Human, &undecided, asme, vec![ok(1)]).unwrap().len(), 1);
    // The number is taken now.
    let e = p.adopt(Principal::Human, &proposals, None, vec![ok(2), ok(1)]).unwrap_err();
    assert_eq!((e.code(), p.register.list(p.rev).len()), ("report.balloon_number_taken", 1));
}

/// AC-3: a scanned sheet gives nothing by itself, and marked proposals from given texts.
#[test]
fn a_scanned_sheet_needs_candidates() {
    let p = Project::new("scanned_only.pdf");
    let none = p.propose(&p.asme());
    assert!(none.proposals.is_empty());
    assert_eq!(none.sheets[0].diagnostics, [RASTER_NEEDS_OCR]);

    let file = read("rpt/balloon/auto/ocr_candidates_5.json");
    let here = |c: &CValue| {
        let mut m = obj(c).clone();
        m.insert("sheet".into(), s(&p.sheet().to_string()));
        CValue::Obj(m)
    };
    let candidates = arr(&obj(&file)["ocr_candidates"]).iter().map(here).collect();
    let mut params = obj(&p.asme().to_value()).clone();
    params.insert("ocr_candidates".into(), CValue::Arr(candidates));
    let (got, event) = execute(&p.env(), &CValue::Obj(params)).unwrap();
    let texts: Vec<&str> = got.proposals.iter().map(raw).collect();
    assert_eq!(texts, ["Ø10.00 ±0.02", "25.4 ±0.1", "⏥ 0.05", "R3.0 ±0.5", "2X Ø5.2 +0.1/0"]);
    for p in &got.proposals {
        assert_eq!(p.origin, Origin::OcrCandidate);
        // The lines of the frame are in the picture: nobody knows whether something is missing in it.
        let frame = raw(p) == "⏥ 0.05";
        assert!(p.remarks.contains(&Remark::OcrText), "{}", raw(p));
        assert_eq!((p.characteristic.is_none(), p.remarks.contains(&Remark::Unclear)), (frame, frame), "{}", raw(p));
    }
    assert!(got.sheets[0].diagnostics.is_empty());
    let notes: Vec<&str> = got.sheets[0].notes.iter().map(|n| n.raw_text.untrusted_value().as_str()).collect();
    assert_eq!(notes, ["DRAWN BY"]);
    assert_places_are_free(&p, &got.proposals);
    assert_eq!(event.replay(&p.env()), ReplayOutcome::Identical);
}

/// A candidate that repeats a text of the PDF is left out; one at another place is not.
#[test]
fn the_text_of_the_pdf_is_preferred() {
    let p = Project::new("vector_bracket.pdf");
    let mut params = p.asme();
    let first = p.propose(&params).proposals[0].callout.bbox;
    // Read with a wrong digit, and slightly shifted.
    let bbox = SheetRect::new(first.x0 + 40, first.y0 - 30, first.x1 + 40, first.y1 - 30);
    let wrong = OcrCandidate { bbox, ..p.ocr("126.0 ±0.1", 0, 0) };
    // Covers less than a quarter of another text.
    let second = p.propose(&params).proposals[4].callout.bbox;
    let beside = p.ocr("3.5 ±0.1", second.x0, second.y0 + 300);
    params.ocr_candidates = vec![wrong, p.ocr("7.5 ±0.1", 8000, 25000), beside];
    let got = p.propose(&params);
    assert_eq!((got.proposals.len(), got.sheets[0].repeated_candidates), (17, 1));
    assert_eq!((raw(&got.proposals[0]), got.proposals[0].origin), ("120.0 ±0.1", Origin::VectorParse));
    let added: Vec<&str> = got.proposals.iter().filter(|p| p.origin == Origin::OcrCandidate).map(raw).collect();
    assert_eq!(added, ["3.5 ±0.1", "7.5 ±0.1"]);
}

/// `split_callouts.pdf` has a frame and a dimension in which each part is a text of its own. No candidate, as a
/// whole or word by word, takes a part out of them or puts a second proposal on them.
#[test]
fn a_candidate_does_not_touch_a_callout_of_the_pdf() {
    let p = Project::new("split_callouts.pdf");
    let mut params = p.asme();
    let alone = p.propose(&params);
    let texts: Vec<&str> = alone.proposals.iter().map(raw).collect();
    assert_eq!(texts, ["⌖ Ø0.5 A B C", "30.0 +0.2 -0.1", "Ø 12.00 ± 0.05", "20.0 ±0.1"]);
    assert!(alone.proposals.iter().all(|p| p.characteristic.is_some()));
    let areas: Vec<SheetRect> = [0, 2, 3, 1].map(|i: usize| alone.proposals[i].callout.bbox).into();
    let on = |text: &str, area: SheetRect, from: i64, to: i64| {
        // Parts of the width, in per cent.
        let x = |part: i64| area.x0 + area.width() * part / 100;
        OcrCandidate { bbox: SheetRect::new(x(from), area.y0, x(to), area.y1), ..p.ocr(text, 0, 0) }
    };
    for candidates in [
        vec![on("⌖|Ø0.5|A|B|C", areas[0], 0, 100), on("Ø12.60 ±0.05", areas[1], 0, 100)],
        vec![on("Ø0.5", areas[0], 15, 40), on("A", areas[0], 60, 75), on("±0.50", areas[1], 60, 100)],
        vec![on("Ø12.60", areas[1], 0, 60), on("20.6 ±0.1", areas[2], 0, 100)],
    ] {
        let n = u32::try_from(candidates.len()).unwrap();
        params.ocr_candidates = candidates;
        let got = p.propose(&params);
        assert_eq!((&got.proposals, got.sheets[0].repeated_candidates), (&alone.proposals, n));
    }
    // What is next to it does have an effect, and the proposal says so: another datum, a count, a word.
    let after = |text: &str, area: SheetRect| p.ocr(text, area.x1 + 150, area.y0);
    params.ocr_candidates = vec![after("D", areas[0]), after("4 PLACES", areas[1]), after("FOO", areas[2])];
    let got = p.propose(&params).proposals;
    let marked = |p: &&Proposal| p.origin == Origin::OcrCandidate && p.remarks.contains(&Remark::OcrText);
    assert_eq!((got.len(), got.iter().filter(marked).count()), (4, 3), "{got:?}");
    // A third text in the column, and the two deviations may be a table. What is left is not ready.
    let last = areas[3];
    params.ocr_candidates = vec![p.ocr("+0.3", last.x1 - 840, last.y1 + 50)];
    let got = p.propose(&params).proposals;
    let torn = got.iter().find(|p| raw(p).starts_with("30.0")).unwrap();
    assert!(torn.characteristic.is_none() && torn.remarks.contains(&Remark::Unclear) && marked(&torn), "{torn:?}");
}

/// A note that only a candidate has gives no unit to a callout of the PDF. One of the PDF does, with a remark.
#[test]
fn a_unit_from_a_note_is_marked() {
    let bracket = Project::new("vector_bracket.pdf");
    let mut params = bracket.asme();
    params.default_unit = None;
    params.ocr_candidates =
        vec![bracket.ocr("DIMENSIONS ARE IN INCHES", 8000, 25000), bracket.ocr("7.5 ±0.1", 20000, 25000)];
    let got = bracket.propose(&params).proposals;
    let (ocr, pdf): (Vec<&Proposal>, Vec<&Proposal>) = got.iter().partition(|p| p.origin == Origin::OcrCandidate);
    assert!(pdf.len() == 15 && pdf.iter().all(|p| p.callout.unit.is_none() && p.characteristic.is_none()));
    assert!(ocr.len() == 1 && ocr[0].characteristic.is_some());
    assert!(ocr[0].remarks.contains(&Remark::UnitFromSheet) && ocr[0].remarks.contains(&Remark::OcrText));
}

/// A frame on a scan is never ready, however its words were read. On a sheet without a picture one needs lines
/// or bars between its compartments.
#[test]
fn a_frame_without_known_lines_is_not_ready() {
    for (file, bars) in [("scanned_only.pdf", false), ("empty_sheet.pdf", true)] {
        let p = Project::new(file);
        let mut params = p.asme();
        // One candidate per word, in compartments 7 mm wide.
        let words = [("⌖", 5000), ("Ø0.5", 5500), ("A", 6750), ("B", 7450), ("C", 8150)];
        params.ocr_candidates = words.map(|(t, x)| p.ocr(t, x, 5000)).into();
        let got = p.propose(&params).proposals;
        assert!(got.len() == 1 && got[0].characteristic.is_none(), "{file}: {got:?}");
        assert!(got[0].remarks.contains(&Remark::Unclear));
        assert!(p.one("⌖ Ø0.5 A B", Some(Dialect::Asme)).characteristic.is_none());
        assert_eq!(p.one("⌖|Ø0.5|A|B", Some(Dialect::Asme)).characteristic.is_some(), bars, "{file}");
    }
}

/// Two readings of one place are both left to a person; the same reading twice is one.
#[test]
fn candidates_on_each_other() {
    let p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("12.0 ±0.1", 5000, 5000), p.ocr("12.6 ±0.1", 5010, 5010)];
    let got = p.propose(&params).proposals;
    assert!(got.len() == 2 && got.iter().all(|p| p.characteristic.is_none()));
    assert!(got.iter().all(|p| p.remarks.contains(&Remark::OcrConflict)));
    params.ocr_candidates = vec![p.ocr("12.0 ±0.1", 5000, 5000), p.ocr("12.0 ±0.1", 5010, 5010)];
    let got = p.propose(&params);
    assert_eq!((got.proposals.len(), got.sheets[0].repeated_candidates), (1, 1));
    assert!(got.proposals[0].characteristic.is_some());
}

/// A text that may belong to a ready callout is in the notes, and the callout has a remark.
#[test]
fn a_text_next_to_a_callout_is_pointed_out() {
    let p = Project::new("empty_sheet.pdf");
    let near = |text: &str, dy: i64| {
        let mut params = p.asme();
        params.ocr_candidates = vec![p.ocr("⌓|0.1|A", 5000, 5000), p.ocr(text, 5000, 5350 + dy)];
        let got = p.propose(&params);
        assert_eq!((got.proposals.len(), got.sheets[0].notes.len()), (1, 1), "{text}");
        assert!(got.proposals[0].characteristic.is_some(), "{text}");
        got.proposals[0].remarks.contains(&Remark::TextNear)
    };
    for text in ["ALL OVER", "BOTH SIDES", "SIM REQT", "EACH ELEMENT"] {
        assert!(near(text, 200) && !near(text, 2000), "{text}");
    }
    // Beside it, up to four letter heights away.
    let beside = |dx: i64| {
        let mut params = p.asme();
        let frame = p.ocr("⌓|0.1|A", 5000, 5000);
        let x = frame.bbox.x1 + dx;
        params.ocr_candidates = vec![frame, p.ocr("ALL OVER", x, 5000)];
        p.propose(&params).proposals[0].remarks.contains(&Remark::TextNear)
    };
    assert!(beside(1000) && !beside(1500));
    // What could not be read in a line may belong to each of its requirements.
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("Ø6.6 ±0.1 ↧ 12.0 ±0.5 FOO", 5000, 5000)];
    assert!(p.propose(&params).proposals.iter().all(|p| p.remarks.contains(&Remark::TextNear)));
}

/// A balloon whose anchor is on two lines counts for one of them: the other one is not lost.
#[test]
fn a_balloon_on_two_lines() {
    let mut p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    // The areas overlap by 0.5 mm.
    params.ocr_candidates = vec![p.ocr("Ø6.6 ±0.1", 5000, 5000), p.ocr("7.5 ±0.1", 5000, 5300)];
    let list = p.propose(&params);
    assert_eq!(list.proposals.len(), 2);
    let made = p.adopt(Principal::Human, &list, None, vec![Accepted::unchanged(2)]).unwrap();
    let both = MoveBalloonParams {
        balloon: made[0].balloon().id,
        sheet: None,
        anchor: Some(SheetPoint::new(5500, 5325)),
        label: None,
    };
    let all = BTreeSet::from([made[0].balloon().characteristic.clone()]);
    p.register.move_balloon(&RegisterEnv { sheets: &p.drawings, chars: &all }, &both).unwrap();
    let rest = p.propose(&params);
    assert_eq!((rest.proposals.len(), rest.sheets[0].already_ballooned), (2, 0));
    assert!(rest.proposals.iter().all(|p| p.remarks.contains(&Remark::BalloonAtSamePlace)));
    let first = rest.proposals.iter().find(|p| raw(p) == "Ø6.6 ±0.1").unwrap().number;
    p.adopt(Principal::Human, &rest, None, vec![Accepted::unchanged(first)]).unwrap();
    let done = p.propose(&params);
    assert_eq!((done.proposals.len(), done.sheets[0].already_ballooned), (0, 2));
}

/// A callout gets no second balloon from a list that is older than its first one, and a changed list is refused.
#[test]
fn an_old_or_changed_list() {
    let mut p = Project::new("vector_bracket.pdf");
    let params = p.asme();
    let old = p.propose(&params);
    p.adopt(Principal::Human, &old, None, vec![Accepted::unchanged(5)]).unwrap();
    let new = p.propose(&params);
    assert_eq!((new.proposals[0].number, raw(&new.proposals[0])), (6, raw(&old.proposals[0])));
    p.adopt(Principal::Human, &new, None, vec![Accepted::unchanged(6)]).unwrap();
    let e = p.adopt(Principal::Human, &old, None, vec![Accepted::unchanged(1)]).unwrap_err();
    assert_eq!((e.code(), p.register.list(p.rev).len()), ("report.proposal_stale", 2));
    assert!(e.to_string().contains("proposal 1"));
    // The others of the old list are as good as before.
    p.adopt(Principal::Human, &old, None, vec![Accepted::unchanged(2)]).unwrap();

    let event = ProposeEvent::new(params, &new).unwrap();
    let mut changed = new.clone();
    changed.proposals[2].anchor = SheetPoint::new(1, 1);
    let taken: Vec<Uuid> = Vec::new();
    let mut ids = QpidAssigner::new(Uuid::NIL, &mut p.rng, &taken);
    let gdt = CreateEnv { ids: &mut ids, plans: &p.plans };
    let mut env = CharBalloonEnv { gdt, sheets: &p.drawings, balloon_ids: &mut p.ids };
    let adoption = Adoption { plan: "plan-1".into(), dialect: None, accepted: vec![Accepted::unchanged(8)] };
    let list = (&event, &changed);
    let e = adopt(&mut p.gdt, &mut p.register, &mut env, Principal::Human, list, adoption).unwrap_err();
    assert_eq!(e.code(), "report.bad_params");
}

/// The same in the other order, and with a balloon that a person put there with a free lower number.
#[test]
fn a_balloon_from_elsewhere_makes_a_proposal_stale() {
    let mut p = Project::new("vector_bracket.pdf");
    let params = p.asme();
    let old = p.propose(&params);
    p.adopt(Principal::Human, &old, None, vec![Accepted::unchanged(5)]).unwrap();
    let new = p.propose(&params);
    p.adopt(Principal::Human, &old, None, vec![Accepted::unchanged(1)]).unwrap();
    let e = p.adopt(Principal::Human, &new, None, vec![Accepted::unchanged(6)]).unwrap_err();
    assert_eq!((e.code(), p.register.list(p.rev).len()), ("report.proposal_stale", 2));

    let second = &new.proposals[1];
    assert!(second.balloons.is_empty() && second.characteristic.is_some());
    let characteristic = CharId::parse("0199c82e-46a0-775c-844c-000000000001").unwrap();
    let chars = BTreeSet::from([characteristic.clone()]);
    let by_hand = AddBalloonParams {
        drawing_rev: p.rev,
        sheet: second.sheet,
        characteristic,
        anchor: second.anchor,
        label: second.label,
        number: Some(2),
        insert: false,
        zone: None,
    };
    let env = RegisterEnv { sheets: &p.drawings, chars: &chars };
    let there = p.register.add_balloon(&env, &mut p.ids, &by_hand).unwrap().id;
    let e = p.adopt(Principal::Human, &new, None, vec![Accepted::unchanged(second.number)]).unwrap_err();
    assert_eq!(e.code(), "report.proposal_stale");

    // Made while the scan had another size, so what was found is somewhere else on it now.
    let mut p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("Ø6.6 ±0.1", 5000, 5000)];
    let list = p.propose(&params);
    let (w, h) = list.sheets[0].size.unwrap();
    for size in [None, Some((w, h + 1)), Some((w - 1, h)), Some((w, h))] {
        let mut before = list.clone();
        before.sheets[0].size = size;
        let got = p.adopt(Principal::Human, &before, None, vec![Accepted::unchanged(1)]);
        let want = (size != Some((w, h))).then_some("report.proposal_stale");
        assert_eq!(got.err().map(|e| e.code().to_string()).as_deref(), want, "{size:?}");
    }

    // A balloon that was there when the list was made is named by the proposal and does not hinder it.
    let p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("Ø6.6 ±0.1 ↧ 12.0 ±0.5", 5000, 5000)];
    let list = p.propose(&params);
    assert_eq!(list.proposals.len(), 2);
    let mut p = p;
    let first = p.adopt(Principal::Human, &list, None, vec![Accepted::unchanged(1)]).unwrap()[0].balloon().id;
    let rest = p.propose(&params);
    assert!(rest.proposals.len() == 2 && rest.proposals.iter().all(|p| p.balloons == [first] && first != there));
    p.adopt(Principal::Human, &rest, None, vec![Accepted::unchanged(3)]).unwrap();
}

/// A callout that is complete in the PDF is never ready with a text that was read from the picture: the drawing
/// says ±0.1, not ±0.15.
#[test]
fn a_candidate_does_not_complete_what_is_complete() {
    let p = Project::new("split_callouts.pdf");
    let mut params = p.asme();
    let alone = p.propose(&params).proposals;
    let last = alone.iter().find(|p| raw(p) == "20.0 ±0.1").unwrap();
    let area = last.callout.bbox;
    for (text, x) in [("5", area.x1 + 20), ("1", area.x0 - 230), ("°", area.x1 + 20), ("SEE", area.x0 - 750)] {
        params.ocr_candidates = vec![p.ocr(text, x, area.y0)];
        let got = p.propose(&params).proposals;
        let here: Vec<&Proposal> = got.iter().filter(|p| raw(p).contains("20.0 ±0.1")).collect();
        assert_eq!((got.len(), here.len()), (4, 1), "{text}: {got:?}");
        let marked = here[0].remarks.contains(&Remark::OcrText) && here[0].remarks.contains(&Remark::Unclear);
        assert!(marked && here[0].characteristic.is_none(), "{text}: {:?}", here[0]);
        assert_eq!(got.iter().filter(|p| p.characteristic.is_some()).count(), 3, "{text}");
    }
}

/// A letter that the PDF draws with lines is in no text, so the frame is not ready. With that letter from a
/// vision program it is, and it is marked.
#[test]
fn a_candidate_can_add_what_the_pdf_only_draws() {
    let p = Project::new("drawn_frames.pdf");
    let mut params = p.asme();
    // The third sheet is the large frame without B, whose compartment is from 65.2 to 72.2 mm.
    let sheet = p.drawings.get_revision(p.rev).unwrap().sheets[2];
    let here = |params: &ProposeBalloons| {
        let mut all = p.propose(params).proposals;
        all.retain(|p| p.sheet == sheet);
        assert_eq!(all.len(), 1);
        all.remove(0)
    };
    let alone = here(&params);
    assert_eq!((raw(&alone), alone.characteristic.is_some()), ("⌖ Ø0.5 A C", false));
    for (letter, ready) in [("B", true), ("±", false)] {
        params.ocr_candidates = vec![OcrCandidate { sheet, ..p.ocr(letter, 6765, 4175) }];
        let got = here(&params);
        assert_eq!(raw(&got), format!("⌖ Ø0.5 A {letter} C"));
        assert_eq!(got.characteristic.is_some(), ready, "{got:?}");
        assert!(got.remarks.contains(&Remark::OcrText));
    }
}

/// A callout that goes on beyond the edge of the sheet is not ready.
#[test]
fn a_callout_at_the_edge_may_be_cut_off() {
    let p = Project::new("cut_off.pdf");
    let got = p.propose(&p.asme());
    assert_eq!(got.sheets[0].off_sheet, 1);
    let ready: Vec<(&str, bool)> = got.proposals.iter().map(|p| (raw(p), p.characteristic.is_some())).collect();
    assert_eq!(ready, [("⌖|Ø0.5|A|B", false), ("12.0 ±0.1", true)]);
    assert!(got.proposals[0].remarks.contains(&Remark::Unclear));
}

/// What becomes a ready characteristic, and why the others do not.
#[test]
fn only_what_the_model_can_hold_is_ready() {
    use Remark::{DialectNeeded, KindNotSupported, MissingLimits, NotCarried, NotMeasured, Unclear, UnitDoubtful};
    let p = Project::new("empty_sheet.pdf");
    let (asme, iso) = (Some(Dialect::Asme), Some(Dialect::Iso));
    let cases: &[(&str, Option<Dialect>, Result<&str, Remark>)] = &[
        ("12.0 ±0.1", asme, Ok("Length")),
        ("Ø11.985 - 12.015", asme, Ok("Diameter")),
        ("SØ12.0 ±0.1", asme, Ok("SphericalDiameter")),
        ("SR12.0 ±0.1", asme, Ok("SphericalRadius")),
        ("CR12.0 ±0.1", asme, Ok("Radius")),
        ("□12.0 ±0.1", asme, Ok("Square")),
        ("↧ 12.0 ±0.1", asme, Ok("Depth")),
        ("45° ±1°", asme, Ok("Angle")),
        ("Ø12.0 H7", asme, Ok("Diameter")),
        ("Ø12.0 g6", asme, Ok("Diameter")),
        ("Ø12.0 H7/g6", asme, Err(NotCarried)),
        ("12.0 H7", asme, Err(NotCarried)),
        ("12.5", asme, Err(MissingLimits)),
        ("(12.5)", asme, Err(NotMeasured)),
        ("C0.5 ±0.1", asme, Err(KindNotSupported)),
        ("M8x1.25", asme, Err(KindNotSupported)),
        ("12.0 ±0.1 FOO", asme, Err(Unclear)),
        ("12.0 ±0.1 IN", asme, Err(Unclear)),
        ("12.0 ±50 µm", asme, Err(Unclear)),
        (".500 ±.005", asme, Err(UnitDoubtful)),
        ("⌖|0.1|A||C", asme, Err(Unclear)),
        ("⌖||0.1|A", asme, Err(Unclear)),
        ("⌖|Ø0.1Ⓜ|A|BⓂ|C", asme, Ok("Position")),
        ("⌖|0.1|A-B", asme, Ok("Position")),
        ("⌖|0.1|A-BⓂ", asme, Err(NotCarried)),
        ("⌖|Ø0.1Ⓟ|A", asme, Err(NotCarried)),
        ("∥|0.1Ⓣ|A", asme, Ok("Parallelism")),
        ("⌒|0.1", asme, Ok("LineProfile")),
        ("⌓|0.1|A", asme, Ok("SurfaceProfile")),
        ("↗|0.1|A", asme, Ok("CircularRunout")),
        ("○|0.1", asme, Ok("Circularity")),
        ("○|Ø0.1", asme, Err(NotCarried)),
        ("◎|Ø0.1|A", asme, Ok("Concentricity")),
        ("◎|Ø0.1|A", iso, Ok("Coaxiality")),
        ("◎|Ø0.1|A", None, Err(DialectNeeded)),
        ("⏥|0.1", None, Ok("Flatness")),
    ];
    for (text, dialect, want) in cases {
        let got = p.one(text, *dialect);
        let is = got.characteristic.as_ref().map(kind);
        assert_eq!(is.as_deref(), want.ok(), "{text}: {:?} {:?}", got.remarks, got.callout);
        if let Err(why) = want {
            assert!(got.remarks.contains(why), "{text}: {:?}", got.remarks);
        }
        // Every ready one is accepted by the command that it is meant for.
        if want.is_ok() && *dialect == asme {
            let mut p = Project::new("empty_sheet.pdf");
            let mut params = p.asme();
            params.ocr_candidates = vec![p.ocr(text, 5000, 5000)];
            let proposals = p.propose(&params);
            let made = p.adopt(Principal::Human, &proposals, None, vec![Accepted::unchanged(1)]);
            assert!(made.is_ok(), "{text}: {:?}", made.map(|_| ()));
        }
    }
    let four = p.one("4X 12.0 ±0.1", asme);
    assert_eq!(four.remarks, [Remark::KindAssumed, Remark::SeveralFeatures, Remark::OcrText]);
}

/// The members of a ready characteristic.
#[test]
fn ready_characteristics_say_what_is_drawn() {
    let p = Project::new("empty_sheet.pdf");
    let value = |t: &str| p.one(t, Some(Dialect::Asme)).characteristic.unwrap().to_value();
    let fit = at(&value("Ø12.0 g6"), &["dimension", "limits", "fit"]);
    assert_eq!(fit, json(r#"{"form":"g","grade":"6","zone":"SHAFT"}"#));
    let hole = at(&value("Ø12.0 H7"), &["dimension", "limits", "fit"]);
    assert_eq!(hole, json(r#"{"form":"H","grade":"7","zone":"HOLE"}"#));
    let limits = at(&value("Ø11.985 - 12.015"), &["dimension", "limits", "linear"]);
    let want = r#"{"as_limits":true,"max":{"text":"12.015","unit":"mm"},"min":{"text":"11.985","unit":"mm"}}"#;
    assert_eq!(limits, json(want));
    let angle = value("45° ±1°");
    assert_eq!(at(&angle, &["nominal", "target", "angle"]), json(r#"{"text":"45","unit":"deg"}"#));
    assert_eq!(at(&angle, &["dimension", "limits", "angular", "max"]), json(r#"{"text":"+1","unit":"deg"}"#));
    assert_eq!(at(&value("CR12.0 ±0.1"), &["dimension", "controlled_radius"]), CValue::Bool(true));
    assert_eq!(at(&value("12.0 IN ±0.1 IN"), &["nominal", "target", "length", "unit"]), s("in"));

    let segment = |t: &str| obj(&arr(&at(&value(t), &["fcf", "segments"]))[0]).clone();
    let datum = |label: &str, material: &str, rank: &str| {
        format!(
            r#"{{"datum":{{"datum":{{"component":"ACTUAL","label":"{label}","material":"{material}"}}}},
                "precedence":{{"known":"{rank}"}}}}"#
        )
    };
    let position = segment("⌖|Ø0.1Ⓜ|A|BⓂ|C");
    let want = [datum("A", "NONE", "PRIMARY"), datum("B", "MAXIMUM", "SECONDARY"), datum("C", "NONE", "TERTIARY")];
    assert_eq!(position["datums"], json(&format!("[{}]", want.join(","))));
    assert_eq!((&position["zone_shape"], st(&position["material"])), (&json(r#"{"diametrical":{}}"#), "MAXIMUM"));
    assert_eq!(st(&segment("⌖|Ø0.1ⓂⓇ|A")["material"]), "MAXIMUM_RPR");
    let compound = segment("⌖|0.1|A-B");
    assert_eq!(compound["zone_shape"], json(r#"{"non_diametrical":{}}"#));
    assert_eq!(arr(&at(&arr(&compound["datums"])[0], &["datum", "compound", "members"])).len(), 2);
    let parallel = segment("∥|0.1Ⓣ|A");
    assert_eq!((&parallel["tangent_plane"], st(&parallel["material"])), (&CValue::Bool(true), "NONE"));
    assert_eq!(parallel["zone_shape"], json(r#"{"planar":{}}"#));
    assert!(!segment("⏥|0.1").contains_key("material"));
    assert_eq!(at(&value("○|0.1Ⓕ"), &["definition", "free_state"]), CValue::Bool(true));
}

/// Several requirements on one line are proposed apart, and the ones without a balloon stay.
#[test]
fn one_line_with_several_requirements() {
    let mut p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("Ø6.6 ±0.1 ↧ 12.0 ±0.5", 5000, 5000)];
    let first = p.propose(&params);
    assert_eq!(first.proposals.len(), 2);
    assert_ne!(first.proposals[0].label, first.proposals[1].label);
    p.adopt(Principal::Human, &first, None, vec![Accepted::unchanged(1)]).unwrap();
    let second = p.propose(&params);
    assert_eq!(second.proposals.len(), 2);
    assert!(second.proposals.iter().all(|p| p.remarks.contains(&Remark::BalloonAtSamePlace)));
    // The balloon that is there keeps its place.
    let taken = p.register.list(p.rev)[0].label;
    assert!(second.proposals.iter().all(|p| p.label != taken));
    p.adopt(Principal::Human, &second, None, vec![Accepted::unchanged(3)]).unwrap();
    let third = p.propose(&params);
    assert_eq!((third.proposals.len(), third.sheets[0].already_ballooned), (0, 2));
}

/// Numbers go on over the sheets; a text beyond the edge gets none; a choice of sheets is kept to.
#[test]
fn a_drawing_with_two_sheets() {
    let p = Project::new("two_sheets.pdf");
    let sheets = p.drawings.get_revision(p.rev).unwrap().sheets.clone();
    let mut params = p.asme();
    let list = |got: &Proposals| -> Vec<(u32, SheetId, String)> {
        got.proposals.iter().map(|p| (p.number, p.sheet, raw(p).to_string())).collect()
    };
    let got = p.propose(&params);
    let want = [(1, 0, "10.0 ±0.1"), (2, 0, "12.0 ±0.1"), (3, 1, "20.0 ±0.2")];
    assert_eq!(list(&got), want.map(|(n, i, t): (u32, usize, &str)| (n, sheets[i], t.to_string())));
    let off: Vec<u32> = got.sheets.iter().map(|s| s.off_sheet).collect();
    assert_eq!(off, [1, 0]);
    params.sheets = Some(vec![sheets[1], sheets[1]]);
    let got = p.propose(&params);
    assert_eq!(list(&got), [(1, sheets[1], "20.0 ±0.2".to_string())]);
    assert_eq!(got.sheets.len(), 1);
    // The order in which the sheets are named does not matter.
    params.sheets = Some(vec![sheets[1], sheets[0]]);
    assert_eq!(p.propose(&params), p.propose(&p.asme()));
}

/// A balloon that a person moved far away: no new one is on its leader line, and the leader line of
/// no new one crosses a balloon.
#[test]
fn a_long_leader_line_stays_free() {
    let mut p = Project::new("scanned_only.pdf");
    let mut params = p.asme();
    params.ocr_candidates = vec![p.ocr("7.5 ±0.1", 3000, 4900)];
    let got = p.propose(&params);
    let id = p.adopt(Principal::Human, &got, None, vec![Accepted::unchanged(1)]).unwrap()[0].balloon().id;
    let (anchor, label) = (SheetPoint::new(4000, 5000), SheetPoint::new(16000, 5000));
    let moved = MoveBalloonParams { balloon: id, sheet: None, anchor: Some(anchor), label: Some(label) };
    let all = BTreeSet::from([p.register.get(id).unwrap().characteristic.clone()]);
    p.register.move_balloon(&RegisterEnv { sheets: &p.drawings, chars: &all }, &moved).unwrap();
    // The first place that is tried for it is on the line, 5 mm above and to the right.
    params.ocr_candidates.push(p.ocr("8.5 ±0.1", 8000, 5520));
    // Every requirement of a line has its balloon; the ones that came first are in the way of the others.
    let line = p.ocr(&format!("Ø6.6 ±0.1{}", " ↧ 12.0 ±0.5".repeat(11)), 0, 0);
    params.ocr_candidates.push(OcrCandidate { bbox: SheetRect::new(6000, 15000, 12000, 15350), ..line });
    let got = p.propose(&params).proposals;
    assert_eq!(got.len(), 13);
    assert!(
        !got[0].remarks.contains(&Remark::NoFreePlace) && got[0].label.y > 5000 + BALLOON_RADIUS_CMM,
        "{:?}",
        got[0]
    );
    assert_places_are_free(&p, &got);
}

/// Callouts at places without any order, near to each other: balloons also keep off leader lines.
#[test]
fn callouts_without_order() {
    let p = Project::new("scanned_only.pdf");
    let (w, h) = p.drawings.bounds(p.sheet()).unwrap();
    let mut seed = 1_u64;
    let mut next = |n: i64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        i64::try_from(seed >> 33).unwrap() % n
    };
    for _ in 0..12 {
        let mut params = p.asme();
        let mut taken: Vec<SheetRect> = Vec::new();
        while taken.len() < 70 {
            let c = p.ocr(&format!("{}.5±1", taken.len() + 10), 100 + next(w - 1700), 100 + next(h - 600));
            let b = c.bbox;
            let near = |t: &SheetRect| b.x0 < t.x1 + 900 && t.x0 < b.x1 + 900 && b.y0 < t.y1 + 500 && t.y0 < b.y1 + 500;
            if !taken.iter().any(near) {
                taken.push(b);
                params.ocr_candidates.push(c);
            }
        }
        let got = p.propose(&params).proposals;
        assert_eq!(got.len(), taken.len());
        assert_places_are_free(&p, &got);
    }
}

/// A sheet full of callouts: every balloon has a free place or says that it has none.
#[test]
fn a_crowded_sheet() {
    let p = Project::new("scanned_only.pdf");
    let (w, h) = p.drawings.bounds(p.sheet()).unwrap();
    for (dx, dy, all_free) in [(3500, 2400, true), (2000, 600, false)] {
        let mut params = p.asme();
        for y in (100..h - 400).step_by(dy) {
            for x in (100..w - 1400).step_by(dx) {
                let n = params.ocr_candidates.len() + 1;
                params.ocr_candidates.push(p.ocr(&format!("{n}.5±1"), x, y));
            }
        }
        let got = p.propose(&params).proposals;
        assert_eq!(got.len(), params.ocr_candidates.len());
        let hidden = got.iter().filter(|p| p.remarks.contains(&Remark::NoFreePlace)).count();
        assert_eq!(hidden == 0, all_free, "{hidden} of {}", got.len());
        assert_places_are_free(&p, &got);
    }
}

#[test]
fn zones() {
    let zone = |g: ZoneGrid, x, y| g.zone(SheetPoint::new(x, y), (42000, 29700)).unwrap_or_default();
    assert_eq!([zone(GRID, 0, 0), zone(GRID, 42000, 29700), zone(GRID, 5250, 7424)], ["A1", "D8", "A2"]);
    let asme = ZoneGrid { numbers_from_right: true, letters_from_bottom: true, ..GRID };
    assert_eq!([zone(asme, 0, 0), zone(asme, 42000, 29700)], ["D8", "A1"]);
    // The ninth letter is J.
    let fine = ZoneGrid { rows: 24, area: Some(SheetRect::new(1000, 1000, 41000, 25000)), ..GRID };
    assert_eq!([zone(fine, 1000, 9500), zone(fine, 999, 9500), zone(fine, 1000, 25000)], ["J1", "", "Z1"]);
    let empty = ZoneGrid { area: Some(SheetRect::new(5, 5, 5, 5)), ..GRID };
    assert_eq!(zone(empty, 5, 5), "");
    for g in [GRID, asme, fine] {
        assert_eq!(ZoneGrid::from_value(&g.to_value()), Ok(g));
    }
}

/// Refusals by what the drawing is.
#[test]
fn calls_that_do_not_fit_the_drawing_are_refused() {
    let p = Project::new("scanned_only.pdf");
    let fails = |change: &dyn Fn(&mut ProposeBalloons)| {
        let mut params = p.asme();
        change(&mut params);
        propose_balloons(&p.env(), &params).unwrap_err().code().to_string()
    };
    let other = SheetId::parse("01930000-0000-7000-8000-0000000000ff").unwrap();
    let rev = DrawingRevId::parse("01930000-0000-7000-8000-0000000000fe").unwrap();
    let candidate = p.ocr("12.0", 5000, 5000);
    assert_eq!(fails(&|q| q.drawing_rev = rev), "report.not_found");
    assert_eq!(fails(&|q| q.sheets = Some(vec![p.sheet(), other])), "report.not_found");
    let elsewhere = OcrCandidate { sheet: other, ..candidate.clone() };
    assert_eq!(fails(&|q| q.ocr_candidates = vec![elsewhere.clone()]), "report.not_found");
    let (w, h) = p.drawings.bounds(p.sheet()).unwrap();
    for bbox in [SheetRect::new(-1, 0, 5, 5), SheetRect::new(0, 0, w + 1, 5), SheetRect::new(0, 0, 5, h + 1)] {
        let e = fails(&|q| q.ocr_candidates = vec![candidate.clone(), OcrCandidate { bbox, ..candidate.clone() }]);
        assert_eq!(e, "report.balloon_off_sheet");
    }
    let many = |n: usize| -> Vec<OcrCandidate> {
        // Far enough apart to be separate lines.
        let one = |i: usize| {
            let (x, y) = (i64::try_from(i % 50).unwrap() * 400, i64::try_from(i / 50).unwrap() * 100);
            OcrCandidate { bbox: SheetRect::new(x, y, x + 90, y + 30), font_h_cmm: 30, ..p.ocr("12.5", 0, 0) }
        };
        (0..n).map(one).collect()
    };
    let mut params = p.asme();
    params.ocr_candidates = many(MAX_PROPOSALS);
    assert_eq!(p.propose(&params).proposals.len(), MAX_PROPOSALS);
    assert_eq!(fails(&|q| q.ocr_candidates = many(MAX_PROPOSALS + 1)), "report.limit_exceeded");
    let mut params = p.asme();
    params.ocr_candidates = (0..300).map(|_| p.ocr(&"x".repeat(4000), 0, 0)).collect();
    for c in &mut params.ocr_candidates {
        c.bbox = SheetRect::new(0, 0, 100, 100);
    }
    assert_eq!(ProposeBalloons::from_value(&params.to_value()).unwrap_err().code(), "report.limit_exceeded");
}

/// Refusals by the form of the parameters.
#[test]
fn malformed_calls_are_refused() {
    let p = Project::new("scanned_only.pdf");
    let read = |change: &dyn Fn(&mut Map)| {
        let mut params = p.asme();
        params.zone_grid = Some(GRID);
        params.ocr_candidates = vec![p.ocr("12.0", 5000, 5000)];
        let mut m = obj(&params.to_value()).clone();
        change(&mut m);
        ProposeBalloons::from_value(&CValue::Obj(m)).map_err(|e| e.code().to_string())
    };
    assert!(read(&|_| ()).is_ok());
    assert_eq!(read(&|m| m.retain(|k, _| k == "drawing_rev")), Ok(ProposeBalloons::new(p.rev)));
    let bad = Err("report.bad_params".to_string());
    for (key, value) in [
        ("drawing_rev", CValue::Null),
        ("drawing_rev", s("x")),
        ("dialect", s("asme")),
        ("default_unit", s("deg")),
        ("default_unit", CValue::Bool(true)),
        ("sheets", s("x")),
        ("sheets", json(r#"["x"]"#)),
        ("extra", CValue::Null),
        ("ocr_candidates", CValue::Null),
    ] {
        assert_eq!(read(&|m| drop(m.insert(key.into(), value.clone()))), bad, "{key}");
    }
    for (key, value) in
        [("columns", "0"), ("columns", "100"), ("columns", "08"), ("rows", "25"), ("numbers_from", "top"), ("x", "1")]
    {
        let grid = |m: &mut Map| {
            let CValue::Obj(g) = m.get_mut("zone_grid").unwrap() else { panic!("grid") };
            g.insert(key.into(), s(value));
        };
        assert_eq!(read(&grid), bad, "{key}");
    }
    let with = |key: &str, value: CValue| {
        read(&|m: &mut Map| {
            let CValue::Arr(a) = m.get_mut("ocr_candidates").unwrap() else { panic!("candidates") };
            let CValue::Obj(c) = &mut a[0] else { panic!("candidate") };
            c.insert(key.into(), value.clone());
        })
    };
    for (key, value) in [
        ("angle_mdeg", "360000"),
        ("angle_mdeg", "-1"),
        ("angle_mdeg", "090000"),
        ("font_h_cmm", "0"),
        ("font_h_cmm", "100001"),
        ("x", "1"),
    ] {
        assert_eq!(with(key, s(value)), bad, "{key}");
    }
    assert_eq!(with("text", s(&"9".repeat(4097))), Err("report.text_invalid".to_string()));
    let too_many = |m: &mut Map| {
        let CValue::Arr(a) = m.get_mut("ocr_candidates").unwrap() else { panic!("candidates") };
        *a = vec![a[0].clone(); MAX_OCR_CANDIDATES + 1];
    };
    assert_eq!(read(&too_many), Err("report.limit_exceeded".to_string()));
}

/// AC-4: another drawing state, other parameters or another digest do not replay.
#[test]
fn changed_events_do_not_replay() {
    let mut p = Project::new("vector_bracket.pdf");
    let (result, event) = execute(&p.env(), &p.asme().to_value()).unwrap();
    let v = event.to_value();
    assert_eq!(ProposeEvent::from_value(&v), Ok(event.clone()));
    let change = |path: &[&str], to: CValue| {
        let mut m = obj(&v).clone();
        let inner = match path {
            [_] => &mut m,
            [k, ..] => match m.get_mut(*k).unwrap() {
                CValue::Obj(inner) => inner,
                _ => panic!("object"),
            },
            [] => panic!("path"),
        };
        inner.insert(path.last().unwrap().to_string(), to);
        ProposeEvent::from_value(&CValue::Obj(m))
    };
    for (path, to) in [
        (&["params", "dialect"][..], s("ISO")),
        (&["params", "default_unit"], s("in")),
        (&["result_digest"], s(&format!("sha256:{}", "0".repeat(64)))),
    ] {
        assert_eq!(change(path, to).unwrap().replay(&p.env()), ReplayOutcome::Divergent, "{path:?}");
    }
    for (path, to) in [
        (&["kind"][..], s("report.propose_balloons@2")),
        (&["params", "extra"], s("x")),
        (&["extra"], s("x")),
        (&["params", "dialect"], s("x")),
        (&["result_digest"], s("x")),
    ] {
        assert_eq!(change(path, to).unwrap_err().code(), "report.store_invalid", "{path:?}");
    }
    p.adopt(Principal::Human, &result, None, vec![Accepted::unchanged(1)]).unwrap();
    assert_eq!(event.replay(&p.env()), ReplayOutcome::Divergent);
}

/// Parameters and results conform to the schemas that the registry publishes.
#[test]
fn the_published_schemas_fit() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 1);
    let id = format!("{}@{}", defs[0].id.as_str(), defs[0].major);
    assert_eq!((id.as_str(), defs[0].side_effect.as_str()), (PROPOSE_BALLOONS, "W1"));
    let params = Compiled::compile(&defs[0].params_schema).unwrap();
    let result = Compiled::compile(&defs[0].result_schema).unwrap();

    let p = Project::new("vector_bracket.pdf");
    let mut q = p.asme();
    q.zone_grid = Some(GRID);
    let texts = ["Ø6.6 THRU ⌴ Ø11 ↧ 6.8", "ALL DIMENSIONS IN MM", "0.5x45° ±1°", "⌖|SØ0.1|A-B", ".5 IN"];
    for (t, y) in texts.iter().zip([24000, 24900, 25800, 26700, 27600]) {
        q.ocr_candidates.push(p.ocr(t, 8000, y));
    }
    assert!(params.evaluate(&q.to_value(), &NoHooks).is_ok());
    let got = p.propose(&q);
    assert!(got.proposals.len() >= 19 && got.sheets[0].notes.len() == 1, "{}", got.proposals.len());
    assert!(result.evaluate(&got.to_value(), &NoHooks).is_ok());
    assert!(params.evaluate(&ProposeBalloons::new(p.rev).to_value(), &NoHooks).is_ok());
    for bad in [r#"{}"#, r#"{"drawing_rev":"x"}"#] {
        assert!(params.evaluate(&json(bad), &NoHooks).is_err(), "{bad}");
    }
    let scan = Project::new("scanned_only.pdf");
    assert!(result.evaluate(&scan.propose(&scan.asme()).to_value(), &NoHooks).is_ok());
}
