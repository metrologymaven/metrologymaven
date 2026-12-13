//! Acceptance tests for `GDT.FORM.FLAT` through the command layer (`check.eval_flatness@1`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gdt::chars::dprof::{DprofState, KeyVocabulary};
use fid_gdt::chars::interp::{RegisterSources, RegisterStore, RegisterView};
use fid_gdt::chars::record::ResultStore;
use fid_gdt::chars::spec::{load_project, SpecState};
use fid_gdt::dim::linear::LinearStore;
use fid_gdt::dmt_flow::roster::Roster;
use fid_gdt::dmt_flow::status::{CoiInputs, JournalExtract, Published, JOURNAL_SCHEMA};
use fid_gdt::drf::build::ReplayRegisters;
use fid_gdt::form::{
    commit, flatness_command_def, invoke_cli, invoke_mcp, replay, EvalError, EvalInputs, Evaluated, EVAL_FLATNESS_MCP,
};
use fid_gps::dmt::DmtTable;
use fid_gps::form::{FitOutcome, FitProvider, FormElement, FormError, KrnFitProvider};
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const H: Principal = Principal::Human;
const LINE: &str = "eval-flatness --run run-1 --char flat-1 --points plate --json";

fn fix(sub: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt").join(sub)
}

fn read(sub: &str) -> Vec<u8> {
    std::fs::read(fix(sub)).unwrap()
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("expected object") };
    o
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("expected array") };
    a
}

fn st(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("expected string") };
    s
}

fn num(v: &CValue) -> f64 {
    let CValue::Num(n) = v else { panic!("expected number") };
    *n
}

fn unhex(v: &CValue) -> f64 {
    f64::from_bits(u64::from_str_radix(st(v).strip_prefix("0x").unwrap(), 16).unwrap())
}

/// The synthetic table; `edit` can change the steps of its flatness row.
fn table(edit: impl Fn(&mut Vec<CValue>)) -> DmtTable {
    let mut v = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let CValue::Obj(o) = &mut v else { panic!() };
    let Some(CValue::Arr(rows)) = o.get_mut("rows") else { panic!() };
    for row in rows {
        let CValue::Obj(row) = row else { panic!() };
        if st(&row["key"]) == "dmt:asme/flatness/none@1" {
            let Some(CValue::Arr(variants)) = row.get_mut("variants") else { panic!() };
            let CValue::Obj(variant) = &mut variants[0] else { panic!() };
            let Some(CValue::Arr(steps)) = variant.get_mut("steps") else { panic!() };
            edit(steps);
        }
    }
    DmtTable::from_value(&v).unwrap()
}

fn vocabulary() -> KeyVocabulary {
    let v = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
    KeyVocabulary::new(arr(&obj(&v)["keys"]).iter().map(st).collect::<Vec<_>>()).unwrap()
}

struct World {
    spec: SpecState,
    dprof: DprofState,
    table: DmtTable,
    store: LinearStore,
    register: RegisterView,
    krn: &'static dyn FitProvider,
}

impl World {
    fn new() -> World {
        let (mut spec, mut dprof) = load_project(&read("spec/plan_asme.fidproj"), &vocabulary()).unwrap();
        spec.create_characteristic(&mut dprof, H, "plan-1", "flat-1", false).unwrap();
        let journal = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
        let register = RegisterView::none(&JournalExtract::load(journal.as_bytes()).unwrap());
        let mut store = LinearStore::new();
        for (name, points, _) in cases() {
            store.insert_point_set(&name, points).unwrap();
        }
        World { spec, dprof, table: table(|_| ()), store, register, krn: &KrnFitProvider }
    }

    fn inputs(&self) -> EvalInputs<'_> {
        EvalInputs {
            spec: &self.spec,
            dprof: &self.dprof,
            table: Some(&self.table),
            store: &self.store,
            register: &self.register,
            krn: self.krn,
        }
    }

    fn cli(&self, results: &ResultStore, who: Principal, line: &str) -> Result<Evaluated, EvalError> {
        invoke_cli(results, &self.inputs(), who, &line.split_whitespace().collect::<Vec<_>>())
    }
}

fn cases() -> Vec<(String, Vec<[f64; 3]>, CValue)> {
    let doc = fid_canon::parse(&read("form/flat_known_mz.json")).unwrap();
    arr(&obj(&doc)["cases"])
        .iter()
        .map(|c| {
            let o = obj(c);
            let points = arr(&o["points"]).iter().map(|p| [0, 1, 2].map(|k| num(&arr(p)[k]))).collect();
            (st(&o["name"]).to_owned(), points, c.clone())
        })
        .collect()
}

fn entry_digest(payload: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(payload).0)
}

fn measurand(ev: &Evaluated) -> String {
    ev.record(entry_digest(b"x")).unwrap().measurand().as_str().to_owned()
}

#[test]
fn ac1_flatness_of_the_fixture() {
    let w = World::new();
    let results = ResultStore::new();
    let ev = w.cli(&results, H, LINE).unwrap();
    let raw = br#"{"char":"flat-1","points":"plate","run":"run-1"}"#;
    let mcp = invoke_mcp(&results, &w.inputs(), H, EVAL_FLATNESS_MCP, raw).unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());

    let value = ev.to_value();
    let o = obj(&value);
    assert!((unhex(&o["value_si"]) - 8e-6).abs() <= 1e-12);
    assert_eq!((st(&o["unit"]), st(&o["evaluation_basis"])), ("si:m", "POINTS"));
    assert_eq!(st(&arr(&o["input_digests"])[0]), w.store.point_set("plate").unwrap().digest.as_str());
    let form = obj(&o["form"]);
    assert_eq!((st(&form["association"]), st(&form["algorithm_id"])), ("minimum_zone", "fit.plane.mz@1.0.0"));
    let (_, _, case) = cases().swap_remove(0);
    for (index, contacts) in [("peak_index", "upper_contacts"), ("valley_index", "lower_contacts")] {
        let i: f64 = st(&form[index]).parse().unwrap();
        assert!(arr(&obj(&case)[contacts]).iter().any(|c| num(c) == i), "{index} {i}");
    }
    assert_eq!(measurand(&ev), "flatness(plate, minimum_zone)");

    // The result has exactly the fields its schema declares.
    let schema = flatness_command_def().unwrap().result_schema;
    let keys: Vec<&String> = o.keys().collect();
    assert_eq!(keys, obj(&obj(&schema)["properties"]).keys().collect::<Vec<_>>());
    let mut required: Vec<&str> = arr(&obj(&schema)["required"]).iter().map(st).collect();
    required.sort_unstable();
    assert_eq!(keys, required);
}

#[test]
fn ac2_ac3_errors() {
    let mut w = World::new();
    w.store.insert_point_set("three", vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]).unwrap();
    w.store.insert_point_set("nan", vec![[f64::NAN; 3]; 5]).unwrap();
    let results = ResultStore::new();
    for (args, code) in [
        ("--run run-1 --char flat-1 --points three", "too_few_points"),
        ("--run run-1 --char flat-1 --points nan", "nan_input"),
        ("--run run-1 --char flat-1 --points nothing", "point_set_missing"),
        ("--run run-1 --char flat-1", "bad_params"),
        ("--run run-1 --char flat-1 --points plate --points plate", "bad_params"),
        ("--run run-1 --char flat-1 --points plate --dry-run --dry-run", "bad_params"),
        ("--run run-1 --char flat-1 --points plate --unit mm", "bad_params"),
    ] {
        assert_eq!(w.cli(&results, H, &format!("eval-flatness {args}")).unwrap_err().code(), code, "{args}");
    }
    let unknown = br#"{"char":"flat-1","point":"plate","run":"run-1"}"#;
    assert_eq!(invoke_mcp(&results, &w.inputs(), H, EVAL_FLATNESS_MCP, unknown).unwrap_err().code(), "bad_params");
    (w.spec, w.dprof) = load_project(&read("spec/no_spec.fidproj"), &vocabulary()).unwrap();
    let no_spec = "eval-flatness --run run-1 --char c-flat-1 --points plate";
    assert_eq!(w.cli(&results, H, no_spec).unwrap_err().code(), "governing_spec_missing");
}

/// A chain that names a filter is refused, so no record claims a filter that was not run.
#[test]
fn req002_a_filter_in_the_chain_is_refused() {
    let mut w = World::new();
    let filter = br#"{"alg":"syn.filter.gaussian@0.1.0","kind":"filtration","params":{}}"#;
    w.table = table(|steps| steps.insert(2, fid_canon::parse(filter).unwrap()));
    let e = w.cli(&ResultStore::new(), H, LINE).unwrap_err();
    assert_eq!(e.to_string(), "unsupported_step{syn.filter.gaussian@0.1.0}");
}

struct NoMinimumZone;

impl FitProvider for NoMinimumZone {
    fn mz_available(&self, _: FormElement) -> bool {
        false
    }

    fn fit_minimum_zone(&self, _: FormElement, _: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        Err(FormError::FitRefused { code: "mz_unavailable" })
    }

    fn fit_least_squares(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

/// AC-4: the fallback is flagged in the result and in the record.
#[test]
fn ac4_an_upper_bound_says_so_in_the_record() {
    let mut w = World::new();
    w.krn = &NoMinimumZone;
    let ev = w.cli(&ResultStore::new(), H, LINE).unwrap();
    assert_eq!(measurand(&ev), "flatness(plate, least_squares, conservative_upper_bound)");
    let value = ev.to_value();
    assert_eq!(st(&arr(&obj(&obj(&value)["form"])["flags"])[0]), "conservative_upper_bound");
    assert!(ev.payload.value_si >= 8e-6);
}

fn replay_into(w: &World, entries: &[(Digest, Principal, &[u8])]) -> (ReplayOutcome, usize) {
    let journal = JournalExtract::load(&read("interp/currency/journal.json")).unwrap();
    let rosters = vec![Roster::load(&read("status/roster.json")).unwrap()];
    let coi = CoiInputs::load(&read("status/reviewers.toml"), &read("status/profiles.toml")).unwrap();
    let published = read("interp/currency/published_v1.json");
    let prior = Published::load(&published).unwrap();
    let sources = RegisterSources {
        journal: &journal,
        rosters: &rosters,
        coi: &coi,
        published: &published,
        pinned_prior: &prior,
    };
    let store = RegisterStore::new();
    let r = replay(&w.inputs(), &ReplayRegisters { store: &store, sources: &sources }, entries);
    (r.outcome, r.steps)
}

/// AC-5: exact replay, and what makes it diverge.
#[test]
fn ac5_exact_replay() {
    let mut w = World::new();
    let mut results = ResultStore::new();
    let dry = w.cli(&results, H, &format!("{LINE} --dry-run")).unwrap();
    assert_eq!(dry.event().unwrap(), None);
    assert!(commit(&mut results, H, &dry, entry_digest(b"x")).is_err());

    let ev = w.cli(&results, H, LINE).unwrap();
    let event = ev.event().unwrap().unwrap();
    let hash = entry_digest(&event);
    assert!(commit(&mut results, Principal::Agent, &ev, hash).is_err());
    commit(&mut results, H, &ev, hash).unwrap();
    assert_eq!(w.cli(&results, H, LINE).unwrap_err().code(), "duplicate_result");

    let agent = w.cli(&ResultStore::new(), Principal::Agent, LINE).unwrap().event().unwrap().unwrap();
    let by_agent = [(entry_digest(&agent), Principal::Agent, agent.as_slice())];
    assert_eq!(replay_into(&w, &by_agent), (ReplayOutcome::Identical, 1));
    let entries = [(hash, H, event.as_slice())];
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Identical, 1));

    // The same entry twice, another principal, an extra field, and no event at all.
    assert_eq!(replay_into(&w, &[entries[0], entries[0]]), (ReplayOutcome::Divergent, 1));
    assert_eq!(replay_into(&w, &[(hash, Principal::Agent, &event)]), (ReplayOutcome::Divergent, 0));
    let extra = String::from_utf8(event.clone()).unwrap().replacen('{', r#"{"a":1,"#, 1);
    assert_eq!(replay_into(&w, &[(hash, H, extra.as_bytes())]), (ReplayOutcome::Divergent, 0));
    assert_eq!(replay_into(&w, &[(hash, H, b"{}")]), (ReplayOutcome::NotReplayable, 0));

    // One coordinate of an interior point, one bit away.
    let mut points = w.store.point_set("plate").unwrap().points.clone();
    points[0][0] = f64::from_bits(points[0][0].to_bits() ^ 1);
    w.store.insert_point_set("plate", points).unwrap();
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Divergent, 0));
}
