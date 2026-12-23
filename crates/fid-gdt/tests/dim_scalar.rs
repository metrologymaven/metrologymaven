//! Acceptance tests for `GDT.DIM.SCALAR` through the command layer (`check.eval_scalar@1`
//! and `check.eval_minmax@1`): AC-1..AC-8.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gdt::chars::dprof::{DprofState, KeyVocabulary};
use fid_gdt::chars::interp::{RegisterSources, RegisterStore, RegisterView};
use fid_gdt::chars::record::{EvaluationBasis, Quantity, ResultStore};
use fid_gdt::chars::spec::{load_project, SpecState};
use fid_gdt::dim::scalar::{
    commit, invoke_cli, invoke_mcp, minmax_command_def, replay, scalar_command_def, EvalError, EvalInputs, Evaluated,
    ScalarEvent, ScalarStore, EVAL_MINMAX_COMMAND, EVAL_MINMAX_MCP, EVAL_SCALAR_COMMAND, EVAL_SCALAR_MCP,
    RESULT_SCHEMA,
};
use fid_gdt::dmt_flow::roster::Roster;
use fid_gdt::dmt_flow::status::{CoiInputs, JournalExtract, Published, JOURNAL_SCHEMA};
use fid_gdt::drf::build::ReplayRegisters;
use fid_gps::dim::scalar::{QuantityKind, ScalarElement};
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod staged;

const H: Principal = Principal::Human;
const TOL: f64 = 1e-12;

fn fix(sub: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt").join(sub)
}

fn read(sub: &str) -> Vec<u8> {
    std::fs::read(fix(sub)).unwrap()
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        _ => panic!("expected object"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("expected array"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("expected string"),
    }
}

fn num(v: &CValue) -> f64 {
    match v {
        CValue::Num(n) => *n,
        _ => panic!("expected number"),
    }
}

fn unhex(v: &CValue) -> f64 {
    let s = st(v);
    assert!(s.starts_with("0x") && s.len() == 18, "{s}");
    f64::from_bits(u64::from_str_radix(&s[2..], 16).unwrap())
}

fn test_vocab() -> KeyVocabulary {
    let v = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
    let keys: Vec<&str> = arr(&obj(&v)["keys"]).iter().map(st).collect();
    KeyVocabulary::new(keys).unwrap()
}

fn table() -> DmtTable {
    let mut base = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let sc = fid_canon::parse(&read("dim/scalar_table.json")).unwrap();
    if let CValue::Obj(o) = &mut base {
        if let Some(CValue::Arr(rows)) = o.get_mut("rows") {
            rows.extend(arr(&obj(&sc)["rows"]).iter().cloned());
        }
    }
    DmtTable::from_value(&base).unwrap()
}

struct World {
    spec: SpecState,
    dprof: DprofState,
    table: DmtTable,
    store: ScalarStore,
    register: RegisterView,
}

impl World {
    fn new(chars: &[&str]) -> World {
        let (mut spec, mut dprof) = load_project(&read("spec/plan_asme.fidproj"), &test_vocab()).unwrap();
        for c in chars {
            spec.create_characteristic(&mut dprof, H, "plan-1", c, false).unwrap();
        }
        let journal = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
        let register = RegisterView::none(&JournalExtract::load(journal.as_bytes()).unwrap());
        World { spec, dprof, table: table(), store: ScalarStore::new(), register }
    }

    fn inputs(&self) -> EvalInputs<'_> {
        EvalInputs {
            spec: &self.spec,
            dprof: &self.dprof,
            table: Some(&self.table),
            store: &self.store,
            register: &self.register,
        }
    }
}

struct Regs {
    journal: JournalExtract,
    rosters: Vec<Roster>,
    coi: CoiInputs,
    published: Vec<u8>,
    prior: Published,
}

impl Regs {
    fn new() -> Regs {
        Regs {
            journal: JournalExtract::load(&read("interp/currency/journal.json")).unwrap(),
            rosters: vec![Roster::load(&read("status/roster.json")).unwrap()],
            coi: CoiInputs::load(&read("status/reviewers.toml"), &read("status/profiles.toml")).unwrap(),
            published: read("interp/currency/published_v1.json"),
            prior: Published::load(&read("interp/currency/published_v1.json")).unwrap(),
        }
    }

    fn sources(&self) -> RegisterSources<'_> {
        RegisterSources {
            journal: &self.journal,
            rosters: &self.rosters,
            coi: &self.coi,
            published: &self.published,
            pinned_prior: &self.prior,
        }
    }
}

fn entry_digest(tag: &str, payload: &[u8]) -> Digest {
    let mut buf = Vec::with_capacity(tag.len() + 1 + payload.len());
    buf.extend_from_slice(tag.as_bytes());
    buf.push(b'\n');
    buf.extend_from_slice(payload);
    Digest::from_bytes(fid_canon::digest_bytes(&buf).0)
}

fn source(tag: &str) -> Digest {
    entry_digest("source", tag.as_bytes())
}

/// A world with the fixture's cylinder and cone and its 1,000 deviations.
fn fixture_world(chars: &[&str]) -> World {
    let props = fid_canon::parse(&read("dim/scalar_props.json")).unwrap();
    let e = obj(&obj(&props)["elements"]);
    let set = fid_canon::parse(&read("dim/minmax_set.json")).unwrap();
    let values: Vec<f64> = arr(&obj(&set)["values"]).iter().map(num).collect();
    let cone = ScalarElement::Cone {
        half_angle_rad: num(&obj(&e["cone"])["half_angle_rad"]),
        length: num(&obj(&e["cone"])["length"]),
    };
    let mut w = World::new(chars);
    w.store
        .insert_element("cyl-1", ScalarElement::Cylinder { length: num(&obj(&e["cylinder"])["length"]) }, source("cyl"))
        .unwrap();
    w.store.insert_element("cone-1", cone, source("cone")).unwrap();
    w.store
        .insert_value_set("devs-1000", QuantityKind::Length, EvaluationBasis::Points, source("devs"), values)
        .unwrap();
    w
}

/// Runs a command line such as `eval-scalar --char c --element e ...` in run `run-1`.
fn cli(w: &World, results: &ResultStore, who: Principal, line: &str) -> Result<Evaluated, EvalError> {
    let mut args: Vec<&str> = line.split_whitespace().collect();
    args.extend(["--run", "run-1", "--json"]);
    invoke_cli(results, &w.inputs(), who, &args)
}

const CYL: &str = "eval-scalar --char ch-a --element cyl-1 --property cylinder.length --unit mm";
const CONE: &str = "eval-scalar --char ch-b --element cone-1 --property half_angle --unit deg";
const MAX: &str = "eval-minmax --char ch-c --values devs-1000 --stat max --unit um";
const RANGE: &str = "eval-minmax --char ch-d --values devs-1000 --stat range --unit in";

/// Every field the result schema requires is present and no other is.
fn assert_matches_schema(ev: &Evaluated, schema: &CValue) {
    let value = ev.to_value();
    let keys: Vec<&String> = obj(&value).keys().collect();
    let declared: Vec<&String> = obj(&obj(schema)["properties"]).keys().collect();
    assert_eq!(keys, declared);
    let required: Vec<&str> = arr(&obj(schema)["required"]).iter().map(st).collect();
    assert_eq!(keys, required);
}

#[test]
fn ac1_scalar_values_in_si_and_the_authored_unit() {
    let w = fixture_world(&["ch-a", "ch-b"]);
    let results = ResultStore::new();
    let ev = cli(&w, &results, H, CYL).unwrap();
    let mcp = invoke_mcp(
        &results,
        &w.inputs(),
        H,
        EVAL_SCALAR_MCP,
        br#"{"authored_unit":"mm","char":"ch-a","element":"cyl-1","property":"length","run":"run-1"}"#,
    )
    .unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());
    let v = ev.to_value();
    let o = obj(&v);
    for (key, want) in [
        ("schema", RESULT_SCHEMA),
        ("command", EVAL_SCALAR_COMMAND),
        ("unit", "si:m"),
        ("authored_unit", "mm"),
        ("element", "cyl-1"),
        ("property", "cylinder.length"),
        ("evaluation_basis", "FEATURES"),
        ("source_digest", source("cyl").as_str()),
        ("input_digest", w.store.element("cyl-1").unwrap().digest.as_str()),
    ] {
        assert_eq!(st(&o[key]), want, "{key}");
    }
    assert_eq!(o["values"], CValue::Null);
    assert!((unhex(&o["value_si"]) - 0.04).abs() <= TOL);
    assert!((unhex(&o["authored_value"]) - 40.0).abs() <= 1e-9);
    assert_matches_schema(&ev, &scalar_command_def().unwrap().result_schema);

    let v = cli(&w, &results, H, CONE).unwrap().to_value();
    let o = obj(&v);
    assert_eq!((st(&o["unit"]), st(&o["quantity_kind"])), ("si:rad", "angle"));
    assert!((unhex(&o["value_si"]) - 0.2617993877991494).abs() <= TOL);
    assert!((unhex(&o["authored_value"]) - 15.0).abs() <= 1e-12);
}

#[test]
fn ac4_minmax_value_indices_and_basis() {
    let w = fixture_world(&["ch-c", "ch-d"]);
    let results = ResultStore::new();
    let ev = cli(&w, &results, H, MAX).unwrap();
    let mcp = invoke_mcp(
        &results,
        &w.inputs(),
        H,
        EVAL_MINMAX_MCP,
        br#"{"authored_unit":"um","char":"ch-c","run":"run-1","statistic":"max","values":"devs-1000"}"#,
    )
    .unwrap();
    assert_eq!(ev.to_canonical_bytes().unwrap(), mcp.to_canonical_bytes().unwrap());
    let v = ev.to_value();
    let o = obj(&v);
    assert_eq!(st(&o["command"]), EVAL_MINMAX_COMMAND);
    assert_eq!((st(&o["values"]), st(&o["evaluation_basis"])), ("devs-1000", "POINTS"));
    assert!((unhex(&o["value_si"]) - 0.0005).abs() <= TOL);
    assert!((unhex(&o["authored_value"]) - 500.0).abs() <= 1e-9);
    assert_eq!(num(&obj(&o["attained_at"])["index"]), 173.0);
    let m = obj(&o["minmax"]);
    assert_eq!((num(&m["min_index"]), num(&m["max_index"])), (519.0, 173.0));
    assert_matches_schema(&ev, &minmax_command_def().unwrap().result_schema);

    let v = cli(&w, &results, H, RANGE).unwrap().to_value();
    let o = obj(&v);
    assert!((unhex(&o["value_si"]) - 0.001).abs() <= TOL);
    let at = obj(&o["attained_at"]);
    assert_eq!((num(&at["min_index"]), num(&at["max_index"])), (519.0, 173.0));
}

fn event_of(ev: &Evaluated) -> CValue {
    fid_canon::parse(&ev.event().unwrap().to_canonical_bytes().unwrap()).unwrap()
}

/// Command line, then the value, unit, basis, measurand and algorithm of its record, and the names
/// of its input and of that input's source.
type Expected<'a> = (&'a str, f64, &'a str, EvaluationBasis, &'a str, &'a str, &'a str, &'a str);

/// What is committed, not only what is printed: value, unit, basis, measurand, algorithm and
/// inputs of the record, and the same values in the event.
#[test]
fn the_record_and_the_event_hold_what_was_evaluated() {
    let mut w = fixture_world(&["ch-a", "ch-b", "ch-c", "ch-d"]);
    w.store
        .insert_value_set(
            "by-feature",
            QuantityKind::Angle,
            EvaluationBasis::Features,
            source("fits"),
            vec![0.02, -0.01, 0.03],
        )
        .unwrap();
    let min = "eval-minmax --char ch-a --values by-feature --stat min --unit deg";
    let rows: [Expected; 5] = [
        (
            CYL,
            0.04,
            "si:m",
            EvaluationBasis::Features,
            "scalar(cyl-1.cylinder.length)",
            "gdt.dim.scalar@1.0.0",
            "cyl-1",
            "cyl",
        ),
        (
            CONE,
            0.2617993877991494,
            "si:rad",
            EvaluationBasis::Features,
            "scalar(cone-1.cone.half_angle)",
            "gdt.dim.scalar@1.0.0",
            "cone-1",
            "cone",
        ),
        (
            MAX,
            0.0005,
            "si:m",
            EvaluationBasis::Points,
            "minmax(devs-1000, max)",
            "gdt.dim.minmax@1.0.0",
            "devs-1000",
            "devs",
        ),
        (
            RANGE,
            0.001,
            "si:m",
            EvaluationBasis::Points,
            "minmax(devs-1000, range)",
            "gdt.dim.minmax@1.0.0",
            "devs-1000",
            "devs",
        ),
        (
            min,
            -0.01,
            "si:rad",
            EvaluationBasis::Features,
            "minmax(by-feature, min)",
            "gdt.dim.minmax@1.0.0",
            "by-feature",
            "fits",
        ),
    ];
    for (line, value, unit, basis, measurand, algorithm, input, src) in rows {
        let ev = cli(&w, &ResultStore::new(), H, line).unwrap();
        let record = ev.record(source("entry")).unwrap();
        let got: Quantity = record.value();
        assert!((got.value() - value).abs() <= TOL, "{line}");
        assert_eq!((got.unit(), record.evaluation_basis()), (unit, basis), "{line}");
        assert_eq!((record.measurand().as_str(), record.algorithm().as_str()), (measurand, algorithm));
        let digest = w.store.element(input).map(|e| e.digest).or(w.store.value_set(input).map(|s| s.digest)).unwrap();
        let mut inputs = [digest, source(src)];
        inputs.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        assert_eq!(record.input_digests(), inputs, "{line}");

        let event = event_of(&ev);
        let e = obj(&event);
        assert_eq!(unhex(&e["value_si"]).to_bits(), got.value().to_bits());
        assert_eq!(st(&e["evaluation_basis"]), basis.wire());
        assert_eq!((st(&e["input_digest"]), st(&e["source_digest"])), (digest.as_str(), source(src).as_str()));
        assert_eq!(unhex(&e["authored_value"]).to_bits(), unhex(&obj(&ev.to_value())["authored_value"]).to_bits());
        // The event and the record name the same chain, and the record its journal entry.
        let chain = obj(&e["chain"]);
        assert_eq!(st(&chain["chain_digest"]), record.operator_chain_digest().unwrap().as_str());
        assert_eq!(st(&chain["dmt_digest"]), record.dmt_digest().unwrap().as_str());
        assert_ne!(record.operator_chain_digest(), record.dmt_digest());
        assert_eq!(st(&e["interpretation"]), record.interpretation().as_str());
        assert_eq!(record.journal_entry(), source("entry"));
    }

    // The min/max block of the result and of the event.
    let ev = cli(&w, &ResultStore::new(), H, min).unwrap();
    let (value, event) = (ev.to_value(), event_of(&ev));
    let o = obj(&value);
    assert_eq!(num(&obj(&o["attained_at"])["index"]), 1.0);
    for m in [obj(&o["minmax"]), obj(&event)] {
        assert_eq!((num(&m["min_index"]), num(&m["max_index"])), (1.0, 2.0));
        assert_eq!((unhex(&m["min_si"]), unhex(&m["max_si"]), unhex(&m["range_si"])), (-0.01, 0.03, 0.04));
        assert_eq!(st(&m["statistic"]), "min");
    }

    // Any value, and the quantity kind, change the digest of a set.
    let mut insert = |kind, values: &[f64]| {
        w.store.insert_value_set("s", kind, EvaluationBasis::Points, source("s"), values.to_vec()).unwrap()
    };
    let base = insert(QuantityKind::Length, &[0.1, 0.2]);
    for (kind, values) in [(QuantityKind::Angle, [0.1, 0.2]), (QuantityKind::Length, [0.1, 0.3])] {
        assert_ne!(insert(kind, &values), base);
    }

    // So do its name, and the name and the values of an element.
    let values = vec![0.1, 0.2];
    let other =
        w.store.insert_value_set("t", QuantityKind::Length, EvaluationBasis::Points, source("s"), values).unwrap();
    assert_ne!(other, base);
    let mut element = |id: &str, length| {
        w.store.insert_element(id, ScalarElement::Line { length }, source("s")).unwrap();
        w.store.element(id).unwrap().digest
    };
    let base = element("l", 0.1);
    assert_ne!(element("l", 0.2), base);
    assert_ne!(element("k", 0.1), base);
}

/// AC-9: the chain must end in the evaluation the check runs, without parameters and with no
/// other evaluation in it; otherwise the record would name a chain that was not run.
#[test]
fn ac9_a_chain_that_is_not_run_is_refused() {
    let evaluation = |alg: &str, kind: &str, params: &str| {
        fid_canon::parse(format!(r#"{{"alg":"{alg}","kind":"{kind}","params":{params}}}"#).as_bytes()).unwrap()
    };
    let ours = "gdt.dim.minmax@1.0.0";
    let trimmed = "gdt.dim.minmax_trimmed@2.0.0";
    let run = |edit: &dyn Fn(&mut Vec<CValue>)| {
        let mut w = fixture_world(&["ch-c"]);
        let mut doc = w.table.to_cvalue();
        let CValue::Obj(o) = &mut doc else { panic!() };
        let Some(CValue::Arr(rows)) = o.get_mut("rows") else { panic!() };
        for row in rows {
            let CValue::Obj(row) = row else { panic!() };
            if st(&row["characteristic"]) == "minmax" {
                let Some(CValue::Arr(variants)) = row.get_mut("variants") else { panic!() };
                let CValue::Obj(variant) = &mut variants[0] else { panic!() };
                let Some(CValue::Arr(steps)) = variant.get_mut("steps") else { panic!() };
                edit(steps);
            }
        }
        w.table = DmtTable::from_value(&doc).unwrap();
        cli(&w, &ResultStore::new(), H, MAX).map(|_| ()).map_err(|e| e.to_string())
    };
    assert_eq!(run(&|_| ()), Ok(()));
    let refused = |alg: &str| Err(format!("unsupported_step{{{alg}}}"));
    for (alg, kind, params, named) in [
        (trimmed, "evaluation", "{}", trimmed),
        ("gdt.dim.minmax@1.0.1", "evaluation", "{}", "gdt.dim.minmax@1.0.1"),
        (trimmed, "reduction", "{}", trimmed),
        (ours, "reduction", "{}", ours),
        (ours, "evaluation", r#"{"trimmed":true}"#, ours),
        (ours, "evaluation", r#"{"trim_fraction":"0x3fa999999999999a"}"#, ours),
    ] {
        let step = evaluation(alg, kind, params);
        assert_eq!(run(&|s| *s.last_mut().unwrap() = step.clone()), refused(named), "{alg} {kind} {params}");
    }
    // No evaluation, two, another one first, and a step after it.
    assert_eq!(run(&|s| drop(s.pop())), refused("syn.extract.all_points@0.1.0"));
    assert_eq!(run(&|s| s.push(evaluation(ours, "evaluation", "{}"))), refused(ours));
    assert_eq!(run(&|s| s.insert(0, evaluation(trimmed, "evaluation", "{}"))), refused(trimmed));
    assert_eq!(run(&|s| s.push(evaluation(trimmed, "reduction", "{}"))), refused(trimmed));
    // What happened before the evaluation belongs to the source of the values.
    assert_eq!(run(&|s| s.insert(2, evaluation("syn.filter.gaussian@0.1.0", "filtration", "{}"))), Ok(()));
}

/// The parser takes only the bytes the event is written with.
#[test]
fn an_event_with_an_extra_field_is_malformed() {
    let w = fixture_world(&["ch-a"]);
    let ev = cli(&w, &ResultStore::new(), H, CYL).unwrap();
    let bytes = ev.event().unwrap().to_canonical_bytes().unwrap();
    assert_eq!(&ScalarEvent::from_canonical_bytes(&bytes).unwrap(), ev.event().unwrap());
    let extra = String::from_utf8(bytes).unwrap().replacen('{', r#"{"a":1,"#, 1);
    assert_eq!(ScalarEvent::from_canonical_bytes(extra.as_bytes()).unwrap_err().code(), "bad_params");
}

/// AC-8: the basis and source of a set are recorded, and change its digest.
#[test]
fn ac8_the_set_s_basis_and_source_are_recorded() {
    let mut w = World::new(&["ch-c"]);
    let mut digests = Vec::new();
    for (basis, src) in
        [(EvaluationBasis::Points, "a"), (EvaluationBasis::Features, "a"), (EvaluationBasis::Features, "b")]
    {
        digests.push(
            w.store
                .insert_value_set("devs-1000", QuantityKind::Length, basis, source(src), vec![0.001, 0.002])
                .unwrap(),
        );
    }
    digests.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    digests.dedup();
    assert_eq!(digests.len(), 3);
    let ev = cli(&w, &ResultStore::new(), H, MAX).unwrap();
    assert_eq!(ev.basis, EvaluationBasis::Features);
    assert_eq!(st(&obj(&ev.to_value())["source_digest"]), source("b").as_str());
    let e = w
        .store
        .insert_value_set("x", QuantityKind::Length, EvaluationBasis::ResultsOnly, source("a"), vec![1.0])
        .unwrap_err();
    assert_eq!(e.to_string(), "bad_params{bad_basis}");
    let a = w.store.insert_element("l", ScalarElement::Line { length: 1.0 }, source("a")).unwrap();
    assert_ne!(a, w.store.insert_element("l", ScalarElement::Line { length: 1.0 }, source("b")).unwrap());
    assert_ne!(a, w.store.insert_element("l", ScalarElement::Cylinder { length: 1.0 }, source("a")).unwrap());
}

/// Journals the commands, then replays them against `world`.
fn replay_into(world: &World, journal: &[(Digest, Principal, Vec<u8>)]) -> (ReplayOutcome, usize) {
    let reg_store = RegisterStore::new();
    let regs_data = Regs::new();
    let sources = regs_data.sources();
    let regs = ReplayRegisters { store: &reg_store, sources: &sources };
    let entries: Vec<(Digest, Principal, &[u8])> = journal.iter().map(|(d, p, b)| (*d, *p, b.as_slice())).collect();
    let rep = replay(&world.inputs(), &regs, &entries);
    (rep.outcome, rep.steps)
}

#[test]
fn ac6_exact_replay_and_divergence() {
    let mut w = fixture_world(&["ch-a", "ch-b", "ch-c", "ch-d"]);
    let mut results = ResultStore::new();
    let mut journal = Vec::new();
    for line in [CYL, CONE, MAX, RANGE] {
        assert!(cli(&w, &results, H, &format!("{line} --dry-run")).unwrap().event().is_none());
        let ev = cli(&w, &results, H, line).unwrap();
        let bytes = ev.event().unwrap().to_canonical_bytes().unwrap();
        let hash = entry_digest("entry", &bytes);
        commit(&mut results, H, &ev, hash).unwrap();
        journal.push((hash, H, bytes));
        assert_eq!(cli(&w, &results, H, line).unwrap_err().code(), "duplicate_result");
        // A result of a stage is in the way too.
        let staged = staged::with_a_stage(&ev.record(hash).unwrap(), &w.dprof, &w.register);
        assert_eq!(cli(&w, &staged, H, &format!("{line} --dry-run")).unwrap_err().code(), "duplicate_result");
    }
    assert_eq!(replay_into(&w, &journal), (ReplayOutcome::Identical, 4));

    // A variant the caller named is in the event and replays; a null one is not a name.
    let named = cli(&w, &ResultStore::new(), H, &format!("{MAX} --variant total_order_scan")).unwrap();
    assert_eq!(st(&obj(&event_of(&named))["variant"]), "total_order_scan");
    let bytes = named.event().unwrap().to_canonical_bytes().unwrap();
    assert_eq!(replay_into(&w, &[(entry_digest("entry", &bytes), H, bytes)]), (ReplayOutcome::Identical, 1));
    let null =
        br#"{"authored_unit":"um","char":"ch-c","run":"run-1","statistic":"max","values":"devs-1000","variant":null}"#;
    let e = invoke_mcp(&ResultStore::new(), &w.inputs(), H, EVAL_MINMAX_MCP, null).unwrap_err();
    assert_eq!(e.code(), "bad_params");

    // The same value from another source is another input.
    w.store.insert_element("cone-1", w.store.element("cone-1").unwrap().element, source("other")).unwrap();
    assert_eq!(replay_into(&w, &journal), (ReplayOutcome::Divergent, 1));

    let text = String::from_utf8(journal[0].2.clone()).unwrap();
    let altered = text.replace("\"authored_unit\":\"mm\"", "\"authored_unit\":\"um\"");
    assert_ne!(text, altered);
    let one = [(journal[0].0, H, altered.into_bytes())];
    assert_eq!(replay_into(&w, &one), (ReplayOutcome::Divergent, 0));
}

/// An agent's result is one of the common state (D-105), keeps its author and replays as the agent's.
#[test]
fn agent_results_keep_their_author() {
    let w = fixture_world(&["ch-a"]);
    let ev = cli(&w, &ResultStore::new(), Principal::Agent, CYL).unwrap();
    assert_eq!(st(&obj(&ev.to_value())["branch"]), "working");
    let bytes = ev.event().unwrap().to_canonical_bytes().unwrap();
    let hash = entry_digest("entry", &bytes);
    assert!(commit(&mut ResultStore::new(), H, &ev, hash).is_err());
    assert_eq!(replay_into(&w, &[(hash, Principal::Agent, bytes.clone())]), (ReplayOutcome::Identical, 1));
    assert_eq!(replay_into(&w, &[(hash, H, bytes)]), (ReplayOutcome::Divergent, 0));
}

#[test]
fn ac2_ac3_ac5_errors() {
    let mut w = fixture_world(&["ch-a", "ch-b", "ch-c"]);
    for (id, values) in [("empty", vec![]), ("has-nan", vec![0.001, f64::NAN]), ("has-inf", vec![f64::INFINITY])] {
        w.store.insert_value_set(id, QuantityKind::Length, EvaluationBasis::Points, source(id), values).unwrap();
    }
    let e = w.store.insert_element("bad", ScalarElement::Line { length: -1.0 }, source("bad")).unwrap_err();
    assert_eq!(e.code(), "invalid_element");
    let results = ResultStore::new();
    for (line, code) in [
        ("eval-scalar --char ch-a --element cyl-1 --property cylinder.colour --unit mm", "unknown_property"),
        ("eval-scalar --char ch-a --element cyl-1 --property cylinder.diameter --unit mm", "unknown_property"),
        ("eval-scalar --char ch-b --element cone-1 --property cone.half_angle --unit mm", "quantity_kind_mismatch"),
        ("eval-scalar --char ch-a --element cyl-1 --property length --unit furlong", "unknown_unit"),
        ("eval-scalar --char ch-a --element cyl-1 --property length --unit si:m", "unknown_unit"),
        ("eval-scalar --char ch-a --element cyl-1 --property length", "bad_params"),
        ("eval-scalar --char ch-a --element cyl-2 --property length --unit mm", "element_missing"),
        ("eval-minmax --char ch-c --values devs-1000 --stat max --unit deg", "quantity_kind_mismatch"),
        ("eval-minmax --char ch-c --values devs-1000 --stat max", "bad_params"),
        ("eval-minmax --char ch-c --values devs-1000 --unit mm", "bad_params"),
        ("eval-minmax --char ch-c --values empty --stat max --unit mm", "empty_value_set"),
        ("eval-minmax --char ch-c --values has-nan --stat max --unit mm", "nan_value"),
        ("eval-minmax --char ch-c --values has-inf --stat max --unit mm", "non_finite"),
        ("eval-minmax --char ch-c --values nothing --stat max --unit mm", "value_set_missing"),
    ] {
        assert_eq!(cli(&w, &results, H, line).unwrap_err().code(), code, "{line}");
    }
}
