//! Acceptance criteria of spec node `RPT.BALLOON.AUTO.EXPORT`.
//!
//! The balloons and the expected table come from the independent reference
//! `fixtures/rpt/balloon/auto/export/make_fixture.py`; results and refusals are labelled by hand.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::result_large_err,
    clippy::disallowed_types,
    clippy::disallowed_methods
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{CreateEnv, GdtState};
use fid_gdt::chars::dprof::{Branch, CharId, KeyVocabulary};
use fid_gdt::chars::model::{Characteristic, Wire};
use fid_gdt::chars::qpid::{CounterRng, QpidAssigner};
use fid_gdt::chars::record::EvaluationBasis;
use fid_gdt::chars::spec::{load_project, PlanId};
use fid_io_reg::{Principal, RootAccess, RootId, RootSet};
use fid_kdec::{Catalog as RuleCatalog, Decision, EvidenceBasis, NotDecidableReason, Outcome, RuleRef};
use fid_kunc::UncertaintyStatement;
use fid_num::fmt::Unit;
use fid_num::kdec::Decimal;
use fid_project::Uuid;
use fid_report::balloon::auto_export::{command_defs, Form3Result, Form3Row, PackError, PackSources, Requirement};
use fid_report::balloon::auto_text::{extract_pdf_page, TextRun};
use fid_report::balloon::char::{execute, CharBalloonEnv};
use fid_report::balloon::register::BalloonRegister;
use fid_report::balloon::sheet::{
    add_drawing_balloon, AddDrawingParams, DeterministicV7Gen, DrawingRevId, DrawingStore, ImportEnv,
    MemoryDrawingBlobs, RevisionId, SheetId,
};
use fid_report::fmt::{
    fmt_outcome, fmt_value, Characteristic as FmtCharacteristic, DefaultDecimals, FmtContext, InterpretationStatus,
    LimitSet, LimitUnit, LocaleRules, SiValue, UnitOverride, ValueKind, ValueRecord,
};
use fid_report_out::balloon_pack::{check, form3_csv, prepare, BalloonPackError, BalloonPackResult, PackRequest};
use fid_report_out::{ExportError, ExportSink};
use fid_types::Digest;

const STARTER: &str = include_str!("../../../fixtures/rpt/balloon/auto/export/form3-starter.csv");

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn read(name: &str) -> CValue {
    parse(&fs::read(fixtures().join(name)).unwrap()).unwrap()
}

fn get<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    match v {
        CValue::Obj(m) => m.get(key).unwrap_or_else(|| panic!("missing {key}")),
        other => panic!("not an object: {other:?}"),
    }
}

fn list(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("not a list: {other:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("not a text: {other:?}"),
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The bracket with its balloons, and an export root.
struct Project {
    drawings: DrawingStore,
    blobs: MemoryDrawingBlobs,
    register: BalloonRegister,
    gdt: GdtState,
    results: BTreeMap<CharId, Form3Result>,
    catalog: fid_report::fmt::Catalog,
    rev: DrawingRevId,
    sheet: SheetId,
    second: Option<SheetId>,
    dialect: &'static str,
    /// Balloons placed so far, so that no two get the same ID.
    placed: u64,
    dir: PathBuf,
    roots: RootSet,
    local: BTreeSet<RootId>,
}

impl Project {
    /// `test` names the folder of the export root.
    fn new(test: &str, drawing: &str) -> Project {
        Project::of(test, "auto", drawing, &[])
    }

    /// With the drawing `drawing` of an import root; `own` is one with the file `own.pdf`, which has the
    /// content `own`.
    fn of(test: &str, import: &str, drawing: &str, own: &[u8]) -> Project {
        let dir = std::env::temp_dir().join(format!("fid-balloon-pack-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("root")).unwrap();
        fs::create_dir_all(dir.join("own")).unwrap();
        fs::write(dir.join("own/own.pdf"), own).unwrap();
        let mut roots = RootSet::new();
        let id = RootId::new("exports").unwrap();
        roots.insert(id.clone(), RootAccess::Export, dir.join("root"));
        roots.insert(RootId::new("shared").unwrap(), RootAccess::Export, dir.join("root"));
        roots.insert(RootId::new("auto").unwrap(), RootAccess::Import, fixtures().join("rpt/balloon/auto"));
        roots.insert(RootId::new("sheets").unwrap(), RootAccess::Import, fixtures().join("io/reg/plugin/draw"));
        roots.insert(RootId::new("own").unwrap(), RootAccess::Import, dir.join("own"));

        let (mut drawings, mut blobs) = (DrawingStore::new(), MemoryDrawingBlobs::default());
        let mut ids = DeterministicV7Gen::new(1_765_600_000_000);
        let mut env = ImportEnv { roots: &roots, principal: Principal::Agent, blobs: &mut blobs, ids: &mut ids };
        let part = [0x01, 0x90, 0, 0, 0, 2, 0x70, 0, 0x80, 0, 0, 0, 0, 0, 0, 1];
        let added = add_drawing_balloon(
            &mut drawings,
            &mut env,
            &AddDrawingParams {
                part_rev: RevisionId::new(Uuid::from_bytes(part)).unwrap(),
                file: format!("root://{import}/{drawing}"),
                drawing_number: "BRK-01".into(),
                revision_label: "A".into(),
                title: None,
                dry_run: false,
            },
        )
        .unwrap();

        let vocabulary = read("gdt/dprof/vocabulary.json");
        let vocabulary = KeyVocabulary::new(list(get(&vocabulary, "keys")).iter().map(st)).unwrap();
        let project = to_canonical_bytes(&read("gdt/spec/plan_asme.fidproj")).unwrap();
        let (specs, profiles) = load_project(&project, &vocabulary).unwrap();
        Project {
            rev: added.drawing_rev.id,
            sheet: added.sheets[0].id,
            second: added.sheets.get(1).map(|s| s.id),
            dialect: "ASME",
            placed: 0,
            drawings,
            blobs,
            register: BalloonRegister::new(),
            gdt: GdtState::new(specs, profiles),
            results: BTreeMap::new(),
            catalog: fid_report::fmt::Catalog::english(),
            dir,
            roots,
            local: [id].into(),
        }
    }

    /// The bracket with the 15 balloons of the fixture.
    fn bracket(test: &str) -> Project {
        let mut p = Project::new(test, "vector_bracket.pdf");
        let pack = read("rpt/balloon/auto/export/pack.json");
        p.add(list(get(&pack, "balloons")));
        p
    }

    fn add(&mut self, balloons: &[CValue]) {
        self.add_as(Principal::Human, self.sheet, balloons);
    }

    fn add_as(&mut self, who: Principal, sheet: SheetId, balloons: &[CValue]) {
        let plans: BTreeSet<PlanId> = [PlanId::parse("plan-1").unwrap()].into();
        let mut rng = CounterRng::new(809 + self.placed, 1_765_600_000_000 + self.placed);
        let mut balloon_ids = DeterministicV7Gen::new(1_765_700_000_000 + self.placed * 1000);
        self.placed += 1;
        for b in balloons {
            let taken: Vec<Uuid> = Vec::new();
            let mut ids = QpidAssigner::new(Uuid::NIL, &mut rng, &taken);
            let mut env = CharBalloonEnv {
                gdt: CreateEnv { ids: &mut ids, plans: &plans },
                sheets: &self.drawings,
                balloon_ids: &mut balloon_ids,
            };
            let params = object([
                ("anchor", get(b, "anchor").clone()),
                ("characteristic", get(b, "characteristic").clone()),
                ("dialect", text(self.dialect)),
                ("drawing_rev", text(&self.rev.to_string())),
                ("label", get(b, "label").clone()),
                ("number", get(b, "number").clone()),
                ("plan", text("plan-1")),
                ("sheet", text(&sheet.to_string())),
                ("zone", get(b, "zone").clone()),
            ]);
            execute(&mut self.gdt, &mut self.register, &mut env, who, &params, false)
                .unwrap_or_else(|e| panic!("balloon {}: {e}", st(get(b, "number"))));
        }
    }

    fn from(&self) -> PackSources<'_> {
        PackSources {
            drawings: &self.drawings,
            blobs: &self.blobs,
            register: &self.register,
            characteristics: &self.gdt,
            branch: Branch::Working,
            results: &self.results,
            catalog: &self.catalog,
        }
    }

    fn sink(&self) -> ExportSink<'_> {
        ExportSink::new(&self.roots, &self.local)
    }

    fn request(&self, more: &[(&str, CValue)]) -> PackRequest {
        let mut params = object([("drawing_rev", text(&self.rev.to_string())), ("out_dir", text("root://exports"))]);
        let CValue::Obj(m) = &mut params else { unreachable!() };
        m.extend(more.iter().map(|(k, v)| ((*k).to_string(), v.clone())));
        PackRequest::from_value(&params).unwrap()
    }

    fn run(&self, more: &[(&str, CValue)]) -> Result<BalloonPackResult, BalloonPackError> {
        prepare(&self.request(more), self.from(), &self.sink(), Principal::Agent)?.place()
    }

    /// Names and contents in the folder that the export root is in, sorted.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        for (folder, at) in [("", self.dir.clone()), ("root/", self.dir.join("root"))] {
            for e in fs::read_dir(at).unwrap().map(|e| e.unwrap()).filter(|e| e.path().is_file()) {
                out.push((format!("{folder}{}", e.file_name().to_str().unwrap()), fs::read(e.path()).unwrap()));
            }
        }
        out.sort();
        out
    }

    fn runs(&self, pdf: &[u8]) -> Vec<TextRun> {
        extract_pdf_page(self.sheet, pdf, 0, true).unwrap().map.runs
    }

    /// Gives balloon `number` this length as its result, in metres.
    fn measure(&mut self, number: u32, metres: f64, outcome: Outcome, limits: (&str, &str)) {
        self.measure_as(number, metres, outcome, (Some(limits.0), Some(limits.1)), (ValueKind::Length, Unit::Mm));
    }

    fn measure_as(
        &mut self,
        number: u32,
        value: f64,
        outcome: Outcome,
        limits: (Option<&str>, Option<&str>),
        (kind, unit): (ValueKind, Unit),
    ) {
        let b = self.register.list(self.rev).into_iter().find(|b| b.number == number).unwrap();
        let statement = fs::read(fixtures().join("unc/stmt/valid/uec1_lpu.json")).unwrap();
        let statement = UncertaintyStatement::parse_canonical(&statement).unwrap();
        let no_rule = matches!(outcome, Outcome::NotDecidable(_));
        let rules = RuleCatalog::builtin().unwrap();
        let rule =
            (!no_rule).then(|| rules.resolve(&RuleRef::parse("dr:simple-acceptance@1").unwrap()).unwrap().clone());
        let decision = Decision::new(rule.as_ref(), outcome, Some(EvidenceBasis::of(&statement).unwrap())).unwrap();
        // Not readable as a signed-off record, so that the interpretation is provisional.
        let stored = b"{}";
        let record = ValueRecord {
            id: format!("r-{number}"),
            value: SiValue::new(value),
            basis: EvaluationBasis::Points,
            decision: (&decision).into(),
            statement: &statement,
            acceptance: None,
            transcription: None,
            gauge: None,
            record_digest: Digest::from_bytes(digest_bytes(stored).0),
            interpretation: InterpretationStatus::test_of_record_bytes(stored),
        };
        let limit = |s: Option<&str>| s.map(|s| Decimal::parse(s).unwrap());
        let characteristic = FmtCharacteristic {
            id: b.characteristic.as_str().to_string(),
            kind: Some(kind),
            unit,
            decimals: Some(2),
            limits: (limits != (None, None)).then(|| LimitSet {
                lower: limit(limits.0),
                upper: limit(limits.1),
                unit: LimitUnit::Si,
            }),
            nominal: None,
        };
        let context = FmtContext {
            locale: LocaleRules::new("en", "test-1", '.', Some(','), 3, 3, "-").unwrap(),
            units: UnitOverride::NONE,
            default_decimals: DefaultDecimals::initial(),
            catalog: &self.catalog,
        };
        let value = fmt_value(&record, &characteristic, &context).unwrap();
        let outcome = fmt_outcome(&record, &self.catalog).unwrap();
        self.results.insert(b.characteristic, Form3Result { value, outcome });
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sha(bytes: &[u8]) -> String {
    Digest::from_bytes(digest_bytes(bytes).0).as_str().to_string()
}

/// The records of a CSV file.
fn records(csv: &str) -> Vec<Vec<String>> {
    let (mut out, mut row, mut cell, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = csv.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {
                assert_eq!(chars.next(), Some('\n'));
                row.push(std::mem::take(&mut cell));
                out.push(std::mem::take(&mut row));
            }
            c => cell.push(c),
        }
    }
    assert!(!quoted && cell.is_empty() && row.is_empty());
    out
}

#[test]
fn the_bracket_preview_commits_to_the_exact_starter_csv_before_placement() {
    let p = Project::bracket("starter-digest");
    let preview = check(&p.request(&[]), p.from(), &p.sink(), Principal::Agent).unwrap();
    assert_eq!(st(get(&preview.to_value(), "csv_digest")), sha(STARTER.as_bytes()));
    assert!(p.files().is_empty());
}

#[test]
fn ac1_the_bracket_gives_a_ballooned_pdf_and_fifteen_rows() {
    let p = Project::bracket("ac1");
    let preview = check(&p.request(&[]), p.from(), &p.sink(), Principal::Agent).unwrap();
    assert_eq!(p.files(), [], "a dry run writes nothing");
    let prepared = prepare(&p.request(&[]), p.from(), &p.sink(), Principal::Agent).unwrap();
    let event = prepared.event().clone();
    let result = prepared.place().unwrap();
    assert_eq!(result, preview);

    let files = p.files();
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["root/ballooned.pdf", "root/form3-starter.csv"]);
    let [(_, pdf), (_, csv)] = &files[..] else { unreachable!() };
    assert_eq!(std::str::from_utf8(csv).unwrap(), STARTER);
    let rows = records(STARTER);
    assert_eq!(rows.len(), 16);
    assert!(rows.iter().skip(1).zip(1..).all(|(row, n)| row[0] == n.to_string() && row.len() == rows[0].len()));

    // Both digests in the result and in the event.
    let value = result.to_value();
    assert_eq!((st(get(&value, "pdf_digest")), st(get(&value, "csv_digest"))), (&*sha(pdf), &*sha(csv)));
    assert_eq!(st(get(&value, "pdf_path")), "root://exports/ballooned.pdf");
    assert_eq!(st(get(&value, "csv_path")), "root://exports/form3-starter.csv");
    assert_eq!((st(get(&value, "balloon_count")), st(get(&value, "row_count"))), ("15", "15"));
    let journaled: Vec<&str> = list(get(&event, "files")).iter().map(|f| st(get(f, "sha256"))).collect();
    assert_eq!(journaled, [&*sha(pdf), &*sha(csv)]);
    assert_eq!(st(get(&event, "type")), "report.export_balloon_pack@1");

    // The drawing as it came, and every number in its balloon.
    let source = fs::read(fixtures().join("rpt/balloon/auto/vector_bracket.pdf")).unwrap();
    assert!(pdf.starts_with(&source));
    assert_eq!(st(get(&event, "source")), sha(&source));
    let (before, after) = (p.runs(&source), p.runs(pdf));
    assert_eq!(after.len(), before.len() + 15);
    for b in p.register.list(p.rev) {
        let in_it = |r: &&TextRun| {
            (r.bbox.x0 + r.bbox.x1 - 2 * b.label.x).abs() <= 3
                && (r.bbox.y0..r.bbox.y1).contains(&b.label.y)
                && r.text.untrusted_value().as_str() == b.number.to_string()
        };
        assert_eq!(after.iter().filter(in_it).count(), 1, "balloon {}", b.number);
    }
}

#[test]
fn ac2_twice_gives_the_same_bytes_and_never_replaces_a_file() {
    let p = Project::bracket("ac2");
    p.run(&[]).unwrap();
    let first = p.files();
    let e = p.run(&[]).unwrap_err();
    assert_eq!(e.code(), "report.export_exists");
    assert_eq!(p.files(), first);
    let second = p.run(&[("base", text("again"))]).unwrap();
    assert_eq!(st(get(&second.to_value(), "csv_path")), "root://exports/again-form3-starter.csv");
    let files = p.files();
    assert_eq!(files.len(), 4);
    let of = |name: &str| files.iter().find(|(n, _)| n == name).unwrap().1.clone();
    assert_eq!(of("root/ballooned.pdf"), of("root/again-ballooned.pdf"));
    assert_eq!(of("root/form3-starter.csv"), of("root/again-form3-starter.csv"));
    // A project that was made again from the start gives the same table.
    let other = Project::bracket("ac2-other");
    other.run(&[]).unwrap();
    assert_eq!(other.files(), first);
}

#[test]
fn ac3_only_a_local_export_root_is_written_to() {
    let p = Project::bracket("ac3");
    let outside = p.dir.join("outside");
    for out_dir in [
        "../outside",
        outside.to_str().unwrap(),
        "root://exports/../outside",
        "root://exports/sub",
        "root://nowhere",
        "root://auto",
        "root://shared",
        "",
    ] {
        let e = p.run(&[("out_dir", text(out_dir))]).unwrap_err();
        assert_eq!(e.code(), "io.root_violation", "{out_dir}: {e}");
        let e = check(&p.request(&[("out_dir", text(out_dir))]), p.from(), &p.sink(), Principal::Human).unwrap_err();
        assert!(matches!(e, BalloonPackError::RootViolation(_)), "{out_dir}");
        assert_eq!(p.files(), [], "{out_dir}");
    }
    for base in ["../x", "a/b", "", ".x", "C:"] {
        let e = p.run(&[("base", text(base))]).unwrap_err();
        assert_eq!(e, BalloonPackError::Export(ExportError::NameInvalid.into()), "{base}");
        assert_eq!(p.files(), [], "{base}");
    }
}

/// No cell is a formula, at the start of a cell for a program that splits at commas, and at the start of a
/// line or after a semicolon for one that splits there.
#[test]
fn ac4_no_text_is_a_formula() {
    let p = Project::bracket("ac4");
    p.run(&[]).unwrap();
    let csv = String::from_utf8(p.files().remove(1).1).unwrap();
    let rows = records(&csv);
    assert_eq!((rows[13][2].as_str(), rows[15][2].as_str()), ("'=1+1", "'=CMD|'/C c'!A0"));
    assert_eq!(rows[15][3], "'=CMD|'/C calc'!A0");
    let is_number = |s: &str| {
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        digits.starts_with(|c: char| c.is_ascii_digit()) && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
    };
    for cell in rows.iter().flatten() {
        assert!(!cell.starts_with(['=', '+', '-', '@', '\t', '\r', '\n']) || is_number(cell), "{cell}");
    }
    for part in csv.split([';', '\n']) {
        assert!(!part.trim_start().starts_with(['=', '+', '-', '@']), "{part}");
    }
}

#[test]
fn only_plain_numeric_quantities_keep_their_authored_plus() {
    let row = |upper: &str, unit| Form3Row {
        number: 1,
        sheet: 1,
        zone: Some("+0.1".into()),
        requirement: Requirement { upper: Some(upper.into()), unit, ..Requirement::default() },
        standards: vec![],
        result: None,
    };
    let quantity = |s: &str| row(s, Some("mm".into()));
    for value in ["+0.1", "+0.000", "+10", "+12.050"] {
        let fields = &records(&form3_csv(&[quantity(value)]))[1];
        assert_eq!(fields[7], value);
        assert_eq!(fields[2], "'+0.1");
    }
    assert_eq!(records(&form3_csv(&[row("+0.1", None)]))[1][7], "'+0.1");
    for invalid in ["+", "+-1", "++1", "+1+2", "+1e3", "+.5", "+2.", "+01", "+0.1 mm", "+1,2", "+1.2.3", "+３"] {
        assert_eq!(records(&form3_csv(&[quantity(invalid)]))[1][7], format!("'{invalid}"));
    }
    assert_eq!(records(&form3_csv(&[quantity("+0.1;=1")]))[1][7], "'+0.1;'=1");
}

#[test]
fn results_are_shown_as_the_formatter_wrote_them() {
    let mut p = Project::bracket("results");
    p.measure(1, 0.12004, Outcome::Conforms, ("0.1199", "0.1201"));
    p.measure(2, 0.06007, Outcome::Nonconforms, ("0.05995", "0.06005"));
    p.measure(3, 0.012, Outcome::NotDecidable(NotDecidableReason::RuleMissing), ("0.01195", "0.01205"));
    let only = [("include_unmeasured", CValue::Bool(false)), ("outcome_marking", CValue::Bool(true))];
    let result = p.run(&only).unwrap();
    assert_eq!((result.balloon_count, result.row_count), (15, 3), "all balloons stay on the drawing");
    let files = p.files();
    let rows = records(std::str::from_utf8(&files[1].1).unwrap());
    assert_eq!(rows.len(), 4);
    let got: Vec<[&str; 3]> = rows[1..].iter().map(|r| [&*r[13], &*r[14], &*r[15]]).collect();
    assert_eq!(got[0], ["120.04", "mm", "conforms (dr:simple-acceptance@1)"]);
    assert_eq!(got[1], ["60.07", "mm", "nonconforms (dr:simple-acceptance@1)"]);
    assert_eq!(got[2][..2], ["12.00", "mm"]);
    assert!(got[2][2].starts_with("not decidable"), "{}", got[2][2]);
    for row in &rows[1..] {
        assert_eq!(row[16].matches("interpretation: provisional").count(), 1, "{}", row[16]);
    }
    // The drawing shows the decisions, and says nothing of them without the marking.
    p.run(&[("base", text("plain"))]).unwrap();
    let files = p.files();
    let second_lines = |name: &str| {
        let pdf = &files.iter().find(|(n, _)| n == name).unwrap().1;
        String::from_utf8_lossy(pdf).lines().filter(|l| l.ends_with("h S")).count()
    };
    assert_eq!((second_lines("root/ballooned.pdf"), second_lines("root/plain-ballooned.pdf")), (1, 0));
}

/// One balloon for `2X` asks for two features, and one of them has no result.
#[test]
fn a_callout_for_several_features_says_how_many_results_are_missing() {
    let mut p = Project::new("features", "vector_bracket.pdf");
    let pack = read("rpt/balloon/auto/export/pack.json");
    let mut bore = list(get(&pack, "balloons")).iter().find(|b| st(get(b, "number")) == "4").unwrap().clone();
    if let CValue::Obj(balloon) = &mut bore {
        if let Some(CValue::Obj(characteristic)) = balloon.get_mut("characteristic") {
            let count = object([("name", text("drawing_count")), ("value", text("2"))]);
            characteristic.insert("ext_attrs".to_owned(), CValue::Arr(vec![count]));
        }
    }
    p.add(&[bore]);
    let required = |p: &Project, base: &str| {
        p.run(&[("base", text(base))]).unwrap();
        let (_, csv) = p.files().into_iter().find(|(n, _)| n.ends_with(&format!("{base}-form3-starter.csv"))).unwrap();
        records(std::str::from_utf8(&csv).unwrap())[1][11].clone()
    };
    let before = required(&p, "before");
    assert!(before.contains("number of features: 2") && !before.contains("missing"), "{before}");
    p.measure(4, 0.0065, Outcome::Conforms, ("0.0065", "0.006515"));
    let after = required(&p, "after");
    assert!(after.contains("one result for 2 features: 1 missing"), "{after}");
}

/// A number that says less than was found is a text with the marker, and so is an angle with its unit: a
/// spreadsheet takes `12:30:00` for a time. Both labels of a decision are in the notes.
#[test]
fn results_that_are_not_only_a_number() {
    let mut p = Project::bracket("marked");
    p.measure_as(
        1,
        0.1 + 0.2,
        Outcome::Nonconforms,
        (None, Some("0.30000000000000004")),
        (ValueKind::Scalar, Unit::One),
    );
    p.measure_as(2, 12.5f64.to_radians(), Outcome::Conforms, (None, None), (ValueKind::Angle, Unit::Dms));
    p.measure_as(3, 12.5f64.to_radians(), Outcome::Indeterminate, (None, None), (ValueKind::Angle, Unit::Deg));
    let prepared =
        prepare(&p.request(&[("include_unmeasured", CValue::Bool(false))]), p.from(), &p.sink(), Principal::Agent)
            .unwrap();
    // The event says which result each balloon shows.
    let named = |r: &CValue| format!("{} {}", st(get(r, "balloon")), st(get(r, "record")));
    let named: Vec<String> = list(get(prepared.event(), "results")).iter().map(named).collect();
    assert_eq!(named, ["1 r-1", "2 r-2", "3 r-3"]);
    prepared.place().unwrap();
    let rows = records(std::str::from_utf8(&p.files()[1].1).unwrap());
    let got: Vec<[&str; 3]> = rows[1..].iter().map(|r| [&*r[13], &*r[14], &*r[15]]).collect();
    let rule = "(dr:simple-acceptance@1)";
    assert!(got[0][0].ends_with(" nonconforming rounded toward the violated limit at maximum precision"), "{got:?}");
    assert_eq!(got[0][2], format!("nonconforms {rule}"));
    assert_eq!(got[1], ["12:30:00.00 dms", "dms", &format!("conforms {rule}")]);
    assert_eq!(got[2], ["12.50", "deg", &format!("indeterminate {rule}")]);
    for row in &rows[1..] {
        assert_eq!(row[16].matches("UEC-1").count(), 1, "the class of the evidence, once: {}", row[16]);
    }
}

/// ISO standards are cited with a colon before the year, those of ASME with a hyphen.
#[test]
fn standards_are_written_as_they_are_cited() {
    let mut p = Project::new("iso", "vector_bracket.pdf");
    let vocabulary = read("gdt/dprof/vocabulary.json");
    let vocabulary = KeyVocabulary::new(list(get(&vocabulary, "keys")).iter().map(st)).unwrap();
    let mut project = read("gdt/spec/plan_asme.fidproj");
    let CValue::Obj(m) = &mut project else { unreachable!() };
    let Some(CValue::Obj(plans)) = m.get_mut("plan_defaults") else { unreachable!() };
    let iso = object([
        (
            "defaults_profile",
            text("dp:iso-1101-2017@1.0.0#sha256:7eebd00016813701914b86334f28591a9bd965beb5a91734c32305e20c0020e9"),
        ),
        ("dialect", text("ISO")),
        ("inherited_from", text("explicit")),
        ("standards", CValue::Arr(vec![text("std:iso:1101:2017"), text("std:iso:14405-1:2016")])),
    ]);
    plans.insert("plan-1".into(), iso);
    let (specs, profiles) = load_project(&to_canonical_bytes(&project).unwrap(), &vocabulary).unwrap();
    p.gdt = GdtState::new(specs, profiles);
    p.dialect = "ISO";
    p.add(&[balloon_at(1, 5000, 5000)]);
    p.run(&[]).unwrap();
    let rows = records(std::str::from_utf8(&p.files()[1].1).unwrap());
    assert_eq!(rows[1][12], "ISO 1101:2017; ISO 14405-1:2016");
}

/// A balloon that is not on its sheet any more stops the export instead of being left out.
#[test]
fn a_balloon_outside_its_sheet_is_not_left_out() {
    let mut big = Project::of("big", "own", "own.pdf", &two_pages());
    // Half as wide as the sheet of `big`, with the same ID.
    let small = String::from_utf8(two_pages()).unwrap().replace("[0 0 500 400]", "[0 0 250 400]");
    let small = Project::of("small", "own", "own.pdf", small.as_bytes());
    assert_eq!(big.sheet, small.sheet);
    for (number, x, label) in [(3, 12_000, 12_000), (4, 8000, 12_000)] {
        let mut b = balloon_at(number, x, 3000);
        let CValue::Obj(m) = &mut b else { unreachable!() };
        m.insert("label".into(), object([("x", text(&label.to_string())), ("y", text("3000"))]));
        big.register = BalloonRegister::new();
        big.add(&[b]);
        assert_eq!(big.run(&[("base", text(&format!("b{number}")))]).unwrap().balloon_count, 1);
        let from = PackSources { drawings: &small.drawings, blobs: &small.blobs, ..big.from() };
        let e = check(&big.request(&[]), from, &big.sink(), Principal::Human).unwrap_err();
        assert_eq!(
            (e.code(), e.to_string()),
            ("report.balloon_outside_sheet", format!("report.balloon_outside_sheet{{{number}}}"))
        );
    }
}

/// Whatever a characteristic asks for is in its row, be it in a column or in words.
#[test]
fn nothing_that_is_asked_for_is_left_out() {
    fn leaves(v: &CValue, out: &mut Vec<String>) {
        match v {
            CValue::Obj(m) => m.values().for_each(|v| leaves(v, out)),
            CValue::Arr(a) => a.iter().for_each(|v| leaves(v, out)),
            CValue::Str(s) => out.push(s.clone()),
            CValue::Bool(b) => out.push(if *b { ": yes" } else { ": no" }.into()),
            other => out.push(String::from_utf8(to_canonical_bytes(other).unwrap()).unwrap()),
        }
    }
    // Shown by a sign or by their place in the frame, or the usual case.
    const IN_OTHER_WORDS: [&str; 10] = [
        "NONE",
        "MAXIMUM",
        "LEAST",
        "MAXIMUM_RPR",
        "LEAST_RPR",
        "REGARDLESS",
        "PRIMARY",
        "SECONDARY",
        "TERTIARY",
        "ACTUAL",
    ];
    let pack = read("rpt/balloon/auto/export/pack.json");
    let with_id = |b: &CValue| {
        let mut c = get(b, "characteristic").clone();
        let CValue::Obj(m) = &mut c else { unreachable!() };
        m.insert("id".into(), text("c-1"));
        c
    };
    // Those of the bracket, and one of every kind of the model with every field that it can have.
    let mut all: Vec<CValue> = list(get(&pack, "balloons")).iter().map(with_id).collect();
    all.extend(list(&read("gdt/model/characteristics.json")).iter().cloned());
    assert_eq!(all.len(), 15 + 173);
    let mut missing = BTreeSet::new();
    for c in &all {
        let asked = Requirement::of(&Characteristic::from_value(c).unwrap());
        let mut shown = format!("{asked:?}");
        match asked.limits {
            Some("size") => shown += ": yes",
            Some("deviation") => shown += ": no",
            _ => {}
        }
        let CValue::Obj(mut fields) = c.clone() else { unreachable!() };
        // Who it is and what was measured.
        for key in ["id", "item", "measurement", "ext_attrs"] {
            fields.remove(key);
        }
        if let Some(CValue::Obj(nominal)) = fields.get_mut("nominal") {
            nominal.retain(|key, _| !["id", "features"].contains(&key.as_str()));
        }
        let mut texts = Vec::new();
        leaves(&CValue::Obj(fields), &mut texts);
        for t in texts.iter().filter(|t| !IN_OTHER_WORDS.contains(&t.as_str())) {
            let escaped = format!("{t:?}");
            if !shown.contains(&escaped[1..escaped.len() - 1]) {
                missing.insert((t.clone(), st(get(c, "id")).to_string()));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn what_cannot_be_exported() {
    let empty = Project::new("empty", "vector_bracket.pdf");
    let e = empty.run(&[]).unwrap_err();
    assert_eq!((e.code(), &e), ("report.no_balloons", &BalloonPackError::Pack(PackError::NoBalloons)));
    let other = [("drawing_rev", text("01930000-00d0-7000-8000-000000000001"))];
    assert_eq!(empty.run(&other).unwrap_err().code(), "report.not_found");
    assert_eq!(empty.files(), []);

    let mut p = Project::bracket("broken");
    p.blobs = MemoryDrawingBlobs::default();
    assert_eq!(p.run(&[]).unwrap_err().to_string(), "report.not_found{source_blob}");
    p.gdt = GdtState::default();
    assert_eq!(p.run(&[]).unwrap_err().to_string(), "report.not_found{characteristic}");
    assert_eq!(p.files(), []);

    for (key, value) in [
        ("outcome_marking", text("yes")),
        ("include_unmeasured", CValue::Null),
        ("base", CValue::Bool(true)),
        ("out_dir", CValue::Null),
        ("drawing_rev", text("A")),
        ("overwrite", CValue::Bool(true)),
    ] {
        let mut params = object([("drawing_rev", text(&p.rev.to_string())), ("out_dir", text("root://exports"))]);
        let CValue::Obj(m) = &mut params else { unreachable!() };
        m.insert(key.into(), value);
        assert_eq!(PackRequest::from_value(&params).unwrap_err().code(), "report.bad_params", "{key}");
    }
}

/// Two pages, the second wider than the first.
fn two_pages() -> Vec<u8> {
    let page = |w: u32| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} 400] /Contents 5 0 R >>");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_string(),
        page(500),
        page(700),
        "<< /Length 0 >>\nstream\n\nendstream".to_string(),
    ];
    let mut out = String::from("%PDF-1.7\n");
    let mut table = String::from("xref\n0 6\n0000000000 65535 f \n");
    for (n, body) in (1..).zip(&objects) {
        table += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{n} 0 obj\n{body}\nendobj\n");
    }
    let at = out.len();
    (out + &table + &format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n")).into_bytes()
}

/// The bracket's balloon 1 with another number and place.
fn balloon_at(number: u32, x: u32, y: u32) -> CValue {
    let pack = read("rpt/balloon/auto/export/pack.json");
    let mut b = list(get(&pack, "balloons"))[0].clone();
    let CValue::Obj(m) = &mut b else { unreachable!() };
    let at = object([("x", text(&x.to_string())), ("y", text(&y.to_string()))]);
    m.extend([("number".into(), text(&number.to_string())), ("anchor".into(), at.clone()), ("label".into(), at)]);
    b
}

#[test]
fn each_balloon_is_on_the_page_of_its_sheet() {
    let mut p = Project::of("pages", "own", "own.pdf", &two_pages());
    let (first, second) = (p.sheet, p.second.unwrap());
    // By number, whatever the sheet; 4 and 6 go over an edge.
    p.add_as(Principal::Human, second, &[balloon_at(2, 20_000, 3000), balloon_at(4, 100, 3000)]);
    p.add_as(
        Principal::Human,
        first,
        &[balloon_at(6, 5000, 100), balloon_at(1, 5000, 3000), balloon_at(5, 9000, 3000)],
    );
    let result = p.run(&[]).unwrap();
    assert_eq!((result.balloon_count, result.over_edge), (5, vec![4, 6]));
    let files = p.files();
    let rows = records(std::str::from_utf8(&files[1].1).unwrap());
    let cells: Vec<[&str; 2]> = rows[1..].iter().map(|r| [&*r[0], &*r[1]]).collect();
    assert_eq!(cells, [["1", "1"], ["2", "2"], ["4", "2"], ["5", "1"], ["6", "1"]]);
    let on = |page: u32| {
        let runs = extract_pdf_page(first, &files[0].1, page, true).unwrap().map.runs;
        let mut texts: Vec<String> = runs.iter().map(|r| r.text.untrusted_value().as_str().to_string()).collect();
        texts.sort();
        texts
    };
    assert_eq!((on(0), on(1)), (vec!["1".into(), "5".into(), "6".into()], vec!["2".to_string(), "4".into()]));
}

#[test]
fn an_image_cannot_be_drawn_on() {
    let mut p = Project::of("image", "sheets", "scan_300dpi.png", &[]);
    p.add(&[balloon_at(1, 300, 300)]);
    let e = p.run(&[]).unwrap_err();
    assert_eq!((e.code(), &e), ("report.drawing_not_pdf", &BalloonPackError::Pack(PackError::NotPdf)));
    assert_eq!(p.files(), []);
}

/// A characteristic that an agent proposes is on the agent's branch only.
#[test]
fn the_pack_is_of_one_branch() {
    let mut p = Project::new("branch", "vector_bracket.pdf");
    p.add_as(Principal::Agent, p.sheet, &[balloon_at(1, 5000, 5000)]);
    assert_eq!(p.run(&[]).unwrap_err().to_string(), "report.not_found{characteristic}");
    let from = PackSources { branch: Branch::Agent, ..p.from() };
    let made = check(&p.request(&[]), from, &p.sink(), Principal::Agent).unwrap();
    assert_eq!(made.row_count, 1);
}

/// What the bracket does not have: the cells by hand.
#[test]
fn signs_and_remarks_of_a_frame() {
    let datum = |label: &str, rank: &str, more: &str| {
        format!(
            r#"{{"datum":{{"datum":{{"component":"ACTUAL","label":"{label}","material":"NONE"{more}}}}},"precedence":{{"known":"{rank}"}}}}"#
        )
    };
    let frame = |segment: &str, datums: &str| {
        format!(
            r#"{{"definition":{{}},"fcf":{{"segments":[{{"datums":[{datums}],"tolerance":{{"text":"0.1","unit":"mm"}},{segment}}}],"symbol":"Position"}},"id":"c-1","kind":{{"qif":"Position"}},"simultaneous_groups":["sim-7"]}}"#
        )
    };
    let round = r#""zone_shape":{"diametrical":{}}"#;
    for (json, tolerance, more) in [
        (frame(&format!(r#""material":"LEAST",{round}"#), &datum("A", "PRIMARY", "")), "dia 0.1 (L) | A", vec![]),
        (
            frame(&format!(r#""material":"LEAST_RPR",{round}"#), &datum("A", "PRIMARY", "")),
            "dia 0.1 (L)(R) | A",
            vec![],
        ),
        (
            frame(&format!(r#""material":"MAXIMUM_RPR",{round}"#), &datum("A", "PRIMARY", "")),
            "dia 0.1 (M)(R) | A",
            vec![],
        ),
        (
            frame(r#""material":"NONE","zone_shape":{"spherical":{}}"#, &datum("A", "PRIMARY", "")),
            "spherical dia 0.1 | A",
            vec![],
        ),
        // Not the datum of the part itself, and not in the usual order: said in words.
        (
            frame(&format!(r#""material":"NONE",{round}"#), &datum("A", "SECONDARY", "").replace("ACTUAL", "NOMINAL")),
            "dia 0.1 | A",
            vec!["component: NOMINAL", "precedence.known: SECONDARY"],
        ),
    ] {
        let value = parse(json.as_bytes()).unwrap();
        let asked = Requirement::of(&Characteristic::from_value(&value).unwrap_or_else(|e| panic!("{json}: {e:?}")));
        assert_eq!(asked.tolerance.as_deref(), Some(tolerance), "{json}");
        for part in more.iter().chain(&["simultaneous_groups.1: sim-7"]) {
            assert!(asked.more.iter().any(|m| m.ends_with(part)), "{part} is not in {:?}", asked.more);
        }
        assert_eq!(asked.more.len(), more.len() + 1, "{:?}", asked.more);
    }
}

/// An empty list or object of an extension is named, because it can mean something there.
#[test]
fn empty_parts_of_an_extension_are_named() {
    let json = r#"{"definition":{},"id":"c-1","kind":{"extension":{"kind":"point","owner":"scan.cmp","payload":{"a":[],"b":{},"c":1.5},"schema_version":"1.0.0"}}}"#;
    let asked = Requirement::of(&Characteristic::from_value(&parse(json.as_bytes()).unwrap()).unwrap());
    let payload: Vec<&str> = asked.more.iter().filter_map(|m| m.split_once("payload.")).map(|(_, m)| m).collect();
    assert_eq!(payload, ["a", "b", "c: 1.5"], "{:?}", asked.more);
}

/// A balloon whose label is at the edge of the sheet is drawn and named in the result.
#[test]
fn balloons_over_the_edge_are_named() {
    let mut p = Project::new("edge", "vector_bracket.pdf");
    let pack = read("rpt/balloon/auto/export/pack.json");
    let mut b = list(get(&pack, "balloons"))[0].clone();
    let CValue::Obj(m) = &mut b else { unreachable!() };
    m.insert("label".into(), object([("x", text("100")), ("y", text("5000"))]));
    p.add(&[b]);
    let result = p.run(&[]).unwrap();
    assert_eq!((result.balloon_count, result.over_edge), (1, vec![8]));
}

#[test]
fn the_definition_matches_the_parameters_and_the_result() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 1);
    let def = &defs[0];
    assert_eq!((def.side_effect.as_str(), def.fs_effect.as_str()), ("W1", "write_root"));
    let names = |schema: &CValue| match get(schema, "properties") {
        CValue::Obj(m) => m.keys().cloned().collect::<Vec<_>>(),
        _ => panic!("properties"),
    };
    assert_eq!(names(&def.params_schema), ["base", "drawing_rev", "include_unmeasured", "out_dir", "outcome_marking"]);
    let p = Project::bracket("defs");
    let CValue::Obj(result) = p.run(&[]).unwrap().to_value() else { unreachable!() };
    assert_eq!(names(&def.result_schema), result.keys().cloned().collect::<Vec<_>>());
    assert_eq!(form3_csv(&[]).lines().count(), 1, "a table without rows has its header");
}
