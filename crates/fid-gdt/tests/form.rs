//! Acceptance tests for `GDT.FORM.FLAT`, `GDT.FORM.ROUND`, `GDT.FORM.CYL` and
//! `GDT.FORM.STRAIGHT.CMD` through their command layer (`check.eval_flatness@1`,
//! `check.eval_roundness@1`, `check.eval_cylindricity@1`, `check.eval_straightness@1`).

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
    commit, cylindricity_command_def, eval_cylindricity, eval_flatness, eval_roundness, eval_straightness,
    flatness_command_def, invoke_cli, invoke_mcp, replay, roundness_command_def, straightness_command_def, EvalError,
    EvalInputs, Evaluated, FormInput, FormRequest, EVAL_FLATNESS_MCP, EVAL_ROUNDNESS_MCP,
};
use fid_gps::dmt::DmtTable;
use fid_gps::form::{FitOutcome, FitProvider, FormElement, FormError, KrnFitProvider};
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod staged;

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
    table_of("flatness", edit)
}

/// The synthetic table; `edit` can change the variants of the row of `characteristic`.
fn table_of(characteristic: &str, edit: impl Fn(&mut Vec<CValue>)) -> DmtTable {
    let mut v = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let CValue::Obj(o) = &mut v else { panic!() };
    let Some(CValue::Arr(rows)) = o.get_mut("rows") else { panic!() };
    for row in rows {
        let CValue::Obj(row) = row else { panic!() };
        if st(&row["key"]) == format!("dmt:asme/{characteristic}/none@1") {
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
    // A result of a stage is in the way too, and that is said before the fit and in a dry run.
    let staged = staged::with_a_stage(&ev.record(hash).unwrap(), &w.dprof, &w.register);
    assert_eq!(w.cli(&staged, H, &format!("{LINE} --dry-run")).unwrap_err().code(), "duplicate_result");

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

// ------------------------------------------------------------------ roundness (GDT.FORM.ROUND)

const GIVEN: &str = "eval-roundness --run run-1 --char flat-1 --sections s5,s10,s15 --json";
const CUT: &str = "eval-roundness --run run-1 --char flat-1 --points cloud --variant cut --json";

fn fixture_points(v: &CValue) -> Vec<[f64; 3]> {
    arr(v).iter().map(|p| [0, 1, 2].map(|k| num(&arr(p)[k]))).collect()
}

/// The flatness world with the roundness fixtures, and a `cut` variant of the circularity row.
fn round_world() -> World {
    let mut w = World::new();
    let given = fid_canon::parse(&read("form/round_known_mz.json")).unwrap();
    for (name, s) in ["s5", "s10", "s15"].iter().zip(arr(&obj(&given)["sections"])) {
        w.store.insert_point_set(name, fixture_points(&obj(s)["points"])).unwrap();
    }
    let cloud = fid_canon::parse(&read("form/round_from_cylinder_cloud.json")).unwrap();
    w.store.insert_point_set("cloud", fixture_points(&obj(&cloud)["points"])).unwrap();
    let hex = |v: f64| format!("0x{:016x}", v.to_bits());
    let step = format!(
        r#"{{"alg":"syn.extract.sections@0.1.0","kind":"extraction","params":{{"along":"z","axis_fit":"fit.cylinder.ls","band_half_width":"{}","count":"3","first":"{}","spacing":"{}"}}}}"#,
        hex(1e-4),
        hex(0.005),
        hex(0.005)
    );
    w.table = table_of("circularity", |variants| {
        let mut cut = variants[0].clone();
        let CValue::Obj(v) = &mut cut else { panic!() };
        v.insert("variant".to_owned(), CValue::Str("cut".to_owned()));
        let Some(CValue::Arr(steps)) = v.get_mut("steps") else { panic!() };
        steps[1] = fid_canon::parse(step.as_bytes()).unwrap();
        variants.insert(0, cut);
    });
    w
}

/// AC-1 and REQ-002: the worst section is the value, and every section is listed.
#[test]
fn round_ac1_given_sections() {
    let w = round_world();
    let results = ResultStore::new();
    let ev = w.cli(&results, H, GIVEN).unwrap();
    let raw = br#"{"char":"flat-1","run":"run-1","sections":["s5","s10","s15"]}"#;
    let mcp = invoke_mcp(&results, &w.inputs(), H, EVAL_ROUNDNESS_MCP, raw).unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());

    let value = ev.to_value();
    let o = obj(&value);
    assert!((unhex(&o["value_si"]) - 6e-6).abs() <= 1e-12);
    assert_eq!((st(&o["command"]), st(&o["evaluation_basis"])), ("check.eval_roundness@1", "POINTS"));
    assert_eq!(arr(&o["sections"]).iter().map(st).collect::<Vec<_>>(), ["s5", "s10", "s15"]);
    assert_eq!(o.get("points"), None);
    let form = obj(&o["form"]);
    assert_eq!((st(&form["worst_section"]), &form["axis"]), ("1", &CValue::Null));
    for (s, (position, width)) in arr(&form["sections"]).iter().zip([(0.005, 4e-6), (0.01, 6e-6), (0.015, 5e-6)]) {
        let s = obj(s);
        assert_eq!(unhex(&s["position"]), position);
        assert!((unhex(&obj(&s["form"])["value_si_hex"]) - width).abs() <= 1e-12);
    }
    assert_eq!(measurand(&ev), "circularity(3 sections, minimum_zone)");
    let record = ev.record(entry_digest(b"x")).unwrap();
    assert_eq!(record.value().value().to_bits(), unhex(&o["value_si"]).to_bits());
    assert_eq!(record.algorithm().as_str(), "fit.circle2d.mz_vor@1.0.0");
    let mut digests = ["s5", "s10", "s15"].map(|n| w.store.point_set(n).unwrap().digest);
    digests.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    assert_eq!(record.input_digests(), digests);
    assert_eq!(ev.payload(), &ev.roundness().unwrap().sections[1].form);
}

/// AC-2: the record of a cut holds the axis, the positions and the band.
#[test]
fn round_ac2_sections_cut_from_a_cloud() {
    let w = round_world();
    let ev = w.cli(&ResultStore::new(), H, CUT).unwrap();
    let value = ev.to_value();
    let event = fid_canon::parse(&ev.event().unwrap().unwrap()).unwrap();
    let (o, e) = (obj(&value), obj(&event));
    assert!((unhex(&o["value_si"]) - 7e-6).abs() <= 1e-9);
    assert_eq!((st(&o["points"]), o.get("sections")), ("cloud", None));
    let axis = obj(&obj(&o["form"])["axis"]);
    assert_eq!((unhex(&axis["band_half_width"]), st(&axis["along"])), (1e-4, "z"));
    assert_eq!(st(&axis["algorithm_id"]), "fit.cylinder.ls@1.0.0");
    assert_eq!(obj(&e["form"])["axis"], obj(&o["form"])["axis"]);
    for (s, (position, width)) in
        arr(&obj(&e["form"])["sections"]).iter().zip([(0.005, 4e-6), (0.01, 7e-6), (0.015, 5e-6)])
    {
        assert_eq!(unhex(&arr(s)[0]), position);
        assert!((unhex(&arr(s)[1]) - width).abs() <= 1e-9);
    }
    assert_eq!(st(&obj(&e["form"])["association"]), "minimum_zone");
    assert_eq!(measurand(&ev), "circularity(cloud, minimum_zone)");
}

/// The results have exactly the fields the schema declares, whichever input was given, and the
/// parameters take one of the two inputs.
#[test]
fn round_results_match_their_schema() {
    let w = round_world();
    let def = roundness_command_def().unwrap();
    let ids: Vec<String> = def.algorithms.iter().map(ToString::to_string).collect();
    assert_eq!(ids, ["fit.circle2.ls@1.0.0", "fit.circle2d.mz_vor@1.0.0", "fit.cylinder.ls@1.0.0"]);
    let either = br#"[{"required":["points"]},{"required":["sections"]}]"#;
    assert_eq!(obj(&def.params_schema)["oneOf"], fid_canon::parse(either).unwrap());
    let schema = def.result_schema;
    let declared = obj(&obj(&schema)["properties"]);
    let required: Vec<&str> = arr(&obj(&schema)["required"]).iter().map(st).collect();
    for (line, input) in [(GIVEN, "sections"), (CUT, "points")] {
        let value = w.cli(&ResultStore::new(), H, line).unwrap().to_value();
        let mut want = required.clone();
        want.push(input);
        want.sort_unstable();
        assert_eq!(obj(&value).keys().collect::<Vec<_>>(), want);
        assert!(want.iter().all(|k| declared.contains_key(*k)));
    }
}

/// AC-3, and what else is refused before anything is recorded.
#[test]
fn round_errors() {
    let mut w = round_world();
    let mut short = w.store.point_set("s10").unwrap().points.clone();
    short.truncate(2);
    w.store.insert_point_set("two", short).unwrap();
    w.store.insert_point_set("s5-again", w.store.point_set("s5").unwrap().points.clone()).unwrap();
    let results = ResultStore::new();
    let e = w.cli(&results, H, "eval-roundness --run run-1 --char flat-1 --sections s5,two,s15").unwrap_err();
    assert_eq!(
        (e.code(), e.to_string().as_str()),
        ("too_few_points", "section 1: too_few_points{required=4, given=2}")
    );
    for (args, code) in [
        ("--points cloud", "section_spec_missing"),
        ("--sections s5 --variant cut", "unsupported_step"),
        ("--sections cloud", "section_not_planar"),
        ("--sections s5,nothing", "point_set_missing"),
        ("--sections s5,s5", "bad_params"),
        ("--sections s5,,s10", "bad_params"),
        ("--sections s5 --points cloud", "bad_params"),
        ("--sections s5 --sections s10", "bad_params"),
        ("", "bad_params"),
    ] {
        let line = format!("eval-roundness --run run-1 --char flat-1 {args}");
        assert_eq!(w.cli(&results, H, &line).unwrap_err().code(), code, "{args}");
    }
    let many = vec!["s5"; 257].join(",");
    let line = format!("eval-roundness --run run-1 --char flat-1 --sections {many}");
    assert_eq!(w.cli(&results, H, &line).unwrap_err().to_string(), "bad_params{bad number of sections}");
    for raw in [
        r#"{"char":"flat-1","run":"run-1","sections":"s5"}"#,
        r#"{"char":"flat-1","run":"run-1","sections":[1]}"#,
        r#"{"char":"flat-1","run":"run-1","sections":[]}"#,
    ] {
        let e = invoke_mcp(&results, &w.inputs(), H, EVAL_ROUNDNESS_MCP, raw.as_bytes()).unwrap_err();
        assert_eq!(e.code(), "bad_params", "{raw}");
    }
    let flat = br#"{"char":"flat-1","run":"run-1","sections":["s5"]}"#;
    assert_eq!(invoke_mcp(&results, &w.inputs(), H, EVAL_FLATNESS_MCP, flat).unwrap_err().code(), "bad_params");
    assert_eq!(w.cli(&results, H, &LINE.replace("--points plate", "--sections s5")).unwrap_err().code(), "bad_params");

    // The same points under two names are two inputs.
    let both = w.cli(&results, H, "eval-roundness --run run-1 --char flat-1 --sections s5,s5-again").unwrap();
    assert_eq!(both.roundness().unwrap().sections.len(), 2);
    assert_eq!(both.record(entry_digest(b"x")).unwrap().input_digests().len(), 2);
}

/// AC-4: exact replay of both kinds of input, and what makes it diverge.
#[test]
fn round_ac4_exact_replay() {
    let mut w = round_world();
    for line in [GIVEN, CUT] {
        let event = w.cli(&ResultStore::new(), H, line).unwrap().event().unwrap().unwrap();
        let entries = [(entry_digest(&event), H, event.as_slice())];
        assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Identical, 1), "{line}");
    }
    let given = w.cli(&ResultStore::new(), H, GIVEN).unwrap().event().unwrap().unwrap();
    let text = String::from_utf8(given.clone()).unwrap();
    for (from, to) in [
        (r#"["s5","s10","s15"]"#, r#"["s10","s5","s15"]"#),
        (r#""worst_section":"1""#, r#""worst_section":"0""#),
        ("check.eval_roundness@1", "check.eval_flatness@1"),
        (r#""run":"run-1""#, r#""points":"cloud","run":"run-1""#),
    ] {
        assert!(text.contains(from), "{from}");
        let changed = text.replace(from, to);
        let outcome = replay_into(&w, &[(entry_digest(b"x"), H, changed.as_bytes())]).0;
        assert_ne!(outcome, ReplayOutcome::Identical, "{to}");
    }
    // A section that is not the worst one, one bit away.
    let mut points = w.store.point_set("s5").unwrap().points.clone();
    points[0][0] = f64::from_bits(points[0][0].to_bits() ^ 1);
    w.store.insert_point_set("s5", points).unwrap();
    assert_eq!(replay_into(&w, &[(entry_digest(&given), H, &given)]), (ReplayOutcome::Divergent, 0));
}

/// The longest event still replays, and the event covers what it only summarises.
#[test]
fn round_event_fits_and_covers_the_whole_result() {
    let mut w = round_world();
    let points = w.store.point_set("s10").unwrap().points.clone();
    let names: Vec<String> = (0..256).map(|i| format!("s{i:0>127}")).collect();
    for name in &names {
        w.store.insert_point_set(name, points.clone()).unwrap();
    }
    let run = "r".repeat(128);
    let raw = format!(r#"{{"char":"flat-1","run":"{run}","sections":["{}"]}}"#, names.join("\",\""));
    // The fallback's flag makes the event longer.
    let inputs = EvalInputs { krn: &NoMinimumZone, ..w.inputs() };
    let ev = invoke_mcp(&ResultStore::new(), &inputs, H, EVAL_ROUNDNESS_MCP, raw.as_bytes()).unwrap();
    assert!(ev.event().unwrap().unwrap().len() > 64_000);
    assert_eq!(measurand(&ev), "circularity(256 sections, least_squares, conservative_upper_bound)");
    let ev = invoke_mcp(&ResultStore::new(), &w.inputs(), H, EVAL_ROUNDNESS_MCP, raw.as_bytes()).unwrap();
    let event = ev.event().unwrap().unwrap();
    assert!(event.len() < 64 * 1024, "{}", event.len());
    assert_eq!(replay_into(&w, &[(entry_digest(&event), H, &event)]), (ReplayOutcome::Identical, 1));

    let value = ev.to_value();
    let event = fid_canon::parse(&event).unwrap();
    let full = fid_canon::to_canonical_bytes(&obj(&value)["form"]).unwrap();
    assert_eq!(st(&obj(&obj(&event)["form"])["form_digest"]), entry_digest(&full).as_str());
}

/// A check finds its own row: a flatness record is not made for a roundness request.
#[test]
fn round_uses_the_circularity_row() {
    let w = round_world();
    let of = |line| {
        let value = w.cli(&ResultStore::new(), H, line).unwrap().to_value();
        st(&obj(&obj(&value)["chain"])["row"]).to_owned()
    };
    assert_eq!((of(GIVEN).as_str(), of(LINE).as_str()), ("dmt:asme/circularity/none@1", "dmt:asme/flatness/none@1"));
}

// ------------------------------------------------------------------ cylindricity (GDT.FORM.CYL)

const CYL: &str = "eval-cylindricity --run run-1 --char flat-1 --points shaft --json";

fn cyl_world() -> World {
    let mut w = World::new();
    let doc = fid_canon::parse(&read("form/cyl_known_mz.json")).unwrap();
    for c in arr(&obj(&doc)["cases"]) {
        w.store.insert_point_set(st(&obj(c)["name"]), fixture_points(&obj(c)["points"])).unwrap();
    }
    w
}

/// AC-1 and AC-4: the planted value by CLI and MCP, its row, record and schema, and exact replay.
#[test]
fn cyl_ac1_ac4_value_record_and_replay() {
    let mut w = cyl_world();
    let results = ResultStore::new();
    let ev = w.cli(&results, H, CYL).unwrap();
    let raw = br#"{"char":"flat-1","points":"shaft","run":"run-1"}"#;
    let mcp = invoke_mcp(&results, &w.inputs(), H, "check_eval_cylindricity", raw).unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());

    let value = ev.to_value();
    let o = obj(&value);
    assert!((unhex(&o["value_si"]) - 5e-6).abs() <= 1e-12);
    assert_eq!((st(&o["command"]), st(&o["evaluation_basis"])), ("check.eval_cylindricity@1", "POINTS"));
    assert_eq!(st(&obj(&o["chain"])["row"]), "dmt:asme/cylindricity/none@1");
    let form = obj(&o["form"]);
    assert_eq!((st(&form["element"]), st(&form["algorithm_id"])), ("cylinder", "fit.cylinder.mz@1.0.0"));
    assert_eq!(st(&obj(&form["reference"])["kind"]), "cylinder");
    assert_eq!(measurand(&ev), "cylindricity(shaft, minimum_zone)");
    let record = ev.record(entry_digest(b"x")).unwrap();
    assert_eq!(record.algorithm().as_str(), "fit.cylinder.mz@1.0.0");
    assert_eq!(record.value().value().to_bits(), unhex(&o["value_si"]).to_bits());

    let def = cylindricity_command_def().unwrap();
    let ids: Vec<String> = def.algorithms.iter().map(ToString::to_string).collect();
    assert_eq!(ids, ["fit.cylinder.ls@1.0.0", "fit.cylinder.mz@1.0.0"]);
    let schema = obj(&def.result_schema);
    let keys: Vec<&String> = o.keys().collect();
    // `near` is there only where the call has it.
    let without_near: Vec<&String> = obj(&schema["properties"]).keys().filter(|k| *k != "near").collect();
    assert_eq!(keys, without_near);
    assert_eq!(keys.len(), arr(&schema["required"]).len());

    let event = ev.event().unwrap().unwrap();
    let entries = [(entry_digest(&event), H, event.as_slice())];
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Identical, 1));
    // Not as the event of another check.
    let text = String::from_utf8(event.clone()).unwrap();
    for other in ["check.eval_flatness@1", "check.eval_roundness@1", "check.eval_straightness@1"] {
        let changed = text.replace("check.eval_cylindricity@1", other);
        assert_ne!(changed, text);
        let outcome = replay_into(&w, &[(entry_digest(changed.as_bytes()), H, changed.as_bytes())]).0;
        assert_ne!(outcome, ReplayOutcome::Identical, "{other}");
    }
    let sections = FormRequest {
        run: "run-1",
        char: "flat-1",
        input: FormInput::Sections(vec!["shaft"]),
        variant: None,
        near: None,
    };
    let e = eval_cylindricity(&ResultStore::new(), &w.inputs(), H, &sections, true).unwrap_err();
    assert!(e.to_string().contains("sections are for roundness"), "{e}");
    let mut points = w.store.point_set("shaft").unwrap().points.clone();
    points[0][0] = f64::from_bits(points[0][0].to_bits() ^ 1);
    w.store.insert_point_set("shaft", points).unwrap();
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Divergent, 0));
}

/// Eight points of a hole of 20 mm: they lie exactly on two others of 17.32 mm too. The refusal says what to type, and
/// with that the value is that of the hole, in the result, the event and its replay.
#[test]
fn cyl_with_a_direction() {
    let mut w = cyl_world();
    let points = (0..8_u32).map(|i| {
        let t = core::f64::consts::FRAC_PI_2 * f64::from(i % 4);
        [0.01 * t.cos(), 0.01 * t.sin(), 0.01 * f64::from(i / 4)]
    });
    w.store.insert_point_set("hole", points.collect()).unwrap();
    let results = ResultStore::new();
    let line = CYL.replace("shaft", "hole");
    let e = w.cli(&results, H, &line).unwrap_err().to_string();
    for part in ["fit_refused{axis_ambiguous}: ", "diameters from 17.3", "20.000 mm", "--near 0,0,1"] {
        assert!(e.contains(part), "{part}: {e}");
    }
    let ev = w.cli(&results, H, &format!("{line} --near 0,0,1")).unwrap();
    let raw = br#"{"char":"flat-1","near":[0,0,1],"points":"hole","run":"run-1"}"#;
    let mcp = invoke_mcp(&results, &w.inputs(), H, "check_eval_cylindricity", raw).unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());
    let value = ev.to_value();
    assert!(unhex(&obj(&value)["value_si"]).abs() < 1e-12);
    assert_eq!(unhex(&arr(&obj(&value)["near"])[2]), 1.0);
    let event = ev.event().unwrap().unwrap();
    assert_eq!(replay_into(&w, &[(entry_digest(&event), H, event.as_slice())]), (ReplayOutcome::Identical, 1));
    for bad in ["--near 0,0", "--near up", "--near 0,0,1 --near 0,0,1", "--near"] {
        assert_eq!(w.cli(&results, H, &format!("{line} {bad}")).unwrap_err().code(), "bad_params", "{bad}");
    }
    assert_eq!(w.cli(&results, H, &format!("{line} --near 0,0,0")).unwrap_err().code(), "fit_refused");
    let flat = CYL.replace("eval-cylindricity", "eval-flatness") + " --near 0,0,1";
    assert_eq!(w.cli(&results, H, &flat).unwrap_err().code(), "bad_params");
}

/// A minimum zone that is not proven the narrowest.
struct Unproven;

impl FitProvider for Unproven {
    fn mz_available(&self, _: FormElement) -> bool {
        true
    }

    fn fit_minimum_zone(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        let outcome = KrnFitProvider.fit_least_squares(element, points)?;
        Ok(FitOutcome { algorithm_id: "fit.cylinder.mz@1.0.0".to_owned(), local_optimum_only: true, ..outcome })
    }

    fn fit_least_squares(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

/// AC-2 and the fallback: what the value is worth is in the record.
#[test]
fn cyl_ac2_flags_are_in_the_record() {
    let mut w = cyl_world();
    let line = CYL.replace("shaft", "half_shell");
    w.krn = &Unproven;
    let ev = w.cli(&ResultStore::new(), H, &line).unwrap();
    assert_eq!(measurand(&ev), "cylindricity(half_shell, minimum_zone, local_optimum_only)");
    w.krn = &NoMinimumZone;
    let ev = w.cli(&ResultStore::new(), H, &line).unwrap();
    assert_eq!(measurand(&ev), "cylindricity(half_shell, least_squares, conservative_upper_bound)");
}

/// AC-3, and that only roundness takes sections. The row's minimum is below the geometric one.
#[test]
fn cyl_errors() {
    let mut w = cyl_world();
    let five = w.store.point_set("shaft").unwrap().points[..5].to_vec();
    w.store.insert_point_set("five", five).unwrap();
    w.table = table_of("cylindricity", |variants| {
        let CValue::Obj(v) = &mut variants[0] else { panic!() };
        let Some(CValue::Arr(steps)) = v.get_mut("steps") else { panic!() };
        let minimum = br#"{"alg":"syn.extract.all_points@0.1.0","kind":"extraction","params":{"min_points":"5"}}"#;
        steps[1] = fid_canon::parse(minimum).unwrap();
    });
    let results = ResultStore::new();
    let e = w.cli(&results, H, &CYL.replace("shaft", "five")).unwrap_err();
    assert_eq!(e.to_string(), "too_few_points{required=6, given=5}");
    for line in [CYL.replace("--points shaft", "--sections shaft"), CYL.replace(" --points shaft", "")] {
        assert_eq!(w.cli(&results, H, &line).unwrap_err().code(), "bad_params", "{line}");
    }
}

/// Every check has its own function and definition, and both name its command.
#[test]
fn every_check_is_its_own_command() {
    let (w, cyl, strip) = (round_world(), cyl_world(), line_world(|_| ()));
    let results = ResultStore::new();
    let of = |input| FormRequest { run: "run-1", char: "flat-1", input, variant: None, near: None };
    let command = |ev: Evaluated| st(&obj(&ev.to_value())["command"]).to_owned();
    let flat = eval_flatness(&results, &w.inputs(), H, &of(FormInput::Points("plate")), true).unwrap();
    let round = eval_roundness(&results, &w.inputs(), H, &of(FormInput::Sections(vec!["s5"])), true).unwrap();
    let cyl = eval_cylindricity(&results, &cyl.inputs(), H, &of(FormInput::Points("shaft")), true).unwrap();
    let line = eval_straightness(&results, &strip.inputs(), H, &of(FormInput::Points("strip")), true).unwrap();
    for (ev, def, id) in [
        (flat, flatness_command_def().unwrap(), "check.eval_flatness"),
        (round, roundness_command_def().unwrap(), "check.eval_roundness"),
        (cyl, cylindricity_command_def().unwrap(), "check.eval_cylindricity"),
        (line, straightness_command_def().unwrap(), "check.eval_straightness"),
    ] {
        let full = format!("{id}@1");
        assert_eq!((command(ev), def.id.as_str()), (full.clone(), id));
        assert_eq!(def.effects.iter().map(ToString::to_string).collect::<Vec<_>>(), std::slice::from_ref(&full));
        let names = &obj(&obj(&obj(&def.result_schema)["properties"])["command"])["enum"];
        assert_eq!(arr(names).iter().map(st).collect::<Vec<_>>(), [full]);
    }
}

// ------------------------------------------------------------------ straightness (GDT.FORM.STRAIGHT.CMD)

const STRAIGHT: &str = "eval-straightness --run run-1 --char flat-1 --points strip --json";

/// The flatness world with the planted strip, and its cut in the straightness row. `cut` can change
/// the cut's parameters.
fn line_world(cut: impl Fn(&mut BTreeMap<String, CValue>)) -> World {
    let mut w = World::new();
    let doc = fid_canon::parse(&read("form/straight_lines_planted.json")).unwrap();
    w.store.insert_point_set("strip", fixture_points(&obj(&doc)["points"])).unwrap();
    let third = 1.0 / 3.0;
    let lengths = [
        ("band_half_width", 2.5e-4_f64),
        ("line_direction_x", 2.0 * third),
        ("line_direction_y", third),
        ("line_direction_z", -2.0 * third),
        ("origin_x", 0.3),
        ("origin_y", -0.2),
        ("origin_z", 0.15),
        ("plane_normal_x", third),
        ("plane_normal_y", 2.0 * third),
        ("plane_normal_z", 2.0 * third),
        ("spacing", 0.002),
    ];
    let text = |s: &str| CValue::Str(s.to_owned());
    let mut params: BTreeMap<String, CValue> =
        lengths.iter().map(|(k, v)| ((*k).to_owned(), text(&format!("0x{:016x}", v.to_bits())))).collect();
    params.insert("range_start".to_owned(), text("1"));
    params.insert("range_end".to_owned(), text("5"));
    cut(&mut params);
    w.table = table_of("straightness", |variants| {
        let CValue::Obj(v) = &mut variants[0] else { panic!() };
        let Some(CValue::Arr(steps)) = v.get_mut("steps") else { panic!() };
        let CValue::Obj(step) = &mut steps[1] else { panic!() };
        step.insert("alg".to_owned(), text("syn.extract.line_elements@0.1.0"));
        step.insert("params".to_owned(), CValue::Obj(params.clone()));
    });
    w
}

/// AC-1, REQ-001 and REQ-003: the worst element is the value, every element is listed, the result
/// names its path, and CLI and MCP say the same.
#[test]
fn straight_ac1_line_elements() {
    let w = line_world(|_| ());
    let results = ResultStore::new();
    let ev = w.cli(&results, H, STRAIGHT).unwrap();
    let raw = br#"{"char":"flat-1","points":"strip","run":"run-1"}"#;
    let mcp = invoke_mcp(&results, &w.inputs(), H, "check_eval_straightness", raw).unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());

    let value = ev.to_value();
    let o = obj(&value);
    assert!((unhex(&o["value_si"]) - 6e-6).abs() <= 1e-12);
    assert_eq!((st(&o["command"]), st(&o["evaluation_basis"])), ("check.eval_straightness@1", "POINTS"));
    assert_eq!(st(&obj(&o["chain"])["row"]), "dmt:asme/straightness/none@1");
    let form = obj(&o["form"]);
    assert_eq!((st(&form["path"]), st(&form["attaining_element"])), ("line_elements", "3"));
    for (i, e) in arr(&form["elements"]).iter().enumerate() {
        let want = if i == 2 { 6e-6 } else { 2e-6 };
        assert!((unhex(&obj(&obj(e)["form"])["value_si_hex"]) - want).abs() <= 1e-12);
    }
    assert_eq!(ev.line_elements().unwrap().elements.len(), 5);
    assert_eq!(ev.payload(), &ev.line_elements().unwrap().elements[2].form);
    assert_eq!(measurand(&ev), "straightness(strip, line_elements, minimum_zone)");
    let record = ev.record(entry_digest(b"x")).unwrap();
    assert_eq!(record.algorithm().as_str(), "fit.line2.mz@1.0.0");
    assert_eq!(record.value().value().to_bits(), unhex(&o["value_si"]).to_bits());
    assert_eq!(record.input_digests(), [w.store.point_set("strip").unwrap().digest]);

    let def = straightness_command_def().unwrap();
    let ids: Vec<String> = def.algorithms.iter().map(ToString::to_string).collect();
    assert_eq!(ids, ["fit.line2.ls@1.0.0", "fit.line2.mz@1.0.0"]);
    let schema = obj(&def.result_schema);
    let keys: Vec<&String> = o.keys().collect();
    assert_eq!(keys, obj(&schema["properties"]).keys().collect::<Vec<_>>());
    assert_eq!(keys.len(), arr(&schema["required"]).len());
}

/// REQ-003: an element that was not evaluated is in the record.
#[test]
fn straight_flags_are_in_the_record() {
    let narrow = |p: &mut BTreeMap<String, CValue>| {
        p.insert("band_half_width".to_owned(), CValue::Str(format!("0x{:016x}", 5e-5_f64.to_bits())));
    };
    let mut w = line_world(narrow);
    let ev = w.cli(&ResultStore::new(), H, STRAIGHT).unwrap();
    assert_eq!(measurand(&ev), "straightness(strip, line_elements, minimum_zone, elements_skipped)");
    w.krn = &NoMinimumZone;
    let ev = w.cli(&ResultStore::new(), H, STRAIGHT).unwrap();
    assert_eq!(
        measurand(&ev),
        "straightness(strip, line_elements, least_squares, conservative_upper_bound, elements_skipped)"
    );
}

/// AC-3, REQ-002, and the derived median line, which the command does not carry out yet.
#[test]
fn straight_errors() {
    let code = |w: &World, line: &str| w.cli(&ResultStore::new(), H, line).unwrap_err().to_string();
    let w = line_world(|p| drop(p.remove("spacing")));
    assert_eq!(code(&w, STRAIGHT), "extraction_params_missing{param: spacing}");
    assert_eq!(w.cli(&ResultStore::new(), H, STRAIGHT).unwrap_err().code(), "extraction_params_missing");
    assert_eq!(code(&w, &STRAIGHT.replace("--points strip", "--sections strip")), "bad_params{unknown option}");

    let mut w = line_world(|_| ());
    let reduction = br#"{"alg":"syn.reduce.median_line@0.1.0","kind":"reduction","params":{}}"#;
    w.table = table_of("straightness", |variants| {
        let CValue::Obj(v) = &mut variants[0] else { panic!() };
        let Some(CValue::Arr(steps)) = v.get_mut("steps") else { panic!() };
        steps.insert(2, fid_canon::parse(reduction).unwrap());
    });
    assert_eq!(code(&w, STRAIGHT), "unsupported_step{syn.reduce.median_line@0.1.0}");

    (w.spec, w.dprof) = load_project(&read("spec/no_spec.fidproj"), &vocabulary()).unwrap();
    let e = w.cli(&ResultStore::new(), H, &STRAIGHT.replace("flat-1", "c-flat-1")).unwrap_err();
    assert_eq!(e.code(), "governing_spec_missing");
}

/// AC-4: exact replay, also with 256 line elements, and what makes it diverge. The event is a summary.
#[test]
fn straight_ac4_exact_replay() {
    let mut w = line_world(|_| ());
    let event = w.cli(&ResultStore::new(), H, STRAIGHT).unwrap().event().unwrap().unwrap();
    let entries = [(entry_digest(&event), H, event.as_slice())];
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Identical, 1));
    let doc = fid_canon::parse(&event).unwrap();
    let full = w.cli(&ResultStore::new(), H, STRAIGHT).unwrap().to_value();
    let full = fid_canon::to_canonical_bytes(&obj(&full)["form"]).unwrap();
    let form = obj(&obj(&doc)["form"]);
    assert_eq!((st(&form["form_digest"]), st(&form["path"])), (entry_digest(&full).as_str(), "line_elements"));
    assert!(arr(&form["elements"]).iter().all(|e| arr(e).len() == 2), "{:?}", form["elements"]);
    // A point of an element that is not the worst one, one bit away.
    let mut points = w.store.point_set("strip").unwrap().points.clone();
    points[0][0] = f64::from_bits(points[0][0].to_bits() ^ 1);
    w.store.insert_point_set("strip", points).unwrap();
    assert_eq!(replay_into(&w, &entries), (ReplayOutcome::Divergent, 0));

    // 256 elements, of which five have points.
    let w = line_world(|p| {
        p.insert("range_start".to_owned(), CValue::Str("-250".to_owned()));
    });
    let event = w.cli(&ResultStore::new(), H, STRAIGHT).unwrap().event().unwrap().unwrap();
    assert!(event.len() < 32 * 1024, "{}", event.len());
    assert_eq!(replay_into(&w, &[(entry_digest(&event), H, &event)]), (ReplayOutcome::Identical, 1));
}
