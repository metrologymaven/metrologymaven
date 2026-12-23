//! Spec nodes GDT.LOC.ORIENT.CMDS (AC-1 to AC-5) and GDT.LOC.POS.CMD (AC-1, AC-4 and AC-5) through
//! the command layer, on the fixtures of `fixtures/gdt/loc/make_value_fixtures.py`, which shares no
//! code with the evaluators. The rows of the operator table are synthetic.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gdt::chars::dprof::{DprofState, KeyVocabulary};
use fid_gdt::chars::interp::{RegisterSources, RegisterStore, RegisterView};
use fid_gdt::chars::model::Characteristic;
use fid_gdt::chars::record::ResultStore;
use fid_gdt::chars::spec::{load_project, SpecState};
use fid_gdt::dim::linear::LinearStore;
use fid_gdt::dmt_flow::roster::Roster;
use fid_gdt::dmt_flow::status::{CoiInputs, JournalExtract, Published, JOURNAL_SCHEMA};
use fid_gdt::drf::build::{BuildInputs, FeaturePoints, ReplayRegisters};
use fid_gdt::drf::datum::{DatumModel, DefineRequest, LabelPattern};
use fid_gdt::loc::{command_defs, commit, invoke_mcp, replay, EvalError, EvalInputs, Evaluated};
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::path::Path;

const H: Principal = Principal::Human;
type V3 = [f64; 3];

fn read(sub: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt").join(sub)).unwrap()
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("no object with {k}") };
    o.get(k).unwrap_or_else(|| panic!("no {k} in {o:?}"))
}

fn items(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!() };
    a
}

fn text(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!() };
    s
}

fn bits(v: &CValue) -> f64 {
    f64::from_bits(u64::from_str_radix(text(v).strip_prefix("0x").unwrap(), 16).unwrap())
}

fn vec3(v: &CValue) -> V3 {
    let a = items(v);
    [bits(&a[0]), bits(&a[1]), bits(&a[2])]
}

fn case(fixture: &str, name: &str) -> CValue {
    let doc = fid_canon::parse(&read(&format!("loc/{fixture}.json"))).unwrap();
    items(get(&doc, "cases")).iter().find(|c| text(get(c, "name")) == name).unwrap().clone()
}

/// A synthetic row like that of the frame.
fn row(characteristic: &str, modifiers: &str, steps: &str) -> CValue {
    let frame = fid_canon::parse(&read("drf/measured/frame_table_minimax.json")).unwrap();
    let CValue::Obj(mut o) = items(get(&frame, "rows"))[0].clone() else { panic!() };
    let mut set = |k: &str, v: &str| o.insert(k.to_owned(), fid_canon::parse(v.as_bytes()).unwrap());
    let key = if modifiers.is_empty() { "none" } else { modifiers };
    set("key", &format!(r#""dmt:asme/{characteristic}/{key}@1""#));
    set("characteristic", &format!(r#""{characteristic}""#));
    set("modifiers", &if modifiers.is_empty() { "[]".to_owned() } else { format!(r#"["{modifiers}"]"#) });
    set("default_variant", r#""default""#);
    set("variants", &format!(r#"[{{"variant":"default","steps":[{steps}]}}]"#));
    set("ors_cases", "[]");
    set("notes", r#""Synthetic row; not an interpretation of any standard.""#);
    CValue::Obj(o)
}

const SURFACE: &str = r#"{"alg":"gdt.loc.orient@1.0.0","kind":"evaluation","params":{"free_rotation":"optimize"}}"#;
const AXIS: &str = r#"{"alg":"fit.cylinder.ls@1.0.0","kind":"association","params":{}},
    {"alg":"gps.derive.axis@1.0.0","kind":"reduction","params":{}},"#;
const AT_MMC: &str = r#""params":{"actual_size_def":"about_the_axis_smaller_bonus"}}"#;

fn table() -> DmtTable {
    let mut base = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let frame = fid_canon::parse(&read("drf/measured/frame_table_minimax.json")).unwrap();
    let CValue::Obj(o) = &mut base else { panic!() };
    let Some(CValue::Arr(rows)) = o.get_mut("rows") else { panic!() };
    let ours = ["parallelism", "perpendicularity", "angularity", "position"];
    rows.retain(|r| !ours.contains(&text(get(r, "characteristic"))));
    rows.push(items(get(&frame, "rows"))[0].clone());
    for c in ["parallelism", "angularity"] {
        rows.push(row(c, "", SURFACE));
    }
    let orient = format!(r#"{AXIS}{{"alg":"gdt.loc.orient@1.0.0","kind":"evaluation",{AT_MMC}"#);
    rows.push(row("perpendicularity", "mmc", &orient));
    rows.push(row(
        "position",
        "",
        &format!(r#"{AXIS}{{"alg":"gdt.loc.position@1.0.0","kind":"evaluation","params":{{}}}}"#),
    ));
    DmtTable::from_value(&base).unwrap()
}

struct World {
    spec: SpecState,
    dprof: DprofState,
    table: DmtTable,
    datums: DatumModel,
    points: FeaturePoints,
    register: RegisterView,
    store: LinearStore,
    char: Characteristic,
    size: Option<Characteristic>,
}

/// The datums A, B and C are the coordinate planes z = 0, y = 0 and x = 0 of a part whose material
/// is below them, so that the axes of the frame are those of the coordinates.
fn world(char: &str, points: Vec<V3>) -> World {
    let vocabulary = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
    let vocabulary = KeyVocabulary::new(items(get(&vocabulary, "keys")).iter().map(text)).unwrap();
    let (mut spec, mut dprof) = load_project(&read("spec/plan_asme.fidproj"), &vocabulary).unwrap();
    spec.create_characteristic(&mut dprof, H, "plan-1", "loc-1", false).unwrap();
    let mut datums = DatumModel::new("plan-1").unwrap();
    let mut features = FeaturePoints::new();
    for (k, label) in [(2, "A"), (1, "B"), (0, "C")] {
        let (face, feature) = (format!("face:{label}"), format!("f{label}"));
        datums.ensure_feature(&feature, "plane", &[&face]).unwrap();
        let req = DefineRequest {
            label,
            feature: &feature,
            faces: &[&face],
            feature_type: "plane",
            targets: &[],
            replace: false,
            side: None,
        };
        datums.define_datum(H, &LabelPattern::parse("[A-Z]{1,3}").unwrap(), &req, false).unwrap();
        let mut xyz = Vec::new();
        for (u, v) in [(0.0, 0.0), (0.05, 0.0), (0.0, 0.05), (0.05, 0.05)] {
            let p = [[0.0, u, v], [u, 0.0, v], [u, v, 0.0]][k];
            xyz.extend(p);
        }
        let mut normal = [0.0; 3];
        normal[k] = 1.0;
        features.insert(&feature, xyz, normal).unwrap();
    }
    let mut store = LinearStore::new();
    store.insert_point_set("feature", points).unwrap();
    let journal = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
    let register = RegisterView::none(&JournalExtract::load(journal.as_bytes()).unwrap());
    let char = characteristic(char);
    World { spec, dprof, table: table(), datums, points: features, register, store, char, size: None }
}

fn characteristic(json: &str) -> Characteristic {
    use fid_gdt::chars::model::Wire;
    Characteristic::from_value(&fid_canon::parse(json.as_bytes()).unwrap()).unwrap()
}

fn geometric(kind: &str, zone: &str, datums: &str, material: &str) -> String {
    let ranks = ["PRIMARY", "SECONDARY", "TERTIARY"];
    let datums: Vec<String> = datums
        .chars()
        .zip(ranks)
        .map(|(l, r)| {
            let of = format!(r#"{{"datum":{{"component":"ACTUAL","label":"{l}","material":"NONE"}}}}"#);
            format!(r#"{{"datum":{of},"precedence":{{"known":"{r}"}}}}"#)
        })
        .collect();
    let datums = datums.join(",");
    format!(
        r#"{{"definition":{{}},"fcf":{{"segments":[{{"datums":[{datums}],"material":{material},"tolerance":{{"text":"0.05","unit":"mm"}},
        "zone_shape":{{"{zone}":{{}}}}}}],"symbol":"{kind}"}},"id":"loc-1","kind":{{"qif":"{kind}"}}}}"#
    )
}

impl World {
    fn inputs(&self) -> EvalInputs<'_> {
        let frame = BuildInputs {
            spec: &self.spec,
            dprof: &self.dprof,
            table: Some(&self.table),
            datums: &self.datums,
            points: &self.points,
            register: &self.register,
        };
        EvalInputs { frame, characteristic: &self.char, size: self.size.as_ref(), store: &self.store }
    }

    fn run(&self, check: &str, more: &str) -> Result<Evaluated, EvalError> {
        let raw = format!(r#"{{"char":"loc-1","points":"feature","run":"run-1"{more}}}"#);
        invoke_mcp(&ResultStore::new(), &self.inputs(), H, &format!("check_eval_{check}"), raw.as_bytes())
    }

    fn replayed(&self, event: &[u8]) -> ReplayOutcome {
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
        let registers = RegisterStore::new();
        let regs = ReplayRegisters { store: &registers, sources: &sources };
        replay(&self.inputs(), &regs, &[(Digest::from_bytes(fid_canon::digest_bytes(event).0), H, event)]).outcome
    }
}

fn tilted() -> (Vec<V3>, f64) {
    let c = case("orient_plane_tilted", "identity");
    (items(get(&c, "points")).iter().map(vec3).collect(), bits(get(&c, "value_m")))
}

/// Points of a cylinder of diameter 10.020 mm about `z` through (x, y), at both ends of the axis.
fn hole(x: f64, y: f64, z: [f64; 2]) -> Vec<V3> {
    let ring = [(5.01, 0.0), (-5.01, 0.0), (0.0, 5.01), (0.0, -5.01), (3.006, 4.008), (-3.006, -4.008)];
    z.iter().flat_map(|z| ring.map(|(u, v)| [x + u * 1e-3, y + v * 1e-3, *z])).collect()
}

/// AC-1, AC-2 and AC-5 of GDT.LOC.ORIENT.CMDS.
#[test]
fn parallelism_is_angularity_at_0_degrees() {
    let (points, want) = tilted();
    let w = world(&geometric("Parallelism", "planar", "A", r#""NONE""#), points.clone());
    let done = w.run("parallelism", "").unwrap();
    let value = done.to_value();
    let got = bits(get(&value, "value_si"));
    assert!((got - want).abs() <= 1e-12 && (got - 0.05 * 2e-4_f64.sin()).abs() <= 1e-12, "{got:e}");
    let mobility = get(&value, "datum_mobility");
    assert_eq!(get(mobility, "within_envelope"), &CValue::Bool(true));
    assert_eq!(get(mobility, "envelope_ref"), get(mobility, "drf_ref"));

    let event = done.event().unwrap().unwrap();
    assert_eq!(w.replayed(&event), ReplayOutcome::Identical);
    let mut results = ResultStore::new();
    commit(&mut results, H, &done, Digest::from_bytes(fid_canon::digest_bytes(&event).0)).unwrap();
    // Another value in the event, and points that changed since, are found.
    let forged = String::from_utf8(event.clone()).unwrap().replace(text(get(&value, "value_si")), "0x3ff0000000000000");
    assert_eq!(w.replayed(forged.as_bytes()), ReplayOutcome::Divergent);
    let mut moved = points.clone();
    moved[0][2] += 1e-9;
    let other = world(&geometric("Parallelism", "planar", "A", r#""NONE""#), moved);
    assert_eq!(other.replayed(&event), ReplayOutcome::Divergent);

    let w = world(&geometric("Angularity", "planar", "A", r#""NONE""#), points);
    let angular = w.run("angularity", r#","basic_angle":{"deg":0}"#).unwrap().to_value();
    assert_eq!(get(&angular, "value_si"), get(&value, "value_si"));
    assert_eq!(w.run("angularity", "").unwrap_err().code(), "bad_params");
    // A dry run writes nothing.
    let dry = w.run("angularity", r#","basic_angle":{"deg":0},"dry_run":true"#).unwrap();
    assert_eq!(dry.event(), Ok(None));
}

/// AC-3 of GDT.LOC.ORIENT.CMDS, with the bonus of a hole 0.020 mm above its smallest size.
#[test]
fn the_bonus_of_an_orientation_stands_apart() {
    let mmc = r#""MAXIMUM","size_characteristic":"size-1""#;
    let mut w = world(&geometric("Perpendicularity", "diametrical", "A", mmc), hole(0.03, 0.02, [0.0, 0.02]));
    w.size = Some(characteristic(
        r#"{"definition":{},"dimension":{"limits":{"linear":{"as_limits":true,"max":{"text":"10.1","unit":"mm"},
        "min":{"text":"10","unit":"mm"}}}},"id":"size-1","kind":{"qif":"Diameter"}}"#,
    ));
    let value = w.run("perpendicularity", r#","side":"internal""#).unwrap().to_value();
    let loc = get(&value, "loc");
    for (k, want) in
        [("stated_m", 5e-5), ("bonus_m", 2e-5), ("actual_size_m", 0.01002), ("virtual_condition_m", 0.00995)]
    {
        assert!((bits(get(loc, k)) - want).abs() <= 1e-12, "{k}");
    }
    assert!(bits(get(&value, "value_si")) <= 1e-12);
    // Without the side, and for a plain tolerance with one, there is no value.
    assert_eq!(w.run("perpendicularity", "").unwrap_err().code(), "bad_params");
}

/// AC-4 of both nodes, and what else is refused before anything is recorded.
#[test]
fn what_is_missing_is_named() {
    let (points, _) = tilted();
    let w = world(&geometric("Parallelism", "planar", "D", r#""NONE""#), points.clone());
    assert_eq!(w.run("parallelism", "").unwrap_err().code(), "datum_undefined");
    let w = world(&geometric("Parallelism", "planar", "A", r#""NONE""#), points.clone());
    assert_eq!(w.run("perpendicularity", "").unwrap_err().code(), "bad_params");
    assert_eq!(w.run("parallelism", r#","side":"internal""#).unwrap_err().code(), "bad_params");
    assert_eq!(w.run("parallelism", r#","angle":1"#).unwrap_err().code(), "bad_params");
    let w = world(&geometric("Parallelism", "diametrical", "A", r#""NONE""#), points);
    assert_eq!(w.run("parallelism", "").unwrap_err().code(), "zone_shape_mismatch");

    let place = r#","true_position":{"mm":[30,20,0]}"#;
    let position = geometric("Position", "diametrical", "ABC", r#""NONE""#);
    let mut w = world(&position.replace("loc-1", "c-flat-1"), hole(0.03, 0.02, [0.0, 0.02]));
    let vocabulary = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
    let vocabulary = KeyVocabulary::new(items(get(&vocabulary, "keys")).iter().map(text)).unwrap();
    (w.spec, w.dprof) = load_project(&read("spec/no_spec.fidproj"), &vocabulary).unwrap();
    let raw = format!(r#"{{"char":"c-flat-1","points":"feature","run":"run-1"{place}}}"#);
    let e = invoke_mcp(&ResultStore::new(), &w.inputs(), H, "check_eval_position", raw.as_bytes()).unwrap_err();
    assert_eq!(e.code(), "governing_spec_missing");
}

/// AC-1 and AC-5 of GDT.LOC.POS.CMD.
#[test]
fn the_position_of_the_fixture() {
    let c = case("pos_hole_offset", "offset");
    let (axis, want) = (get(&c, "axis"), bits(get(&c, "value_m")));
    let (point, extent) = (vec3(get(axis, "point")), bits(get(axis, "extent")));
    let ends = [point[2] - extent / 2.0, point[2] + extent / 2.0];
    let w = world(&geometric("Position", "diametrical", "ABC", r#""NONE""#), hole(point[0], point[1], ends));
    let at = vec3(get(&c, "true_point")).map(|x| x * 1e3);
    // The profile of the synthetic plan names a variant that this row does not have.
    let place = format!(r#","true_position":{{"mm":[{},{},{}]}},"variant":"default""#, at[0], at[1], at[2]);
    let done = w.run("position", &place).unwrap();
    let value = done.to_value();
    assert!((bits(get(&value, "value_si")) - want).abs() <= 1e-12);
    assert!((want - 1e-4).abs() <= 1e-15);
    let deviation = vec3(get(get(&value, "loc"), "dev_drf"));
    for (got, want) in deviation.iter().zip(vec3(get(&c, "deviation"))) {
        assert!((got - want).abs() <= 1e-12, "{deviation:?}");
    }
    assert_eq!(get(get(&value, "datum_mobility"), "within_envelope"), &CValue::Bool(true));
    assert_eq!(w.replayed(&done.event().unwrap().unwrap()), ReplayOutcome::Identical);
}

/// Every check has its own definition, and each names its command.
#[test]
fn each_check_is_a_command() {
    let ids: Vec<String> = command_defs().unwrap().iter().map(|d| format!("{}@{}", d.id, d.major)).collect();
    assert_eq!(ids, fid_gdt::loc::COMMANDS);
}
