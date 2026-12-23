//! Acceptance criteria of spec node RPT.BALLOON.ENTRY.RECORD, and in the module `series` those of
//! RPT.BALLOON.ENTRY.SERIES. Each call and its event come from the
//! independent Python reference `fixtures/rpt/balloon/entry_run/make_fixtures.py`. UNC and the gauge
//! register are not wired to reports yet, so stubs play them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "balloon_entry_series/mod.rs"]
mod series;

use std::collections::BTreeMap;
use std::path::Path;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::policy::class::{class_rule, ClassRule};
use fid_bus::principal::PrincipalKind;
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::dprof::{CharId, KeyVocabulary};
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::model::Characteristic;
use fid_gdt::chars::record::{get_result, EvaluationBasis, Quantity, RecordError, ResultStore, RunId, StageId};
use fid_gdt::chars::spec::load_project;
use fid_gdt::dmt_flow::roster::Date;
use fid_gdt::dmt_flow::status::{JournalExtract, Utc};
use fid_io_reg::Principal;
use fid_kdec::{Catalog, Decision, EvidenceBasis, NotDecidableReason, Outcome, RuleRef};
use fid_kunc::UncertaintyStatement;
use fid_registry::{Catalogue, SideEffect};
use fid_replay::ReplayOutcome;
use fid_report::balloon::char as from_balloon;
use fid_report::balloon::entry::{
    command_defs, commit_reading, execute_enter, execute_list, execute_void, replay, Actor, Entered, EntryEnv,
    EntryError, Reading, ReadingId, ReadingStore, ReadingUnc, RecordedEntry, RunStages, Stamp, Voided,
};
use fid_report::balloon::gauge::{GaugeRecordView, GaugeRegister, GaugeStatus, ModelLink, Resolution};
use fid_report::balloon::sheet::{DrawingRevId, SheetId, SheetInfo};
use fid_report::bind::EvidenceClass;
use fid_report::fmt::GaugeId;
use fid_store::cas::BlobRef;
use fid_types::Digest;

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

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)).unwrap()
}

fn read(name: &str) -> CValue {
    parse(&bytes(name)).unwrap()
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

fn opt(v: &CValue) -> Option<&str> {
    match v {
        CValue::Null => None,
        CValue::Str(s) => Some(s),
        _ => panic!("not a string: {v:?}"),
    }
}

fn st(v: &CValue) -> &str {
    opt(v).expect("a string")
}

fn text(t: &str) -> CValue {
    CValue::Str(t.to_string())
}

fn params(pairs: &[(&str, &str)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), text(v))).collect())
}

/// No sheet: the journal of the characteristics needs the bounds of its own two only.
struct Sheets;

impl SheetInfo for Sheets {
    fn bounds(&self, _: SheetId) -> Option<(i64, i64)> {
        Some((42000, 29700))
    }
    fn revision(&self, _: SheetId) -> Option<DrawingRevId> {
        DrawingRevId::parse(st(&obj(&read("rpt/balloon/char/steps.json"))["drawing_rev"])).ok()
    }
    fn image(&self, _: SheetId) -> Option<BlobRef> {
        None
    }
    fn ready(&self, _: SheetId) -> bool {
        true
    }
}

/// The characteristics of `fixtures/rpt/balloon/char`.
fn characteristics() -> GdtState {
    let v = read("gdt/dprof/vocabulary.json");
    let vocab = KeyVocabulary::new(arr(&obj(&v)["keys"]).iter().map(st)).unwrap();
    let project = to_canonical_bytes(&read("gdt/spec/plan_asme.fidproj")).unwrap();
    let (specs, dprof) = load_project(&project, &vocab).unwrap();
    let start = GdtState::new(specs, dprof);
    let steps = read("rpt/balloon/char/steps.json");
    let events = arr(&obj(&steps)["steps"]).iter().map(obj).filter(|s| s.get("dry_run") != Some(&CValue::Bool(true)));
    let events: Vec<Vec<u8>> = events.filter_map(|s| s.get("event")).map(|e| to_canonical_bytes(e).unwrap()).collect();
    let sources = from_balloon::ReplaySources { sheets: &Sheets, content: &start.dprof, vocabs: &vocab };
    let out = from_balloon::replay(&start, &events, sources);
    assert_eq!(out.outcome, ReplayOutcome::Identical, "step {}", out.steps.len());
    out.gdt
}

/// The gauges of `fixtures/rpt/balloon/gauge_register`: per ID the states, each in force from its date.
struct Gauges(BTreeMap<String, Vec<(Date, GaugeRecordView)>>);

impl Gauges {
    fn read() -> Gauges {
        let state = |s: &CValue| {
            let s = obj(s);
            let resolution = arr(&s["resolution"]);
            let view = GaugeRecordView {
                status: if st(&s["status"]) == "active" { GaugeStatus::Active } else { GaugeStatus::Retired },
                resolution: Resolution::new(st(&resolution[0]), st(&resolution[1])).unwrap(),
                calibrated_on: None,
                calibration_due: opt(&s["calibration_due"]).map(|d| Date::parse(d).unwrap()),
                model: opt(&s["model"]).map(|m| ModelLink {
                    model_ref: Digest::parse(m).unwrap(),
                    accepted: opt(&s["accepted"]).map(|c| EvidenceClass::parse(c).unwrap()),
                }),
                entered_by: "human".into(),
                state: fid_types::Digest::from_bytes([7; 32]),
            };
            (Date::parse(st(&s["since"])).unwrap(), view)
        };
        let fx = read("rpt/balloon/gauge_register/gauge_register.json");
        Gauges(obj(&obj(&fx)["gauges"]).iter().map(|(k, v)| (k.clone(), arr(v).iter().map(state).collect())).collect())
    }
}

impl GaugeRegister for Gauges {
    fn get(&self, id: &GaugeId, date: Date) -> Option<GaugeRecordView> {
        self.0.get(id.as_str())?.iter().rev().find(|(since, _)| *since <= date).map(|(_, v)| v.clone())
    }
}

/// What the reference says of UNC.
struct Unc {
    /// The characteristic with a rule.
    ruled: CharId,
    outcome: Outcome,
    silent: bool,
}

impl ReadingUnc for Unc {
    fn statement(&self, model: Digest, _: &Quantity) -> Option<UncertaintyStatement> {
        assert_eq!(model.as_str(), format!("sha256:{}", "5a".repeat(32)));
        UncertaintyStatement::parse_canonical(&bytes("unc/stmt/valid/uec1_declared.json")).ok().filter(|_| !self.silent)
    }

    fn decide(
        &self,
        characteristic: &Characteristic,
        value: &Quantity,
        statement: Option<&UncertaintyStatement>,
    ) -> (Option<RuleRef>, Option<Decision>) {
        if characteristic.parts().id != self.ruled {
            return (None, None);
        }
        assert_eq!(value.unit(), "si:m");
        let rule = RuleRef::parse("dr:simple-acceptance@1").unwrap();
        let resolved = Catalog::builtin().unwrap().resolve(&rule).unwrap();
        let basis = statement.map(|s| EvidenceBasis::of(s).unwrap());
        let outcome = if basis.is_some() { self.outcome } else { Outcome::NotDecidable(NotDecidableReason::UMissing) };
        (Some(rule), Some(Decision::new(Some(&resolved), outcome, basis).unwrap()))
    }
}

/// The stages of each run.
struct Stages(BTreeMap<String, Vec<String>>);

impl RunStages for Stages {
    fn contains(&self, run: &RunId, stage: &StageId) -> bool {
        self.0.get(run.as_str()).is_some_and(|all| all.iter().any(|s| s == stage.as_str()))
    }
}

struct Project {
    gdt: GdtState,
    stages: Stages,
    gauges: Gauges,
    units: Catalogue,
    unc: Unc,
    register: RegisterView,
    operator: Actor,
    steps: Vec<Map>,
    readings: ReadingStore,
    results: ResultStore,
    journal: Vec<RecordedEntry>,
}

/// What a step did.
#[derive(Debug)]
enum Done {
    Entered(Box<(Entered, Option<Reading>)>),
    Voided(Box<Voided>),
}

impl Project {
    fn new() -> Project {
        Project::of("rpt/balloon/entry_run/steps.json")
    }

    fn of(steps: &str) -> Project {
        let f = read(steps);
        let steps: Vec<Map> = arr(&obj(&f)["steps"]).iter().map(|s| obj(s).clone()).collect();
        let journal = JournalExtract::load(&bytes("gdt/interp/flatness_signed/journal.json")).unwrap();
        let ruled = CharId::parse(st(&obj(&steps[0]["params"])["char"])).unwrap();
        Project {
            gdt: characteristics(),
            stages: Stages(BTreeMap::new()),
            gauges: Gauges::read(),
            units: Catalogue::geo_frame().unwrap(),
            unc: Unc { ruled, outcome: Outcome::Conforms, silent: false },
            register: RegisterView::none(&journal),
            operator: Actor::parse(st(&obj(&f)["operator"])).unwrap(),
            steps,
            readings: ReadingStore::new(),
            results: ResultStore::new(),
            journal: Vec::new(),
        }
    }

    fn env(&self) -> EntryEnv<'_> {
        EntryEnv {
            gdt: &self.gdt,
            gauges: &self.gauges,
            units: &self.units,
            unc: &self.unc,
            register: &self.register,
            stages: &self.stages,
        }
    }

    fn step(&self, name: &str) -> Map {
        self.steps.iter().find(|s| st(&s["name"]) == name).unwrap().clone()
    }

    /// A journal entry with `event`; its hash here is that of the event alone.
    fn journal(&mut self, event: Vec<u8>) -> Digest {
        let journal_entry = Digest::from_bytes(digest_bytes(&event).0);
        self.journal.push(RecordedEntry { event, journal_entry });
        journal_entry
    }

    /// The operator, or another one of this kind.
    fn acts(&self, who: Principal) -> Actor {
        let kind = match who {
            Principal::Human => PrincipalKind::Human,
            Principal::Agent => PrincipalKind::Agent,
            Principal::Script => PrincipalKind::Script,
        };
        let own = Some(&self.operator).filter(|o| o.principal() == who).cloned();
        own.unwrap_or_else(|| Actor::new(kind, "x").unwrap())
    }

    fn run(&mut self, who: Principal, step: &Map) -> Result<Done, EntryError> {
        let dry_run = step["dry_run"] == CValue::Bool(true);
        let at = Utc::parse(st(&step["at"])).unwrap();
        let operator = self.acts(who);
        if st(&step["command"]) == "void" {
            let (readings, results) = (&mut self.readings, &mut self.results);
            let done = execute_void(readings, results, operator, at, &step["params"], dry_run)?;
            if let Some(e) = done.event() {
                self.journal(e.canonical_bytes().unwrap());
            }
            return Ok(Done::Voided(Box::new(done)));
        }
        let stamp = Stamp { id: ReadingId::parse(st(&step["id"])).unwrap(), operator, at };
        let entered = execute_enter(&self.readings, &self.results, self.env(), stamp, &step["params"], dry_run)?;
        let Some(event) = entered.event().unwrap() else { return Ok(Done::Entered(Box::new((entered, None)))) };
        let entry = self.journal(event.canonical_bytes().unwrap());
        let stored = commit_reading(&mut self.readings, &mut self.results, &entered, entry)?.clone();
        Ok(Done::Entered(Box::new((entered, Some(stored)))))
    }

    /// Runs the named step and expects it to work.
    fn must(&mut self, name: &str) -> Done {
        let step = self.step(name);
        self.run(Principal::Human, &step).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn enter(&mut self, name: &str) -> (Entered, Reading) {
        let Done::Entered(done) = self.must(name) else { panic!("{name}: voided") };
        let (entered, stored) = *done;
        (entered, stored.unwrap_or_else(|| panic!("{name}: nothing stored")))
    }

    fn state(&self) -> (ReadingStore, usize, usize) {
        (self.readings.clone(), self.results.len(), self.journal.len())
    }
}

fn kernel(mut event: CValue) -> CValue {
    let CValue::Obj(m) = &mut event else { panic!("event") };
    if let Some(CValue::Obj(record)) = m.get_mut("record") {
        assert_eq!(record.insert("kernel_version".into(), text(env!("CARGO_PKG_VERSION"))), Some(text("@KERNEL@")));
    }
    event
}

/// AC-1 to AC-4, AC-6 and every other step: events, warnings, results and errors. A refusal and a dry
/// run change nothing.
#[test]
fn every_step_gives_what_the_reference_says() {
    let mut p = Project::new();
    let defs = command_defs().unwrap();
    let schemas: Vec<(Compiled, Compiled)> = defs
        .iter()
        .map(|d| (Compiled::compile(&d.params_schema).unwrap(), Compiled::compile(&d.result_schema).unwrap()))
        .collect();
    assert_eq!(p.steps.len(), 59);
    for step in p.steps.clone() {
        let name = st(&step["name"]).to_string();
        let before = p.state();
        let (done, schema) = (p.run(Principal::Human, &step), &schemas[usize::from(st(&step["command"]) == "void")]);
        let fits = schema.0.evaluate(&step["params"], &NoHooks).is_ok();
        let Some(want) = step.get("event") else {
            let e = done.expect_err(&name);
            assert_eq!(e.code(), st(&step["error"]), "{name}");
            assert!(e.to_string().starts_with(e.code()), "{name}: {e}");
            assert_eq!(p.state(), before, "{name}");
            continue;
        };
        assert!(fits, "{name}");
        let dry_run = step["dry_run"] == CValue::Bool(true);
        let result = match done.unwrap_or_else(|e| panic!("{name}: {e}")) {
            Done::Entered(done) => {
                let (e, stored) = *done;
                let codes: Vec<&str> = e.warnings().iter().map(|w| w.flag.as_str()).collect();
                let flags = &obj(&obj(want)["reading"])["flags"];
                assert_eq!(codes, arr(flags).iter().map(st).collect::<Vec<_>>(), "{name}");
                assert_eq!(stored.is_none(), dry_run);
                if let Some(r) = &stored {
                    // The result is in the store of every other result, with the hash of its entry.
                    let record = p.results.get(Principal::Agent, &r.reading().run, &r.reading().characteristic);
                    assert_eq!(record.unwrap(), r.record());
                    assert_eq!(r.record().journal_entry(), p.journal.last().unwrap().journal_entry);
                }
                stored.map_or_else(|| e.to_value(), |r| e.committed_value(&r))
            }
            Done::Voided(v) => v.to_value(),
        };
        assert!(schema.1.evaluate(&result, &NoHooks).is_ok(), "{name}: {result:?}");
        if dry_run {
            assert_eq!(p.state(), before, "{name}");
        } else {
            let got = &p.journal.last().unwrap().event;
            assert_eq!(p.journal.len(), before.2 + 1);
            let got = String::from_utf8(got.clone()).unwrap();
            let want = String::from_utf8(to_canonical_bytes(&kernel(want.clone())).unwrap()).unwrap();
            assert_eq!(got, want, "{name}");
        }
    }
}

/// AC-1: the record of the first reading, and how the command shows it.
#[test]
fn ac1_a_reading_becomes_a_direct_reading_result() {
    let mut p = Project::new();
    let (e, r) = p.enter("ac1");
    assert_eq!(r.record().evaluation_basis(), EvaluationBasis::DirectReading);
    assert_eq!((r.record().dmt_row(), r.record().decision().outcome()), (None, "CONFORMS"));
    assert!(e.planned().journal_entry() == Digest::TOMBSTONE && e.warnings().is_empty());
    let shown = e.committed_value(&r);
    let reading = obj(&obj(&shown)["reading"]);
    assert_eq!(st(&obj(&reading["value"])["text"]), "12.009 mm");
    assert_eq!((st(&reading["gauge"]), st(&reading["operator"])), ("G-02", "human:inspector-7"));
    let result = obj(&reading["result"]);
    assert_eq!((st(&result["basis"]), st(&result["uncertainty_class"])), ("DIRECT_READING", "UEC-1"));
    assert_eq!(st(&result["digest"]), r.record().digest().as_str());
    // A dry run has no digest yet, and cannot be committed.
    let mut step = p.step("last_day");
    step.insert("dry_run".into(), CValue::Bool(true));
    let Done::Entered(done) = p.run(Principal::Human, &step).unwrap() else { panic!("voided") };
    let (dry, None) = *done else { panic!("stored") };
    assert_eq!(obj(&obj(&obj(&dry.to_value())["reading"])["result"])["digest"], CValue::Null);
    let before = p.state();
    let entry = Digest::TOMBSTONE;
    let refused = commit_reading(&mut p.readings, &mut p.results, &dry, entry).err();
    assert_eq!(refused, Some(EntryError::BadParams("a dry run")));
    assert_eq!(p.state(), before);
}

/// REQ-006: the class is that of the gauge, whatever UNC says, and the decision is UNC's.
#[test]
fn the_uncertainty_and_the_decision_are_not_made_here() {
    let mut p = Project::new();
    p.unc.outcome = Outcome::Indeterminate;
    assert_eq!(p.enter("ac1").1.record().decision().outcome(), "INDETERMINATE");
    let step = p.step("last_day");
    p.unc.silent = true;
    let before = p.state();
    assert_eq!(p.run(Principal::Human, &step).unwrap_err(), EntryError::Uncertainty);
    assert_eq!(p.state(), before);
}

/// AC-5: the bus and the handlers let everybody in, and the reading names who it was.
#[test]
fn ac5_anybody_enters_and_voids_under_their_own_name() {
    let defs = command_defs().unwrap();
    let names: Vec<&str> = defs.iter().map(|d| d.id.as_str()).collect();
    let all = ["report.enter_reading", "report.void_reading", "report.list_reading", "report.enter_series_reading"];
    assert_eq!(names, all);
    for (d, writes) in defs.iter().zip([true, true, false, true]) {
        assert!(!d.human_only, "{}", d.id.as_str());
        assert_eq!(d.side_effect, if writes { SideEffect::W2 } else { SideEffect::R0 });
        for kind in [PrincipalKind::Agent, PrincipalKind::Script] {
            assert!(matches!(class_rule(kind, d.side_effect, d.human_only), ClassRule::Allow), "{} {kind:?}", d.id);
        }
    }
    // The record names who it was.
    for (who, name) in [(Principal::Agent, "agent:Claude Code"), (Principal::Script, "script:nightly import")] {
        let mut p = Project::new();
        p.operator = Actor::parse(name).unwrap();
        let Done::Entered(done) = p.run(who, &p.step("ac1")).unwrap() else { panic!("voided") };
        assert_eq!(done.0.reading().operator.as_str(), name);
        p.run(who, &p.step("ac6_void")).unwrap();
        let [reading] = p.readings.readings() else { panic!("one reading") };
        assert_eq!(reading.void().unwrap().by.as_str(), name);
        assert_eq!(replay(&p.journal, p.env()).outcome, ReplayOutcome::Identical);
    }
    for none in ["Claude", "robot:x", "agent:", "agent: ", "human:a\u{1b}b"] {
        assert_eq!(Actor::parse(none), None, "{none:?}");
    }
    assert_eq!(Actor::new(PrincipalKind::Agent, "Claude Code"), Actor::parse("agent:Claude Code"));
}

/// AC-6: a voided reading is listed with its reason and is no longer the result.
#[test]
fn ac6_a_voided_reading_stays_in_the_list_only() {
    let mut p = Project::new();
    let (_, first) = p.enter("ac1");
    let (run, ch) = (first.reading().run.clone(), first.reading().characteristic.clone());
    p.must("ac6_void");
    assert_eq!(get_result(&p.results, Principal::Human, run.as_str(), ch.as_str(), None), Err(RecordError::NotFound));
    let (_, second) = p.enter("read_again");
    assert_eq!(p.results.get(Principal::Human, &run, &ch).unwrap(), second.record());

    let listed = execute_list(&p.readings, &params(&[("run", "r1")])).unwrap();
    let schema = Compiled::compile(&command_defs().unwrap()[2].result_schema).unwrap();
    assert!(schema.evaluate(&listed, &NoHooks).is_ok());
    let listed = arr(&obj(&listed)["readings"]);
    assert_eq!(listed, [p.readings.readings()[0].to_value(), second.to_value()]);
    let void = obj(&obj(&listed[0])["void"]);
    assert_eq!(st(&obj(&void["reason"])["text"]), "gauge dropped");
    assert_eq!((st(&void["by"]), st(&void["at"])), ("human:inspector-7", "2026-05-02T09:00:00Z"));
    assert_eq!(obj(&listed[1])["void"], CValue::Null);
    // The entry is still in the journal, and its record still has the same digest.
    assert_eq!((p.journal.len(), p.readings.readings()[0].record()), (3, first.record()));

    // If something else is in its place, nothing is voided.
    let other = p.results.clone();
    p.results = ResultStore::new();
    p.results.commit(Principal::Human, first.record().clone()).unwrap();
    let mut void_second = p.step("ac6_void");
    void_second.insert("params".into(), params(&[("reading", &second.reading().id.to_string()), ("reason", "x")]));
    let before = p.state();
    assert_eq!(p.run(Principal::Human, &void_second).unwrap_err().code(), "report.store_invalid");
    assert_eq!(p.state(), before);
    p.results = other;
    assert!(p.run(Principal::Human, &void_second).is_ok());
}

/// REQ-010: by characteristic, run and entry, also across runs.
#[test]
fn readings_are_listed_in_order() {
    let mut p = Project::new();
    for name in ["minutes", "last_day", "ac1", "angle", "ac6_void", "read_again", "no_rule"] {
        p.must(name);
    }
    let ids = |v: Vec<&Reading>| -> Vec<(CharId, String, ReadingId)> {
        v.iter().map(|r| r.reading()).map(|r| (r.characteristic.clone(), r.run.to_string(), r.id)).collect()
    };
    let all = ids(p.readings.list(None, None));
    let mut sorted = all.clone();
    sorted.sort();
    // The IDs of the fixture ascend with the entries.
    assert_eq!((all.len(), &all), (6, &sorted));
    let diameter = p.readings.get(ReadingId::parse(st(&p.step("ac1")["id"])).unwrap()).unwrap().reading().clone();
    let of_diameter: Vec<_> = all.iter().filter(|r| r.0 == diameter.characteristic).cloned().collect();
    assert_eq!(of_diameter.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["r1", "r1", "r2"]);
    assert_eq!(ids(p.readings.list(None, Some(&diameter.characteristic))), of_diameter);
    let r2 = RunId::parse("r2").unwrap();
    assert_eq!(ids(p.readings.list(Some(&r2), None)).len(), 2);
    assert_eq!(ids(p.readings.list(Some(&r2), Some(&diameter.characteristic))).len(), 1);
    for bad in [params(&[]), params(&[("run", "r 1")]), params(&[("char", "-")]), params(&[("run", "r1"), ("x", "")])] {
        assert_eq!(execute_list(&p.readings, &bad).unwrap_err().code(), "report.bad_params");
    }
}

/// AC-7: the journal runs again to the same events, records and stores; a changed one does not.
#[test]
fn ac7_the_journal_replays() {
    let mut p = Project::new();
    for step in p.steps.clone() {
        let _ = p.run(Principal::Human, &step);
    }
    let out = replay(&p.journal, p.env());
    assert_eq!((out.outcome, out.steps.len()), (ReplayOutcome::Identical, p.journal.len()));
    assert_eq!(out.readings, p.readings);
    for r in p.readings.readings() {
        let get = |s: &ResultStore| s.get(Principal::Human, &r.reading().run, &r.reading().characteristic).cloned();
        assert_eq!(get(&out.results), get(&p.results));
    }

    let first = String::from_utf8(p.journal[0].event.clone()).unwrap();
    let cut = |from: &str, to: &str| {
        assert!(first.contains(from), "{from}");
        first.replacen(from, to, 1)
    };
    for changed in [
        cut("12.009 mm", "12.008 mm"),
        cut("0x3f88982cb20fb225", "0x3f88982cb20fb226"),
        cut("\"CONFORMS\"", "\"NONCONFORMS\""),
        cut("\"flags\":[]", "\"flags\":[\"exceeds_resolution\"]"),
        cut("\"flags\":[]", "\"flags\":[\"other\"]"),
        cut("\"G-02\"", "\"G-03\""),
        cut("human:", "agent:"),
        cut("2026-05-01T", "2026-13-01T"),
        cut("\"note\":null", "\"note\":{\"text\":\"\",\"untrusted\":true}"),
        cut("\"kind\":\"report.enter_reading@1\"", "\"kind\":\"report.enter_reading@2\""),
        cut("\"reading\":{", "\"more\":null,\"reading\":{"),
        // The stage of a reading comes only from a series.
        cut("\"run\":\"r1\",", "\"run\":\"r1\",\"stage\":\"S1\","),
        format!("{first} "),
        String::new(),
    ] {
        let mut journal = p.journal.clone();
        journal[0].event = changed.clone().into_bytes();
        let out = replay(&journal, p.env());
        assert_eq!(out.steps, [ReplayOutcome::Divergent], "{changed}");
    }
    // A void whose reading is not there.
    let out = replay(&p.journal[1..], p.env());
    assert_eq!(out.outcome, ReplayOutcome::Divergent);
}

/// A journal in which several act replays as it was, whoever did which step.
#[test]
fn a_journal_of_several_actors_replays() {
    let mut p = Project::new();
    let step = p.step("ac1");
    p.run(Principal::Script, &step).unwrap();
    let mut second = step.clone();
    second.insert("id".into(), CValue::Str("019a9f00-0000-7000-8000-0000000000ff".into()));
    p.run(Principal::Human, &second).unwrap();
    assert_eq!(replay(&p.journal, p.env()).outcome, ReplayOutcome::Identical);
    // A trial says the same as the call that follows it.
    let mut void = p.step("ac6_void");
    for reading in ["019a9f00-0000-7000-8000-0000000000ff", st(&step["id"])] {
        set_in(&mut void, "reading", reading);
        void.insert("dry_run".into(), CValue::Bool(true));
        let before = p.state();
        let trial = p.run(Principal::Script, &void).map(drop).map_err(|e| e.code());
        assert_eq!(p.state(), before);
        void.insert("dry_run".into(), CValue::Bool(false));
        assert_eq!(p.run(Principal::Script, &void).map(drop).map_err(|e| e.code()), trial, "{reading}");
    }
}

fn set_in(step: &mut Map, key: &str, value: &str) {
    let Some(CValue::Obj(params)) = step.get_mut("params") else { panic!("params") };
    params.insert(key.into(), CValue::Str(value.into()));
}
