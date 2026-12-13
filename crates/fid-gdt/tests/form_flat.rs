//! Acceptance tests for `GDT.FORM.FLAT` through the command layer (`check.eval_flatness@1`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gdt::chars::dprof::{Branch, CharId, DprofState, KeyVocabulary};
use fid_gdt::chars::interp::{RegisterSources, RegisterStore, RegisterView};
use fid_gdt::chars::record::{ResultStore, RunId};
use fid_gdt::chars::spec::{load_project, SpecState};
use fid_gdt::dim::linear::LinearStore;
use fid_gdt::dmt_flow::roster::Roster;
use fid_gdt::dmt_flow::status::{CoiInputs, JournalExtract, Published, Purpose, JOURNAL_SCHEMA};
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
    table_with(|variants| {
        let CValue::Obj(variant) = &mut variants[0] else { panic!() };
        let Some(CValue::Arr(steps)) = variant.get_mut("steps") else { panic!() };
        edit(steps);
    })
}

/// The synthetic table; `edit` can change the variants of its flatness row.
fn table_with(edit: impl Fn(&mut Vec<CValue>)) -> DmtTable {
    let mut v = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let CValue::Obj(o) = &mut v else { panic!() };
    let Some(CValue::Arr(rows)) = o.get_mut("rows") else { panic!() };
    for row in rows {
        let CValue::Obj(row) = row else { panic!() };
        if st(&row["key"]) == "dmt:asme/flatness/none@1" {
            let Some(CValue::Arr(variants)) = row.get_mut("variants") else { panic!() };
            edit(variants);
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
    let record = ev.record(entry_digest(b"x")).unwrap();
    assert_eq!(record.value().value().to_bits(), unhex(&o["value_si"]).to_bits());
    assert_eq!((record.value().unit(), record.algorithm().as_str()), ("si:m", "fit.plane.mz@1.0.0"));
    assert_eq!(record.input_digests(), [w.store.point_set("plate").unwrap().digest]);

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

/// REQ-005: a minimum that is not proven says so in the record.
#[test]
fn an_unproven_minimum_says_so_in_the_record() {
    let mut w = World::new();
    let s3 = 3.0_f64.sqrt();
    let mut points = vec![[0.05, 0.05 / s3, 0.1 * (2.0_f64 / 3.0).sqrt()]];
    for i in 0..=6 {
        for j in 0..=(6 - i) {
            let (b, c) = (f64::from(i) / 6.0, f64::from(j) / 6.0);
            points.push([0.1 * b + 0.05 * c, 0.05 * s3 * c, 0.0]);
        }
    }
    w.store.insert_point_set("peak", points).unwrap();
    let ev = w.cli(&ResultStore::new(), H, "eval-flatness --run run-1 --char flat-1 --points peak").unwrap();
    assert_eq!(measurand(&ev), "flatness(peak, minimum_zone, local_optimum_only)");
}

/// The variant asked for is the one that is run and recorded.
#[test]
fn the_variant_chooses_the_chain() {
    let mut w = World::new();
    w.table = table_with(|variants| {
        let mut ls = variants[0].clone();
        let CValue::Obj(v) = &mut ls else { panic!() };
        v.insert("variant".to_owned(), CValue::Str("ls".to_owned()));
        let Some(CValue::Arr(steps)) = v.get_mut("steps") else { panic!() };
        let CValue::Obj(association) = &mut steps[2] else { panic!() };
        association.insert("alg".to_owned(), CValue::Str("syn.assoc.least_squares@0.1.0".to_owned()));
        variants.push(ls);
    });
    let results = ResultStore::new();
    for (args, variant, association) in [("", "default", "minimum_zone"), (" --variant ls", "ls", "least_squares")] {
        let ev = w.cli(&results, H, &format!("{LINE}{args}")).unwrap();
        let value = ev.to_value();
        let o = obj(&value);
        assert_eq!(st(&obj(&o["chain"])["variant"]), variant);
        assert_eq!(st(&obj(&o["form"])["association"]), association);
        let event = ev.event().unwrap().unwrap();
        assert_eq!(replay_into(&w, &[(entry_digest(&event), H, &event)]), (ReplayOutcome::Identical, 1));
    }
}

/// A chain that names a step this check does not run is refused, so no record claims it.
#[test]
fn req004_steps_that_are_not_run_are_refused() {
    let swaps = [
        (3, "syn.eval.rms@0.1.0"),
        (3, "syn.eval.max_deviation@0.1.0"),
        (1, "syn.extract.every_tenth@0.1.0"),
        (0, "syn.partition.exclude_border@0.1.0"),
    ];
    for (index, alg) in swaps {
        let mut w = World::new();
        w.table = table(|steps| {
            let CValue::Obj(step) = &mut steps[index] else { panic!() };
            step.insert("alg".to_owned(), CValue::Str(alg.to_owned()));
        });
        let e = w.cli(&ResultStore::new(), H, LINE).unwrap_err();
        assert_eq!(e.to_string(), format!("unsupported_step{{{alg}}}"));
    }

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
    assert!(ev.payload().value_si >= 8e-6);
    let record = ev.record(entry_digest(b"x")).unwrap();
    assert_eq!(record.algorithm().as_str(), "fit.plane.ls@1.0.0");
    assert_eq!(record.value().value().to_bits(), ev.payload().value_si.to_bits());
}

fn replay_into(w: &World, entries: &[(Digest, Principal, &[u8])]) -> (ReplayOutcome, usize) {
    with_sources("v1", |sources| replay_with(w, &RegisterStore::new(), sources, entries))
}

fn replay_with(
    w: &World,
    store: &RegisterStore,
    sources: &RegisterSources<'_>,
    entries: &[(Digest, Principal, &[u8])],
) -> (ReplayOutcome, usize) {
    let r = replay(&w.inputs(), &ReplayRegisters { store, sources }, entries);
    (r.outcome, r.steps)
}

/// What a register is checked against when list `version` is the latest published one.
fn with_sources<T>(version: &str, f: impl FnOnce(&RegisterSources<'_>) -> T) -> T {
    let journal = JournalExtract::load(&read("interp/currency/journal.json")).unwrap();
    let rosters = vec![Roster::load(&read("status/roster.json")).unwrap()];
    let coi = CoiInputs::load(&read("status/reviewers.toml"), &read("status/profiles.toml")).unwrap();
    let published = read(&format!("interp/currency/published_{version}.json"));
    let prior = Published::load(&read("interp/currency/published_v1.json")).unwrap();
    let sources = RegisterSources {
        journal: &journal,
        rosters: &rosters,
        coi: &coi,
        published: &published,
        pinned_prior: &prior,
    };
    f(&sources)
}

/// An event replays through the register it pins, also after a newer one is published, and not
/// through the one the caller holds.
#[test]
fn replay_uses_the_pinned_register() {
    let mut w = World::new();
    let r1 = read("interp/currency/register_r1.json");
    w.register = with_sources("v1", |s| RegisterView::load(&r1, s, Purpose::Evaluate));
    assert!(w.register.is_verified());
    let first = w.cli(&ResultStore::new(), H, LINE).unwrap();
    let event = first.event().unwrap().unwrap();
    let entries = [(entry_digest(&event), H, event.as_slice())];
    let mut registers = RegisterStore::new();
    registers.put(&r1).unwrap();
    with_sources("v2", |s| {
        w.register = RegisterView::none(s.journal);
        assert_eq!(replay_with(&w, &registers, s, &entries), (ReplayOutcome::Identical, 1));
        // The event does not hold the rules and why each has its status: the record does.
        let again = replay(&w.inputs(), &ReplayRegisters { store: &registers, sources: s }, &entries).store;
        let want = first.record(entries[0].0).unwrap();
        let (run, char) = (RunId::parse("run-1").unwrap(), CharId::parse("flat-1").unwrap());
        assert_eq!(again.get(H, &run, &char).unwrap().canonical_json(), want.canonical_json());
        assert_eq!(replay_with(&w, &RegisterStore::new(), s, &entries), (ReplayOutcome::NotReplayable, 0));
    });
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
    for (bytes, who) in [(&event, H), (&agent, Principal::Agent)] {
        let doc = fid_canon::parse(bytes).unwrap();
        assert_eq!(st(&obj(&doc)["branch"]), Branch::for_principal(who).as_str());
    }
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
