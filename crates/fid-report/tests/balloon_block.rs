//! Acceptance tests for `RPT.BALLOON.BLOCK` (`fid_report::balloon::block`, AC-1..AC-6).
//!
//! The expected contents come from `fixtures/rpt/balloon/ballooned_a3/ballooned_a3.json`,
//! written by the independent Python oracle `make_fixture.py` next to it (never by this code).
//! The calls of the command are labelled by hand from the spec's rules.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::dprof::CharId;
use fid_kdec::{NotDecidableReason, Outcome};
use fid_project::{Bits, IdError, ObservationSource, Uuid};
use fid_replay::ReplayOutcome;
use fid_report::balloon::auto_text::SheetRect;
use fid_report::balloon::block::{
    command_defs, execute, preview_set_drawing_balloon, resolve, DrawingContent, DrawingKind, DrawingPayload, LeftOut,
    Scale, SetDrawingBalloon, Sources, DRAWING_KIND, MAX_SCALE_TERM,
};
use fid_report::balloon::register::{self, BalloonRegister, Placement, RegisterEnv, RenumberMode, SheetPoint};
use fid_report::balloon::sheet::{digest_bytes, DeterministicV7Gen, DrawingRevId, SheetId, SheetInfo};
use fid_report::blocks::text::register_text_kinds;
use fid_report::doc::{
    add_block, create_report, replay_exact, AddBlock, BlockKindId, CreateReport, KindRegistry, MemoryBackend,
    ReportError, ReportEvent, StoredReport, Untrusted, SET_DRAWING_BALLOON, SET_IMAGE_BLOCK,
};
use fid_report::fmt::Catalog;
use fid_report::layout::frame::BlockFrame;
use fid_store::cas::BlobRef;

type Map = BTreeMap<String, CValue>;

fn v7(tag: u8, seq: u8) -> Uuid {
    Uuid::from_bytes([0x01, 0x93, 0, 0, 0, tag, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, seq])
}

/// The sheets of the fixture, all of one drawing revision, and a fourth that is not ready.
#[derive(Clone)]
struct Sheets {
    of: BTreeMap<SheetId, (i64, i64)>,
    blocked: SheetId,
    scan: Option<(SheetId, BlobRef)>,
}

impl SheetInfo for Sheets {
    fn bounds(&self, s: SheetId) -> Option<(i64, i64)> {
        self.of.get(&s).copied()
    }
    fn revision(&self, s: SheetId) -> Option<DrawingRevId> {
        (self.of.contains_key(&s) || s == self.blocked).then(revision)
    }
    fn image(&self, s: SheetId) -> Option<BlobRef> {
        self.scan.filter(|(of, _)| *of == s).map(|(_, b)| b)
    }
    fn ready(&self, s: SheetId) -> bool {
        self.of.contains_key(&s)
    }
}

fn revision() -> DrawingRevId {
    DrawingRevId::new(v7(0xd0, 1)).unwrap()
}

fn obj(v: &CValue) -> &Map {
    match v {
        CValue::Obj(m) => m,
        other => panic!("not an object: {other:?}"),
    }
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    obj(v).get(k).unwrap_or_else(|| panic!("missing key {k}"))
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

fn int(v: &CValue) -> i64 {
    st(v).parse().unwrap()
}

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

struct World {
    fixture: CValue,
    keys: BTreeMap<String, SheetId>,
    sheets: Sheets,
    outcomes: BTreeMap<CharId, Outcome>,
    catalog: Catalog,
}

impl World {
    fn new() -> World {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/rpt/balloon/ballooned_a3/ballooned_a3.json");
        let fixture = parse(&std::fs::read(path).unwrap()).unwrap();
        let (mut keys, mut of) = (BTreeMap::new(), BTreeMap::new());
        for (i, (key, size)) in obj(get(&fixture, "sheets")).iter().enumerate() {
            let id = SheetId::new(v7(0x5e, u8::try_from(i).unwrap())).unwrap();
            keys.insert(key.clone(), id);
            of.insert(id, (int(&arr(size)[0]), int(&arr(size)[1])));
        }
        let outcome = |v: &CValue| match st(v) {
            "CONFORMS" => Outcome::Conforms,
            "NONCONFORMS" => Outcome::Nonconforms,
            "INDETERMINATE" => Outcome::Indeterminate,
            "NOT_DECIDABLE" => Outcome::NotDecidable(NotDecidableReason::LabelOnly),
            other => panic!("{other}"),
        };
        let outcomes =
            obj(get(&fixture, "outcomes")).iter().map(|(c, v)| (CharId::parse(c).unwrap(), outcome(v))).collect();
        let sheets = Sheets { of, blocked: SheetId::new(v7(0x5e, 99)).unwrap(), scan: None };
        World { fixture, keys, sheets, outcomes, catalog: Catalog::english() }
    }

    fn register(&self, set: &str) -> BalloonRegister {
        let balloons = arr(get(get(&self.fixture, "sets"), set));
        let char = |b: &CValue| CharId::parse(&format!("C{}", st(&arr(b)[0]))).unwrap();
        let chars: BTreeSet<CharId> = balloons.iter().map(char).collect();
        let env = RegisterEnv { sheets: &self.sheets, chars: &chars };
        let mut ids = DeterministicV7Gen::new(1_760_000_000_000);
        let mut reg = BalloonRegister::new();
        for b in balloons {
            let n = |i: usize| int(&arr(b)[i]);
            let place = Placement {
                drawing_rev: revision(),
                sheet: self.keys[st(&arr(b)[1])],
                anchor: SheetPoint { x: n(2), y: n(3) },
                label: SheetPoint { x: n(4), y: n(5) },
                number: Some(u32::try_from(n(0)).unwrap()),
                insert: false,
                zone: None,
            };
            reg.add_balloon(&env, &mut ids, &place.with(char(b))).unwrap();
        }
        reg
    }

    /// A payload of the fixture, with the sheet's ID for its key.
    fn payload(&self, v: &CValue) -> DrawingPayload {
        let mut m = obj(v).clone();
        let id = self.keys[st(get(v, "sheet"))].to_string();
        m.insert("sheet".to_string(), CValue::Str(id));
        let payload = DrawingPayload::from_value(&CValue::Obj(m.clone())).unwrap();
        assert_eq!(payload.to_value(), CValue::Obj(m));
        payload
    }

    fn whole(&self, key: &str) -> DrawingPayload {
        let sheet = self.keys[key];
        DrawingPayload { sheet, crop: None, scale: None, outcome_marking: true, show_leaders: true }
    }

    fn resolve(&self, p: &DrawingPayload, reg: &BalloonRegister, frame: &BlockFrame) -> DrawingContent {
        let World { sheets, outcomes, catalog, .. } = self;
        resolve(p, frame, Sources { register: reg, sheets, outcomes, catalog }).unwrap()
    }
}

fn frame(w: i64, h: i64) -> BlockFrame {
    BlockFrame { x: -300, y: 4000, w, h }
}

fn refusal(e: &ReportError) -> (&'static str, String, &'static str) {
    match e {
        ReportError::InvalidBlockPayload(p) => (e.code(), p.field().to_string(), p.reason()),
        other => (other.code(), String::new(), ""),
    }
}

// ------------------------------------------------------------------ content

/// AC-1, AC-3, AC-4 and every other case of the oracle, as whole contents.
#[test]
fn the_contents_are_those_of_the_oracle() {
    let w = World::new();
    let cases = arr(get(&w.fixture, "cases"));
    assert!(cases.len() > 20);
    for case in cases {
        let name = st(get(case, "name"));
        let payload = w.payload(get(case, "payload"));
        let size = arr(get(case, "frame"));
        let got = w.resolve(&payload, &w.register(st(get(case, "set"))), &frame(int(&size[0]), int(&size[1])));
        let mut want = obj(get(case, "content")).clone();
        want.insert("image".to_string(), CValue::Null);
        want.insert("sheet".to_string(), CValue::Str(payload.sheet.to_string()));
        assert_eq!(got.to_value(), CValue::Obj(want), "{name}");
    }
}

/// AC-1 without the fixture's expectations.
#[test]
fn half_size_divides_every_anchor_by_two() {
    let w = World::new();
    let reg = w.register("ten");
    let got = w.resolve(&w.whole("A3"), &reg, &frame(21000, 14850));
    let stored = reg.list(revision());
    assert_eq!(got.glyphs.len(), 10);
    for (i, (g, b)) in got.glyphs.iter().zip(&stored).enumerate() {
        assert_eq!(g.number as usize, i + 1);
        assert_eq!((2 * g.anchor.x, 2 * g.anchor.y), (b.anchor.x, b.anchor.y));
    }
    assert!(got.excluded.is_empty() && got.cut.is_empty());
}

/// AC-2: a renumbering shows without a change of the block.
#[test]
fn a_new_number_shows_at_once() {
    let w = World::new();
    let mut reg = w.register("ten");
    let payload = w.whole("A3");
    let before = w.resolve(&payload, &reg, &frame(21000, 14850));
    let nine = reg.list(revision())[8].id;
    reg.renumber_balloon(revision(), RenumberMode::from_parts("set", Some(nine), Some(11)).unwrap()).unwrap();
    let after = w.resolve(&payload, &reg, &frame(21000, 14850));
    let numbers = |c: &DrawingContent| c.glyphs.iter().map(|g| g.number).collect::<Vec<_>>();
    assert_eq!(numbers(&before), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(numbers(&after), [1, 2, 3, 4, 5, 6, 7, 8, 10, 11]);
    assert_eq!((after.glyphs[9].anchor, after.glyphs[9].label), (before.glyphs[8].anchor, before.glyphs[8].label));
}

/// REQ-004: the image stays apart, and a PDF sheet has none.
#[test]
fn the_image_of_a_scanned_sheet_is_a_reference() {
    let mut w = World::new();
    let reg = w.register("mixed");
    let blob = BlobRef { digest: digest_bytes(b"scan"), size: 4 };
    w.sheets.scan = Some((w.keys["A4"], blob));
    let a4 = w.resolve(&w.whole("A4"), &reg, &frame(21000, 29700));
    assert_eq!(a4.image, Some(blob));
    let want = format!(r#"{{"digest":"{}","size":"4"}}"#, blob.digest.as_str());
    assert_eq!(get(&a4.to_value(), "image"), &json(&want));
    assert_eq!(w.resolve(&w.whole("ODD"), &reg, &frame(21000, 29700)).image, None);
}

/// What was right when the block was set is checked again: a scanned sheet can get another size.
#[test]
fn a_sheet_that_changed_is_refused() {
    let mut w = World::new();
    let reg = w.register("ten");
    let a3 = w.keys["A3"];
    let crop = SheetRect::new(0, 0, 42000, 29700);
    let payload = DrawingPayload { crop: Some(crop), ..w.whole("A3") };
    let run = |w: &World, p: &DrawingPayload, f: &BlockFrame| {
        let World { sheets, outcomes, catalog, .. } = w;
        resolve(p, f, Sources { register: &reg, sheets, outcomes, catalog }).map(|_| ()).map_err(|e| refusal(&e))
    };
    let code = "report.invalid_block_payload";
    let refused = |field: &str, reason| Err((code, field.to_string(), reason));
    assert_eq!(run(&w, &payload, &frame(21000, 14850)), Ok(()));
    for (w, h) in [(99, 14850), (21000, 99), (200_001, 14850), (21000, -1)] {
        assert_eq!(run(&World::new(), &payload, &frame(w, h)), refused("/frame", "bad_size"));
    }
    for size in [(41999, 29700), (42000, 29699)] {
        w.sheets.of.insert(a3, size);
        assert_eq!(run(&w, &payload, &frame(21000, 14850)), refused("/crop", "outside_the_sheet"));
    }
    w.sheets.of.remove(&a3);
    assert_eq!(run(&w, &payload, &frame(21000, 14850)), refused("/sheet", "no_such_sheet"));
    w.sheets.blocked = a3;
    assert_eq!(run(&w, &payload, &frame(21000, 14850)), refused("/sheet", "sheet_not_ready"));
}

/// REQ-012: a balloon that is no longer on its sheet is not called cropped.
#[test]
fn a_balloon_off_a_sheet_that_shrank() {
    let mut w = World::new();
    let reg = w.register("ten");
    w.sheets.of.insert(w.keys["A3"], (20000, 14000));
    // Anchor n is at (4000 n, 2000 + 2400 n): 5 is on the edge, and 6 is off the sheet.
    let got = w.resolve(&w.whole("A3"), &reg, &frame(20000, 14000));
    let off: Vec<_> = (6..=10).map(|n| (n, LeftOut::OutsideSheet)).collect();
    assert_eq!((got.glyphs.len(), got.excluded), (5, off.clone()));
    let crop = Some(SheetRect::new(0, 0, 8000, 14000));
    let got = w.resolve(&DrawingPayload { crop, ..w.whole("A3") }, &reg, &frame(8000, 14000));
    let cropped = (3..=5).map(|n| (n, LeftOut::OutsideCrop));
    assert_eq!((got.glyphs.len(), got.excluded), (2, cropped.chain(off).collect()));
}

/// A crop that no reader gives is refused too.
#[test]
fn a_crop_made_in_code_is_checked() {
    let w = World::new();
    let reg = w.register("ten");
    let World { sheets, outcomes, catalog, .. } = &w;
    let run = |(x0, y0, x1, y1)| {
        let payload = DrawingPayload { crop: Some(SheetRect { x0, y0, x1, y1 }), ..w.whole("A3") };
        let from = Sources { register: &reg, sheets, outcomes, catalog };
        resolve(&payload, &frame(21000, 14850), from).map(|_| ()).map_err(|e| refusal(&e).2)
    };
    assert_eq!(run((0, 0, 42000, 29700)), Ok(()));
    for c in [(9, 0, 5, 9), (0, 9, 9, 5), (5, 0, 5, 9), (0, 5, 9, 5)] {
        assert_eq!(run(c), Err("empty"), "{c:?}");
    }
    for c in [(-1, 0, 9, 9), (0, -1, 9, 9), (0, 0, 42001, 9), (0, 0, 9, 29701)] {
        assert_eq!(run(c), Err("outside_the_sheet"), "{c:?}");
    }
}

/// The marks are tokens of the design system.
#[test]
fn every_mark_is_a_token() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tokens/status.json");
    let tokens = parse(&std::fs::read(path).unwrap()).unwrap();
    let w = World::new();
    let got = w.resolve(&w.whole("A3"), &w.register("ten"), &frame(21000, 14850));
    let mut seen = BTreeSet::new();
    for mark in got.glyphs.iter().map(|g| g.outcome.as_ref().unwrap()) {
        let name = mark.colour_role.strip_prefix("status.").unwrap();
        assert_eq!(st(get(get(get(&tokens, "cues"), name), "glyph")), mark.symbol);
        assert!(obj(get(get(&tokens, "themes"), "light")).contains_key(name));
        seen.insert(name);
    }
    assert_eq!(seen.len(), 5);
}

/// The budget of the spec is 20 ms for 2000 balloons in a release build; this bound only
/// catches a wrong order of growth.
#[test]
fn two_thousand_balloons() {
    let w = World::new();
    let chars: BTreeSet<CharId> = (1..=2000).map(|n| CharId::parse(&format!("C{n}")).unwrap()).collect();
    let env = RegisterEnv { sheets: &w.sheets, chars: &chars };
    let mut reg = BalloonRegister::new();
    let (mut ids, p) = (DeterministicV7Gen::new(1_760_000_000_000), SheetPoint { x: 10000, y: 10000 });
    for c in &chars {
        let place = Placement {
            drawing_rev: revision(),
            sheet: w.keys["A3"],
            anchor: p,
            label: p,
            number: None,
            insert: false,
            zone: None,
        };
        reg.add_balloon(&env, &mut ids, &place.with(c.clone())).unwrap();
    }
    let start = Instant::now();
    let got = w.resolve(&w.whole("A3"), &reg, &frame(21000, 14850));
    println!("2000 balloons: {:?}", start.elapsed());
    assert_eq!(got.glyphs.len(), 2000);
    assert!(start.elapsed().as_secs() < 5);
}

// ------------------------------------------------------------------ command

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities here")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

struct Counter(u64);

impl ObservationSource for Counter {
    fn now_ms(&mut self) -> Result<u64, IdError> {
        Ok(1_763_510_400_000 + self.0)
    }
    fn random_bits(&mut self, n: u32) -> Result<Bits, IdError> {
        self.0 += 1;
        Bits::new(n, u128::from(self.0))
    }
}

fn kinds() -> KindRegistry {
    let mut k = KindRegistry::new();
    k.register(Box::new(DrawingKind)).unwrap();
    register_text_kinds(&mut k).unwrap();
    k
}

/// A report with a drawing block for `sheet` and a text block.
struct Doc {
    backend: MemoryBackend,
    report: Uuid,
    drawing: Uuid,
    text: Uuid,
}

impl Doc {
    fn new(w: &World) -> Doc {
        let (k, mut ids, project) = (kinds(), Counter(0), v7(1, 1));
        let mut backend = MemoryBackend::new(project);
        let title = Untrusted::text("Bracket").unwrap();
        let report = create_report(&mut backend, &k, &mut ids, &CreateReport { project, title }).unwrap();
        let page = report.pages()[0].id().uuid();
        let report = report.id().uuid();
        let mut add = |kind: &str, payload: CValue| {
            let params = AddBlock { report, page, after: None, kind: BlockKindId::new(kind), payload };
            add_block(&mut backend, &k, &mut ids, &params).unwrap().uuid()
        };
        let drawing = add(DRAWING_KIND, w.whole("A4").to_value());
        let text = add("text", json(r#"{"runs":[],"schema":"text_block@1"}"#));
        Doc { backend, report, drawing, text }
    }

    fn run(&mut self, w: &World, params: &CValue) -> Result<CValue, ReportError> {
        execute(SET_DRAWING_BALLOON, params, &mut self.backend, &kinds(), &w.sheets)
    }

    /// `{block, report}` and what `more` adds or replaces.
    fn params(&self, more: &str) -> CValue {
        let mut m = obj(&json(more)).clone();
        m.entry("block".to_string()).or_insert(CValue::Str(self.drawing.to_string()));
        m.entry("report".to_string()).or_insert(CValue::Str(self.report.to_string()));
        CValue::Obj(m)
    }
}

#[test]
fn the_command_replaces_the_payload() {
    let w = World::new();
    let mut doc = Doc::new(&w);
    let defs = command_defs().unwrap();
    assert_eq!((defs.len(), defs[0].id.as_str(), defs[0].major), (1, "report.set_drawing_balloon", 1));
    let params_schema = Compiled::compile(&defs[0].params_schema).unwrap();
    let result_schema = Compiled::compile(&defs[0].result_schema).unwrap();
    let sheet = w.keys["A3"].to_string();
    let crop = r#"{"x0":"0","x1":"42000","y0":"100","y1":"29700"}"#;
    let calls = [
        (
            format!(r#"{{"sheet":"{sheet}","crop":{crop},"scale":"1:2","outcome_marking":true,"show_leaders":false}}"#),
            format!(r#"{{"sheet":"{sheet}","crop":{crop},"scale":"1:2","outcome_marking":true,"show_leaders":false}}"#),
        ),
        // What is left out gets its default, not what the block had.
        (
            format!(r#"{{"sheet":"{sheet}"}}"#),
            format!(r#"{{"sheet":"{sheet}","crop":null,"scale":null,"outcome_marking":false,"show_leaders":true}}"#),
        ),
    ];
    for (call, want) in calls {
        let params = doc.params(&call);
        assert!(params_schema.evaluate(&params, &NoHooks).is_ok());
        let (before, text) = (doc.backend.journal().len(), doc.text);
        let typed = SetDrawingBalloon::from_value(&params).unwrap();
        let preview = preview_set_drawing_balloon(&doc.backend, &kinds(), &w.sheets, &typed).unwrap();
        assert_eq!(doc.backend.journal().len(), before, "a preview journals nothing");

        let got = doc.run(&w, &params).unwrap();
        assert!(result_schema.evaluate(&got, &NoHooks).is_ok());
        assert_eq!(get(&got, "payload"), &json(&want));
        assert_eq!(preview.payload().value(), &json(&want));
        assert_eq!(st(get(&got, "block")), doc.drawing.to_string());
        assert_eq!((st(get(&got, "kind")), st(get(&got, "kind_version"))), ("drawing", "1"));
        assert_eq!(doc.backend.journal().len(), before + 1);

        let event = doc.backend.journal_values().pop().unwrap();
        assert_eq!(st(get(&event, "type")), SET_DRAWING_BALLOON);
        assert_eq!(get(get(&event, "payload"), "value"), &json(&want));
        assert_eq!(ReportEvent::from_value(&event).unwrap().to_value(), event);
        let stored = doc.backend.journal().last().unwrap().report();
        let report = doc.backend.stored(&stored).unwrap().open(&stored, &kinds()).unwrap();
        assert_eq!(report.block(&doc.drawing).unwrap().payload().value(), &json(&want));
        assert!(report.block(&text).is_some());
    }
}

/// What a form or an agent reads in the definition is what the handler does.
#[test]
fn the_definition_says_what_the_handler_does() {
    let w = World::new();
    let def = &command_defs().unwrap()[0];
    assert_eq!(get(&def.to_value(), "side_effect"), &CValue::Str("W2".into()));
    let properties = get(&def.params_schema, "properties");
    let default = |k: &str| get(get(properties, k), "default").clone();
    let no = CValue::Bool(false);
    assert_eq!((default("outcome_marking"), default("show_leaders")), (no, CValue::Bool(true)));
    assert_eq!((default("crop"), default("scale")), (CValue::Null, CValue::Null));

    // The schema and the reader take the same scales, and the largest sheet can be cropped.
    let doc = Doc::new(&w);
    let schema = Compiled::compile(&def.params_schema).unwrap();
    let sheet = w.keys["A3"].to_string();
    let takes = |more: &str| {
        let params = doc.params(&format!(r#"{{"sheet":"{sheet}",{more}}}"#));
        schema.evaluate(&params, &NoHooks).is_ok()
    };
    for s in ["1:1", "9999:1", "1:9999", "10:25", "0:1", "1:0", "01:2", "1:02", "10000:1", "1:10000", "1:2:3", "", "1"]
    {
        assert_eq!(takes(&format!(r#""scale":"{s}""#)), Scale::parse(s).is_some(), "{s}");
    }
    for (side, good) in [("10000000", true), ("99999999", true), ("100000000", false), ("007", false), ("+7", false)] {
        assert_eq!(takes(&format!(r#""crop":{{"x0":"0","x1":"{side}","y0":"0","y1":"{side}"}}"#)), good, "{side}");
    }
}

/// AC-5: every refusal, and that it changes nothing.
#[test]
fn a_refused_call_changes_nothing() {
    let w = World::new();
    let mut doc = Doc::new(&w);
    let (a3, odd) = (w.keys["A3"].to_string(), w.keys["ODD"].to_string());
    let id = |n: u8| v7(0x77, n).to_string();
    let schema = Compiled::compile(&command_defs().unwrap()[0].params_schema).unwrap();
    let crop = |sheet: &str, x0, y0, x1, y1| {
        format!(r#"{{"sheet":"{sheet}","crop":{{"x0":"{x0}","x1":"{x1}","y0":"{y0}","y1":"{y1}"}}}}"#)
    };
    let payload = "report.invalid_block_payload";
    let bad = "report.bad_params";
    let long = "1".repeat(400);
    // The last flag: the schema refuses the call too.
    let cases: Vec<(String, (&str, &str, &str), bool)> = vec![
        (format!(r#"{{"sheet":"{}"}}"#, id(1)), (payload, "/sheet", "no_such_sheet"), false),
        (format!(r#"{{"sheet":"{}"}}"#, w.sheets.blocked), (payload, "/sheet", "sheet_not_ready"), false),
        (r#"{"sheet":"A3"}"#.into(), (payload, "/sheet", "not_a_sheet_id"), true),
        (r#"{"sheet":null}"#.into(), (payload, "/sheet", "not_a_sheet_id"), true),
        ("{}".into(), (payload, "/sheet", "missing"), true),
        (crop(&a3, 0, 0, 42001, 29700), (payload, "/crop", "outside_the_sheet"), false),
        (crop(&a3, 0, 0, 42000, 29701), (payload, "/crop", "outside_the_sheet"), false),
        (crop(&odd, 0, 0, 42000, 29700), (payload, "/crop", "outside_the_sheet"), false),
        (crop(&a3, -1, 0, 100, 100), (payload, "/crop", "outside_the_sheet"), true),
        (crop(&a3, 0, -1, 100, 100), (payload, "/crop", "outside_the_sheet"), true),
        (crop(&a3, 5, 0, 5, 100), (payload, "/crop", "empty"), false),
        (crop(&a3, 0, 5, 100, 5), (payload, "/crop", "empty"), false),
        (crop(&a3, 100, 0, 5, 100), (payload, "/crop", "not_a_rectangle"), false),
        (crop(&a3, 0, 100, 5, 0), (payload, "/crop", "not_a_rectangle"), false),
        (format!(r#"{{"sheet":"{a3}","crop":{{"x0":"0"}}}}"#), (payload, "/crop", "not_a_rectangle"), true),
        (format!(r#"{{"sheet":"{a3}","crop":[]}}"#), (payload, "/crop", "not_a_rectangle"), true),
        (
            format!(r#"{{"sheet":"{a3}","crop":{{"x0":"0","x1":"9","y0":"0","y1":"9","z":"1"}}}}"#),
            (payload, "/crop", "not_a_rectangle"),
            true,
        ),
        (
            format!(r#"{{"sheet":"{a3}","crop":{{"x0":"0","x1":"{long}","y0":"0","y1":"9"}}}}"#),
            (payload, "/crop", "not_a_rectangle"),
            true,
        ),
        (
            format!(r#"{{"sheet":"{a3}","outcome_marking":"yes"}}"#),
            (payload, "/outcome_marking", "not_a_boolean"),
            true,
        ),
        (format!(r#"{{"sheet":"{a3}","show_leaders":null}}"#), (payload, "/show_leaders", "not_a_boolean"), true),
        (format!(r#"{{"sheet":"{a3}","dry_run":true}}"#), (payload, "/dry_run", "unknown_field"), true),
        (format!(r#"{{"sheet":"{a3}","scale":2}}"#), (payload, "/scale", "not_a_scale"), true),
        (format!(r#"{{"sheet":"{a3}","report":"x"}}"#), (bad, "", ""), true),
        (format!(r#"{{"sheet":"{a3}","block":7}}"#), (bad, "", ""), true),
        (format!(r#"{{"sheet":"{a3}","report":"{}"}}"#, id(2)), ("report.not_found", "", ""), false),
        (format!(r#"{{"sheet":"{a3}","block":"{}"}}"#, id(3)), ("report.not_found", "", ""), false),
        (format!(r#"{{"sheet":"{a3}","block":"{}"}}"#, doc.text), (payload, "/kind", "not_drawing_block"), false),
    ];
    let report = doc.backend.journal().last().unwrap().report();
    let before: (usize, StoredReport) = (doc.backend.journal().len(), doc.backend.stored(&report).unwrap().clone());
    for (call, (code, field, reason), by_schema) in cases {
        let params = doc.params(&call);
        assert_eq!(schema.evaluate(&params, &NoHooks).is_err(), by_schema, "{call}");
        let e = doc.run(&w, &params).unwrap_err();
        assert_eq!(refusal(&e), (code, field.to_string(), reason), "{call}");
        assert_eq!(doc.backend.journal().len(), before.0, "{call}");
        assert_eq!(doc.backend.stored(&report).unwrap(), &before.1, "{call}");
    }
    assert_eq!(doc.run(&w, &CValue::Null).unwrap_err().code(), bad);
    let params = doc.params(&format!(r#"{{"sheet":"{a3}"}}"#));
    let other = execute(SET_IMAGE_BLOCK, &params, &mut doc.backend, &kinds(), &w.sheets);
    assert_eq!(other.unwrap_err().code(), bad);
}

#[test]
fn scales() {
    for (text, terms) in [("1:1", (1, 1)), ("1:2", (1, 2)), ("2:4", (2, 4)), ("9999:1", (MAX_SCALE_TERM, 1))] {
        let s = Scale::parse(text).unwrap();
        assert_eq!((s.num(), s.den()), terms);
        assert_eq!(Scale::new(terms.0, terms.1), Some(s));
    }
    let refused = [
        "", ":", "1", "1:", ":1", "0:1", "1:0", "01:2", "1:02", "+1:2", "1: 2", "1:2:3", "1/2", "10000:1", "1:10000",
        "١:٢",
    ];
    for text in refused {
        assert_eq!(Scale::parse(text), None, "{text}");
    }
    assert_eq!((Scale::new(0, 1), Scale::new(1, 0)), (None, None));
    assert_eq!((Scale::new(MAX_SCALE_TERM + 1, 1), Scale::new(1, MAX_SCALE_TERM + 1)), (None, None));
}

/// AC-6: both journals are replayed, and the content is the same to the byte.
#[test]
fn replay_gives_the_same_content() {
    let w = World::new();
    let mut doc = Doc::new(&w);
    let sheet = w.keys["A3"];
    doc.run(&w, &doc.params(&format!(r#"{{"sheet":"{sheet}","outcome_marking":true}}"#))).unwrap();
    let mut reg = w.register("ten");
    let nine = reg.list(revision())[8].id;
    reg.renumber_balloon(revision(), RenumberMode::from_parts("set", Some(nine), Some(11)).unwrap()).unwrap();

    let content = |backend_block: &CValue, reg: &BalloonRegister| {
        let payload = DrawingPayload::from_value(backend_block).unwrap();
        to_canonical_bytes(&w.resolve(&payload, reg, &frame(21000, 14850)).to_value()).unwrap()
    };
    let id = doc.backend.journal().last().unwrap().report();
    let live = doc.backend.stored(&id).unwrap().open(&id, &kinds()).unwrap();
    let want = content(live.block(&doc.drawing).unwrap().payload().value(), &reg);

    let run = replay_exact(&doc.backend.journal_values(), &kinds(), v7(1, 1));
    assert_eq!(run.outcome, ReplayOutcome::Identical);
    let chars: BTreeSet<CharId> = reg.list(revision()).into_iter().map(|b| b.characteristic).collect();
    let env = RegisterEnv { sheets: &w.sheets, chars: &chars };
    let again = register::replay_exact(reg.journal(), &env);
    assert_eq!(again.outcome, ReplayOutcome::Identical);
    let replayed = run.reports[&id].0.block(&doc.drawing).unwrap().payload().value().clone();
    assert_eq!(content(&replayed, &again.register), want);

    // A changed payload, or the event on a block of another kind, is not replayed.
    let mut events = doc.backend.journal_values();
    let last = events.len() - 1;
    let CValue::Obj(mut event) = events[last].clone() else { panic!() };
    let mut payload = obj(&event["payload"]).clone();
    payload.insert("value".to_string(), w.whole("ODD").to_value());
    event.insert("payload".to_string(), CValue::Obj(payload));
    events[last] = CValue::Obj(event.clone());
    assert_eq!(replay_exact(&events, &kinds(), v7(1, 1)).first_mismatch, Some(last));
    event.insert("block".to_string(), CValue::Str(doc.text.to_string()));
    events[last] = CValue::Obj(event);
    assert_ne!(replay_exact(&events, &kinds(), v7(1, 1)).outcome, ReplayOutcome::Identical);
}
