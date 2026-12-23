//! Spec node UNC.MODEL.CONTRIB.THERM on the contributor side: the shipped data files
//! `uc:thermal@1.0.0` and `uc:thermal-no-scale@1.0.0`, AC-3 on the expanded sub-graph, AC-4
//! (`out_of_range` for a part at 320 K), REQ-003 (an instrument without a scale), the accepted
//! sources, and `expand`'s refusal of a spread nobody gave. AC-1, AC-2 and the operator's
//! rules are tested in `fid-kunc` (`tests/contrib_thermal.rs`).
//!
//! Expected digests come from the independent Python reference
//! `fixtures/unc/model/contrib/make_therm_cases.py`, never from this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;

use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::manifest::{AlgorithmEntry, KernelManifest, ManifestCore};
use fid_kci::{AlgorithmId, CardRegistry};
use fid_kunc::contrib::thermal::{length_deviation, ThermalParams, ThermalTangent, ALGORITHM_ID, INPUT_PORTS};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{
    Edge, Endpoint, InPort, InputSourceKind, ModelParts, OperatorNode, OutPort, SourceRef, UncertaintyModel,
};
use fid_kunc::prop::lpu::tan::{input_sources, TangentTable};
use fid_kunc::prop::lpu::{combine, LpuProfile};
use fid_unc::contrib::thermal::{
    expand_thermal, thermal, thermal_no_scale, ThermalInputs, UncertainBody, THERMAL_ID, THERMAL_NO_SCALE_ID,
};
use fid_unc::contrib::{
    expand, ContribError, ContributorLibrary, ContributorModel, ContributorParts, ParamInput, SubGraph,
};

const CONTRIB_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/contributors");
const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/contrib/therm_cases.json");
const TOY_MANIFEST: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/graph/store/toy_release_manifest.json");
const CARD: &str = include_str!("../../fid-kunc/cards/unc.contrib.thermal@1.0.0.toml");

const NO_SPREAD: &str = "every thermal input needs its own distribution";
const OFF_CENTRE: &str = "a thermal input's distribution must be centred on its value";
const K: UnitCode = UnitCode::Kelvin;
const PER_K: UnitCode = UnitCode::PerKelvin;

fn toy_manifest() -> KernelManifest {
    KernelManifest::parse_canonical(&fs::read(TOY_MANIFEST).unwrap()).unwrap()
}

/// The test-only toy manifest plus the thermal operator (and a `1.0.1` for the version
/// check), whose entries carry the digest of the real spec card. Not a release manifest.
fn manifest() -> KernelManifest {
    let toy = toy_manifest();
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let registry = CardRegistry::new(vec![fid_kci::parse_card(CARD).unwrap()]).unwrap();
    let card_digest = *registry.digest(&id).unwrap();
    let mut algorithms = toy.core().algorithms.clone();
    for v in [ALGORITHM_ID, "unc.contrib.thermal@1.0.1"] {
        algorithms.push(AlgorithmEntry {
            id: AlgorithmId::parse(v).unwrap(),
            card_digest,
            impl_digest: sha256_digest(b"test-only thermal implementation"),
        });
    }
    algorithms.sort_by(|a, b| a.id.cmp(&b.id));
    KernelManifest::new(ManifestCore { algorithms, ..toy.core().clone() }, toy.artifacts().to_vec()).unwrap()
}

fn src(kind: InputSourceKind, label: &[u8], author: &str) -> SourceRef {
    SourceRef { kind, digest: sha256_digest(label), author: author.to_owned() }
}

/// The sources the Python reference uses, for every parameter of both contributors.
fn all_sources() -> BTreeMap<String, SourceRef> {
    use InputSourceKind::{Certificate, Declared};
    [
        ("alpha_part", src(Declared, b"fixture data sheet", "Planner")),
        ("t_part", src(Certificate, b"fixture thermometer certificate", "Cal Lab")),
        ("alpha_scale", src(Certificate, b"fixture scale certificate", "Cal Lab")),
        ("t_scale", src(Certificate, b"fixture thermometer certificate", "Cal Lab")),
        ("length", src(Declared, b"fixture drawing", "Planner")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

fn sources(scale: bool) -> BTreeMap<String, SourceRef> {
    let mut s = all_sources();
    s.retain(|k, _| scale || !k.ends_with("_scale"));
    s
}

fn normal(mu: f64, sigma: f64, unit: UnitCode) -> Distribution {
    Distribution::normal(Quantity::new(mu, unit), Quantity::new(sigma, unit)).unwrap()
}

/// AC-3: 0.1 m, 11.5e-6 /K with u = 1e-6 /K, 295.15 K with u = 0.2 K, no scale.
fn ac3() -> ThermalInputs {
    let part = UncertainBody { alpha: normal(11.5e-6, 1e-6, PER_K), t: normal(295.15, 0.2, K) };
    ThermalInputs { length: 0.1, part, scale: None }
}

/// The same part read off a glass scale.
fn with_scale() -> ThermalInputs {
    let scale = UncertainBody { alpha: normal(8.0e-6, 0.5e-6, PER_K), t: normal(294.15, 0.1, K) };
    ThermalInputs { scale: Some(scale), ..ac3() }
}

/// The digest `key` of the fixture's `"expanded_sha256"` object.
fn expected_digest(key: &str) -> String {
    let text = fs::read_to_string(CASES).unwrap();
    let from = text.find("\"expanded_sha256\"").unwrap();
    let line = text[from..].lines().find(|l| l.trim_start().starts_with(&format!("\"{key}\""))).unwrap();
    line.split('"').nth(3).unwrap().to_owned()
}

/// The standard uncertainty the LPU engine (`UNC.PROP.LPU.COMB`) gives the sub-graph's
/// deviation: the estimates, the value of the operator at them, and the registered tangent.
fn combined(sub: &SubGraph) -> f64 {
    let mut table = TangentTable::new();
    table.register(Box::new(ThermalTangent::new().unwrap())).unwrap();
    let model = sub.model();
    let [op] = model.operators() else { panic!("one operator") };
    let [out] = model.outputs() else { panic!("one output") };
    let mean = |id: &str| {
        let i = model.inputs().iter().find(|i| i.id == id).unwrap();
        i.distribution.expectation().unwrap()
    };
    let x: Vec<f64> = input_sources(model, op).iter().map(|e| mean(&e.node)).collect();
    let deviation = length_deviation(&ThermalParams::from_json(&op.params).unwrap().with_inputs(&x).unwrap()).unwrap();
    // The value slots: the inputs in ID order, then the one output port of the operator.
    let mut values: Vec<f64> = model.inputs().iter().map(|i| mean(&i.id)).collect();
    values.push(deviation);
    let r = combine(sub.valid_model(), &values, &table, &[], &LpuProfile::DEFAULT).unwrap();
    let [y] = r.outputs.as_slice() else { panic!("one result") };
    assert_eq!((y.id.as_str(), y.y.to_bits()), (out.id.as_str(), deviation.to_bits()));
    y.u_c
}

fn expand_both(inputs: &ThermalInputs) -> Result<SubGraph, ContribError> {
    expand_thermal("temp1", inputs, &sources(inputs.scale.is_some()), &manifest())
}

/// The plain parameters of `inputs` for a direct `expand`.
fn plain(inputs: &ThermalInputs) -> BTreeMap<String, ParamInput> {
    let mut p = BTreeMap::from([("length".to_owned(), ParamInput::value(inputs.length))]);
    let bodies = [Some(inputs.part), inputs.scale];
    for ((name, _), d) in INPUT_PORTS.into_iter().zip(bodies.into_iter().flatten().flat_map(|b| [b.alpha, b.t])) {
        p.insert(name.to_owned(), ParamInput::with_distribution(d.expectation().unwrap(), d));
    }
    p
}

/// A copy of `c` with `edit` applied to its parts and its template parts.
fn variant(c: &ContributorModel, edit: impl FnOnce(&mut ContributorParts, &mut ModelParts)) -> ContributorModel {
    let mut tparts = c.template().parts().clone();
    let mut parts = ContributorParts {
        name: "thermal-variant".to_owned(),
        semver: "1.0.0".to_owned(),
        params: c.params().to_vec(),
        template: c.template().clone(),
        applicability: c.applicability().to_vec(),
        references: c.references().to_vec(),
    };
    edit(&mut parts, &mut tparts);
    parts.template = UncertaintyModel::new(tparts).unwrap();
    ContributorModel::new(parts).unwrap()
}

// ------------------------------------------------------------------ the shipped files

#[test]
fn shipped_contributors_declare_ranges_and_sources() {
    use InputSourceKind::{Certificate, Dcc, Declared, TypeADataset};
    let (full, part_only) = (thermal().unwrap(), thermal_no_scale().unwrap());
    assert_eq!((full.id(), part_only.id()), (THERMAL_ID, THERMAL_NO_SCALE_ID));
    assert_eq!(full.param_names(), ["alpha_part", "alpha_scale", "length", "t_part", "t_scale"]);
    assert_eq!(part_only.param_names(), ["alpha_part", "length", "t_part"]);
    for c in [&full, &part_only] {
        for p in c.params() {
            let (unit, min, max, kinds): (_, f64, f64, &[InputSourceKind]) = match p.name.as_str() {
                "length" => (UnitCode::Metre, 0.0, 10.0, &[Certificate, Dcc, Declared, TypeADataset]),
                "alpha_part" | "alpha_scale" => (PER_K, 0.0, 30e-6, &[Certificate, Declared]),
                _ => (K, 283.15, 303.15, &[Certificate, Dcc, TypeADataset]),
            };
            assert_eq!(p.unit, unit, "{}", p.name);
            assert_eq!((p.min.to_bits(), p.max.to_bits()), (min.to_bits(), max.to_bits()), "{}", p.name);
            let mut got = p.source_kinds.clone();
            let mut want = kinds.to_vec();
            got.sort();
            want.sort();
            assert_eq!(got, want, "{}", p.name);
        }
        assert_eq!(ContributorModel::parse(c.canonical_json()).unwrap(), *c);
    }
    let lib = ContributorLibrary::load_dir(std::path::Path::new(CONTRIB_DIR)).unwrap();
    assert_eq!(lib.get(THERMAL_ID), Some(&full));
    assert_eq!(lib.get(THERMAL_NO_SCALE_ID), Some(&part_only));
    let scale: Vec<&str> = lib.list(Some("scale")).iter().map(|c| c.id()).collect();
    assert_eq!(scale, [THERMAL_ID]);
}

// ------------------------------------------------------------------ AC-3, REQ-003, REQ-004

/// AC-3 and REQ-003: without a scale the sub-graph has the two part inputs only, and the
/// standard uncertainty of the deviation is sqrt((L a u_t)^2 + (L dt u_a)^2).
#[test]
fn ac3_without_a_scale() {
    let sub = expand_both(&ac3()).unwrap();
    assert_eq!(sub.contributor_id(), THERMAL_NO_SCALE_ID);
    assert_eq!(sub.digest().as_str(), expected_digest("no_scale"));
    let ids: Vec<&str> = sub.model().inputs().iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["temp1.alpha_part", "temp1.t_part"]);
    let want = ((0.1f64 * 11.5e-6 * 0.2).powi(2) + (0.1f64 * 2.0 * 1e-6).powi(2)).sqrt();
    let got = combined(&sub);
    assert!((got - want).abs() <= 1e-12 * want, "{got} {want}");
}

/// REQ-004 with a scale: all four terms in quadrature.
#[test]
fn four_terms_with_a_scale() {
    let sub = expand_both(&with_scale()).unwrap();
    assert_eq!(sub.contributor_id(), THERMAL_ID);
    assert_eq!(sub.digest().as_str(), expected_digest("scale"));
    assert_eq!(sub.model().inputs().len(), 4);
    // Every supplied source is attached: four to the input nodes, that of the length, which is
    // a parameter of the operator, beside the model.
    let mut attached = sub.parameter_sources().clone();
    assert_eq!(attached.keys().collect::<Vec<_>>(), ["length"]);
    for i in sub.model().inputs() {
        attached.insert(i.id.strip_prefix("temp1.").unwrap().to_owned(), i.source.clone().unwrap());
    }
    assert_eq!(attached, all_sources());
    let terms: [f64; 4] = [11.5e-6 * 0.2, 2.0 * 1e-6, 8.0e-6 * 0.1, 1.0 * 0.5e-6];
    let want = 0.1 * terms.iter().map(|t| t * t).sum::<f64>().sqrt();
    let got = combined(&sub);
    assert!((got - want).abs() <= 1e-12 * want, "{got} {want}");
}

/// A rectangular temperature is taken at its mean, and its standard uncertainty counts.
#[test]
fn a_rectangular_temperature() {
    let t = Distribution::rect(Quantity::new(292.65, K), Quantity::new(293.95, K)).unwrap();
    let inputs = ThermalInputs { part: UncertainBody { t, ..ac3().part }, ..ac3() };
    let got = combined(&expand_both(&inputs).unwrap());
    let want = 0.1 * (11.5e-6 * 1.3 / 12f64.sqrt()).hypot((293.3 - 293.15) * 1e-6);
    assert!((got - want).abs() <= 1e-9 * want, "{got} {want}");
}

// ------------------------------------------------------------------ refusals

/// AC-4: a part at 320 K is out of range.
#[test]
fn ac4_out_of_range() {
    let hot = UncertainBody { t: normal(320.0, 0.2, K), ..ac3().part };
    let err = expand_both(&ThermalInputs { part: hot, ..ac3() }).unwrap_err();
    assert_eq!(err.code(), "out_of_range");
    assert_eq!(err, ContribError::OutOfRange { param: "t_part".to_owned(), value: 320.0, min: 283.15, max: 303.15 });

    let scale = |alpha, t| Some(UncertainBody { alpha: normal(alpha, 1e-7, PER_K), t: normal(t, 0.1, K) });
    for (inputs, name) in [
        (ThermalInputs { length: 10.5, ..ac3() }, "length"),
        (ThermalInputs { length: -0.1, ..ac3() }, "length"),
        (ThermalInputs { length: f64::NAN, ..ac3() }, "length"),
        (ThermalInputs { scale: scale(31e-6, 293.15), ..ac3() }, "alpha_scale"),
        (ThermalInputs { scale: scale(8e-6, 20.0), ..ac3() }, "t_scale"),
    ] {
        let err = expand_both(&inputs).unwrap_err();
        assert!(matches!(&err, ContribError::OutOfRange { param, .. } if param == name), "{name}: {err:?}");
    }
}

#[test]
fn source_kinds() {
    use InputSourceKind::{Certificate, Dcc, Declared, Qualification, TypeADataset};
    let m = manifest();
    let try_kind = |param: &str, kind: InputSourceKind| {
        let mut s = sources(true);
        s.insert(param.to_owned(), src(kind, b"some record", "Someone"));
        expand_thermal("p", &with_scale(), &s, &m)
    };
    for (param, kind) in [
        ("t_part", Declared),
        ("t_scale", Declared),
        ("t_part", Qualification),
        ("alpha_part", Dcc),
        ("alpha_scale", TypeADataset),
        ("length", Qualification),
    ] {
        let err = try_kind(param, kind).unwrap_err();
        assert!(
            matches!(&err, ContribError::SourceKindNotAccepted { param: p, got: Some(k), .. } if p == param && *k == kind),
            "{param} {kind:?}: {err:?}"
        );
    }
    for (param, kind) in [("t_part", TypeADataset), ("t_scale", Dcc), ("alpha_part", Certificate), ("length", Dcc)] {
        assert!(try_kind(param, kind).is_ok(), "{param} {kind:?}");
    }
}

/// A source for a scale the caller declared absent contradicts itself.
#[test]
fn a_source_for_an_absent_scale_is_refused() {
    let err = expand_thermal("p", &ac3(), &all_sources(), &manifest()).unwrap_err();
    assert_eq!(err, ContribError::BadParams { reason: "unknown source key supplied" });
}

#[test]
fn a_distribution_in_another_unit_is_refused() {
    let celsius = UncertainBody { t: normal(295.15, 0.2, UnitCode::One), ..ac3().part };
    let err = expand_both(&ThermalInputs { part: celsius, ..ac3() }).unwrap_err();
    assert_eq!(err, ContribError::BadParams { reason: "parameter distribution unit does not match spec unit" });
}

/// A value without a distribution would take the template's placeholder spread: refused for
/// each input in turn, and so is a distribution that is centred elsewhere.
#[test]
fn no_spread_is_assumed() {
    let (c, m) = (thermal().unwrap(), manifest());
    let params = plain(&with_scale());
    assert!(expand(&c, "p", &params, &sources(true), &m).is_ok());
    for (name, unit) in INPUT_PORTS {
        let value = params[name].value;
        let mut p = params.clone();
        p.insert(name.to_owned(), ParamInput::value(value));
        let err = expand(&c, "p", &p, &sources(true), &m).unwrap_err();
        assert_eq!(err, ContribError::BadParams { reason: NO_SPREAD }, "{name}");

        for (off, ok) in [(1e-13, true), (1e-11, false), (-1e-11, false), (0.5, false)] {
            let d = normal(value * (1.0 + off), value * 1e-3, unit);
            let mut p = params.clone();
            p.insert(name.to_owned(), ParamInput::with_distribution(value, d));
            let got = expand(&c, "p", &p, &sources(true), &m);
            assert_eq!(got.is_ok(), ok, "{name} {off}");
            if let Err(err) = got {
                assert_eq!(err, ContribError::BadParams { reason: OFF_CENTRE }, "{name} {off}");
            }
        }
    }
}

fn schema_field(err: &ContribError) -> &str {
    match err {
        ContribError::SchemaInvalid { field, .. } => field,
        _ => panic!("{err:?}"),
    }
}

/// Contributor files that name the operator but not its contract are refused at expansion.
#[test]
fn variants_that_break_the_operators_contract() {
    let m = manifest();
    let full = thermal().unwrap();
    let run = |c: &ContributorModel| expand(c, "p", &plain(&with_scale()), &sources(true), &m).unwrap_err();

    let c = variant(&full, |_, t| t.operators[0].algorithm_version = "1.0.1".to_owned());
    assert_eq!(schema_field(&run(&c)), "template.operators");

    // Part and scale swapped by declaring the ports in another order.
    let c = variant(&full, |_, t| t.operators[0].ports_in.swap(0, 2));
    assert_eq!(schema_field(&run(&c)), "template.operators.ports");
    let c = variant(&full, |_, t| {
        t.operators[0].ports_out[0].name = "dl".to_owned();
        let from = t.edges.iter_mut().find(|e| e.from.port == "deviation").unwrap();
        from.from.port = "dl".to_owned();
    });
    assert_eq!(schema_field(&run(&c)), "template.operators.ports");

    // A scale with a coefficient but no temperature: three ports, each of them right.
    let c = variant(&full, |p, t| {
        p.params.retain(|s| s.name != "t_scale");
        t.operators[0].ports_in.truncate(3);
        t.inputs.retain(|i| i.id != "t_scale");
        t.edges.retain(|e| e.from.node != "t_scale");
    });
    let (mut three, mut from) = (plain(&with_scale()), sources(true));
    three.remove("t_scale");
    from.remove("t_scale");
    assert_eq!(schema_field(&expand(&c, "p", &three, &from, &m).unwrap_err()), "template.operators.ports");

    // An input that is not a parameter keeps the file's own spread.
    let c = variant(&full, |_, t| {
        let node = t.inputs.iter_mut().find(|i| i.id == "t_scale").unwrap();
        node.id = "t_room".to_owned();
        node.source = Some(src(InputSourceKind::Declared, b"the file's author", "Author"));
        t.edges.iter_mut().find(|e| e.from.node == "t_scale").unwrap().from.node = "t_room".to_owned();
    });
    assert_eq!(schema_field(&run(&c)), "template.edges");

    // The same behind an operator with the parameter's name: the caller's value is not used.
    let c = variant(&full, |_, t| {
        let node = t.inputs.iter_mut().find(|i| i.id == "t_part").unwrap();
        node.id = "t_room".to_owned();
        node.source = Some(src(InputSourceKind::Declared, b"the file's author", "Author"));
        let port = |name: &str| OutPort { name: name.to_owned(), quantity_kind: "temperature".to_owned(), unit: K };
        let (x, y) = (port("x"), port("value"));
        t.operators.push(OperatorNode {
            id: "t_part".to_owned(),
            algorithm_id: "unc.op.scale".to_owned(),
            algorithm_version: "1.0.0".to_owned(),
            params: Json::Obj(Vec::new()),
            ports_in: vec![InPort { name: x.name, quantity_kind: x.quantity_kind, unit: K, arity: 1 }],
            ports_out: vec![y],
        });
        let end = |node: &str, port: &str| Endpoint { node: node.to_owned(), port: port.to_owned() };
        t.edges.push(Edge { from: end("t_room", "value"), to: end("t_part", "x") });
    });
    assert_eq!(schema_field(&run(&c)), "template.edges");

    // Part and scale swapped by the edges.
    let c = variant(&full, |_, t| {
        for e in &mut t.edges {
            e.from.node = match e.from.node.as_str() {
                "alpha_part" => "alpha_scale".to_owned(),
                "alpha_scale" => "alpha_part".to_owned(),
                _ => continue,
            };
        }
    });
    assert_eq!(schema_field(&run(&c)), "template.edges");

    // A port that takes two temperatures, and a result in another unit.
    let c = variant(&full, |_, t| {
        t.operators[0].ports_in[1].arity = 2;
        let mut second = t.edges.iter().find(|e| e.from.node == "t_scale").unwrap().clone();
        second.to.port = "t_part".to_owned();
        t.edges.push(second);
    });
    assert_eq!(schema_field(&run(&c)), "template.operators.ports");
    let c = variant(&full, |_, t| {
        t.operators[0].ports_out[0].unit = UnitCode::One;
        t.outputs[0].unit = UnitCode::One;
    });
    assert_eq!(schema_field(&run(&c)), "template.operators.ports");

    // A length the file fixes itself, spelled wrongly.
    let c = variant(&full, |_, t| {
        t.operators[0].params = Json::Obj(vec![("length".to_owned(), Json::Str("0.1".to_owned()))]);
    });
    assert_eq!(schema_field(&run(&c)), "template.operators.params");
}

/// A file with wider ranges still cannot pass values the operator refuses: the error names
/// the parameter.
#[test]
fn wider_ranges_meet_the_operators_own_limits() {
    let m = manifest();
    let wide = |name: &str| {
        variant(&thermal_no_scale().unwrap(), |p, _| {
            let spec = p.params.iter_mut().find(|s| s.name == name).unwrap();
            (spec.min, spec.max) = (-1.0, 1e300);
        })
    };
    let refused = |name: &str, inputs: &ThermalInputs| {
        let err = expand(&wide(name), "p", &plain(inputs), &sources(false), &m).unwrap_err();
        assert!(
            matches!(&err, ContribError::OutOfRange { param, min, .. } if param == name && *min == -1.0),
            "{err:?}"
        );
    };
    refused("length", &ThermalInputs { length: -0.5, ..ac3() });
    let frozen = UncertainBody { t: normal(0.0, 0.2, K), ..ac3().part };
    refused("t_part", &ThermalInputs { part: frozen, ..ac3() });
}

#[test]
fn operator_missing_from_the_manifest() {
    let err = expand_thermal("p", &ac3(), &sources(false), &toy_manifest()).unwrap_err();
    assert_eq!(err.code(), "contributor_invalid");
}
