//! Spec node UNC.MODEL.CONTRIB.STYLUS on the contributor side: the shipped data file
//! `uc:stylus-qual@1.0.0`, AC-2 (the expanded sub-graph's sensitivity for an internal
//! diameter is -2) and AC-3 (`U_ref` from a `declared` source is `source_kind_not_accepted`),
//! REQ-003's source kinds for every parameter, the declared ranges at their exact bounds,
//! and `expand`'s refusals that keep the tip radius input `N(0, u_r)`. AC-1 and the operator
//! rules are tested in `fid-kunc` (`tests/contrib_stylus.rs`).
//!
//! Expected digests come from the independent Python reference
//! `fixtures/unc/model/contrib/make_stylus_cases.py`, never from this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;

use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::manifest::{AlgorithmEntry, KernelManifest, ManifestCore};
use fid_kci::{AlgorithmId, CardRegistry};
use fid_kunc::contrib::stylus::{stylus_radius, Orientation, StylusQual, StylusTangent, ALGORITHM_ID};
use fid_kunc::dist::{Distribution, Params as DistParams, Quantity, UnitCode};
use fid_kunc::model::{InputSourceKind, ModelError, ModelParts, SourceRef, UncertaintyModel};
use fid_kunc::prop::lpu::tan::{input_sources, ScalarView, TangentTable};
use fid_unc::contrib::stylus::{expand_stylus_qual, stylus_qual, stylus_qual_params, STYLUS_QUAL_ID, TIP_RADIUS};
use fid_unc::contrib::{expand, ContribError, ContributorLibrary, ContributorModel, ContributorParts, ParamInput};

const CONTRIB_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/contributors");
const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/contrib/stylus_cases.json");
const TOY_MANIFEST: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/graph/store/toy_release_manifest.json");
const CARD: &str = include_str!("../../fid-kunc/cards/unc.contrib.stylus_radius@1.0.0.toml");

const AC1: StylusQual = StylusQual { u_ref_expanded: 0.4e-6, coverage_factor: 2.0, u_fit: 0.1e-6, form_range: 0.6e-6 };
const FIXED: &str = "distribution override refused for a fixed-value parameter";
const NOT_N0UR: &str = "stylus tip radius input must be N(0, u_r) in metres";
const UNREPRESENTABLE: &str = "stylus tip radius uncertainty is not representable";

fn toy_manifest() -> KernelManifest {
    KernelManifest::parse_canonical(&fs::read(TOY_MANIFEST).unwrap()).unwrap()
}

/// The test-only toy manifest plus the stylus operator (and, for the version check, a
/// `1.0.1` entry), whose entries carry the digest of the real spec card. Not a release
/// manifest.
fn manifest() -> KernelManifest {
    let toy = toy_manifest();
    let card = fid_kci::parse_card(CARD).unwrap();
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let registry = CardRegistry::new(vec![card]).unwrap();
    let card_digest = *registry.digest(&id).unwrap();
    let mut algorithms = toy.core().algorithms.clone();
    for v in [ALGORITHM_ID, "unc.contrib.stylus_radius@1.0.1"] {
        algorithms.push(AlgorithmEntry {
            id: AlgorithmId::parse(v).unwrap(),
            card_digest,
            impl_digest: sha256_digest(b"test-only stylus implementation"),
        });
    }
    algorithms.sort_by(|a, b| a.id.cmp(&b.id));
    KernelManifest::new(ManifestCore { algorithms, ..toy.core().clone() }, toy.artifacts().to_vec()).unwrap()
}

fn src(kind: InputSourceKind, label: &[u8], author: &str) -> SourceRef {
    SourceRef { kind, digest: sha256_digest(label), author: author.to_owned() }
}

/// Valid sources for every parameter; `tip_radius` carries the qualification record the
/// Python reference uses.
fn sources() -> BTreeMap<String, SourceRef> {
    let mut s = BTreeMap::new();
    s.insert("coverage_factor".to_owned(), src(InputSourceKind::Certificate, b"fixture sphere certificate", "Cal Lab"));
    s.insert(
        "form_range".to_owned(),
        src(InputSourceKind::Qualification, b"fixture qualification record", "Probe Lab"),
    );
    s.insert("orientation".to_owned(), src(InputSourceKind::Declared, b"fixture characteristic", "Planner"));
    s.insert(
        TIP_RADIUS.to_owned(),
        src(InputSourceKind::Qualification, b"fixture qualification record", "Probe Lab Fixture"),
    );
    s.insert("u_fit".to_owned(), src(InputSourceKind::Qualification, b"fixture qualification record", "Probe Lab"));
    s.insert("u_ref_expanded".to_owned(), src(InputSourceKind::Certificate, b"fixture sphere certificate", "Cal Lab"));
    s
}

/// The `"ac2_expanded_sha256"` member of the fixture (one line of the pretty-printed file).
fn ac2_expected_digest() -> String {
    let text = fs::read_to_string(CASES).unwrap();
    let line = text.lines().find(|l| l.trim_start().starts_with("\"ac2_expanded_sha256\"")).unwrap();
    line.split('"').nth(3).unwrap().to_owned()
}

fn next_up(x: f64) -> f64 {
    if x == 0.0 {
        f64::from_bits(1)
    } else if x > 0.0 {
        f64::from_bits(x.to_bits() + 1)
    } else {
        f64::from_bits(x.to_bits() - 1)
    }
}

fn next_down(x: f64) -> f64 {
    -next_up(-x)
}

fn normal_m(mu: f64, sigma: f64) -> Distribution {
    Distribution::normal(Quantity::new(mu, UnitCode::Metre), Quantity::new(sigma, UnitCode::Metre)).unwrap()
}

fn dr(value: f64) -> ScalarView {
    ScalarView { value, unit: UnitCode::Metre }
}

fn table() -> TangentTable {
    let mut t = TangentTable::new();
    t.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    t
}

/// A copy of the shipped contributor with `edit` applied to its parts and its template parts.
fn variant(edit: impl FnOnce(&mut ContributorParts, &mut ModelParts)) -> ContributorModel {
    let c = stylus_qual().unwrap();
    let mut tparts = c.template().parts().clone();
    let mut parts = ContributorParts {
        name: "stylus-variant".to_owned(),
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

/// The error of a generic `expand` of `c` with the plain parameters, `overrides` applied.
fn expand_plain(c: &ContributorModel, qual: &StylusQual, overrides: &[(&str, ParamInput)]) -> ContribError {
    let mut params = stylus_qual_params(qual, Orientation::ExternalRadius);
    for (k, v) in overrides {
        params.insert((*k).to_owned(), v.clone());
    }
    expand(c, "p", &params, &sources(), &manifest()).unwrap_err()
}

// ------------------------------------------------------------------ the shipped file

/// A parameter declaration: name, unit, valid range and accepted source kinds.
type ParamRow<'a> = (&'a str, UnitCode, f64, f64, &'a [InputSourceKind]);

#[test]
fn shipped_contributor_declares_req_003_sources() {
    let c = stylus_qual().unwrap();
    assert_eq!(c.id(), STYLUS_QUAL_ID);
    assert_eq!(c.semver(), "1.0.0");
    // The declared digest was verified by the parser; the canonical form re-parses to it.
    let again = ContributorModel::parse(c.canonical_json()).unwrap();
    assert_eq!(again, c);
    assert_eq!(
        c.param_names(),
        ["coverage_factor", "form_range", "orientation", "tip_radius", "u_fit", "u_ref_expanded"]
    );
    use InputSourceKind::{Certificate, Dcc, Declared, Qualification};
    let want: [ParamRow<'_>; 6] = [
        ("coverage_factor", UnitCode::One, 1.0, 10.0, &[Certificate, Dcc]),
        ("form_range", UnitCode::Metre, 0.0, 1e-4, &[Qualification]),
        ("orientation", UnitCode::One, -2.0, 2.0, &[Declared]),
        ("tip_radius", UnitCode::Metre, 0.0, 0.0, &[Qualification]),
        ("u_fit", UnitCode::Metre, 0.0, 1e-4, &[Qualification]),
        ("u_ref_expanded", UnitCode::Metre, 1e-9, 1e-4, &[Certificate, Dcc]),
    ];
    for (p, (name, unit, min, max, kinds)) in c.params().iter().zip(want) {
        assert_eq!(p.name, name);
        assert_eq!(p.unit, unit, "{name}");
        assert_eq!((p.min.to_bits(), p.max.to_bits()), (min.to_bits(), max.to_bits()), "{name}");
        assert_eq!(p.source_kinds, kinds, "{name}");
    }
    let ops = c.template().operators();
    assert_eq!(ops.len(), 1);
    assert_eq!(format!("{}@{}", ops[0].algorithm_id, ops[0].algorithm_version), ALGORITHM_ID);
    // The library loader reads the shipped directory and finds this contributor.
    let lib = ContributorLibrary::load_dir(std::path::Path::new(CONTRIB_DIR)).unwrap();
    assert_eq!(lib.get(STYLUS_QUAL_ID), Some(&c));
}

// ------------------------------------------------------------------ AC-2

/// AC-2: for an internal diameter characteristic the expanded sub-graph's sensitivity is
/// exactly -2: the LPU derivative of the size deviation with respect to the tip radius
/// input. The tip radius input is `N(0, u_r)` in metres, and the expanded sub-graph's digest
/// equals the independent reference.
#[test]
fn ac2_internal_diameter_sensitivity_is_minus_two() {
    let sub = expand_stylus_qual("probe1", &AC1, Orientation::InternalDiameter, &sources(), &manifest()).unwrap();
    assert_eq!(sub.contributor_id(), STYLUS_QUAL_ID);
    assert_eq!(sub.digest().as_str(), ac2_expected_digest());

    let model = sub.model();
    let [op] = model.operators() else { panic!("one operator") };
    assert_eq!(op.id, "probe1.radius_op");
    let [input] = model.inputs() else { panic!("one input") };
    assert_eq!(input.id, "probe1.tip_radius");
    assert_eq!(input.unit, UnitCode::Metre);
    // Every supplied source is attached: that of the tip radius to its node, those of the
    // operator's parameters beside the model (REQ-UNC.MODEL.CONTRIB.CONTRACT-002).
    let mut others = sources();
    assert_eq!(input.source, others.remove(TIP_RADIUS));
    assert_eq!(others.len(), 5);
    assert_eq!(sub.parameter_sources(), &others);
    let u_r = stylus_radius(&AC1).unwrap();
    assert!(matches!(input.distribution.params(),
        DistParams::Normal { mu, sigma } if mu == 0.0 && sigma.to_bits() == u_r.to_bits()));
    let from = input_sources(model, op);
    assert_eq!(from.len(), 1);
    assert_eq!(from[0].node, "probe1.tip_radius");

    let out = table().operator_jacobian(op, &[dr(0.3e-6)]).unwrap();
    assert_eq!(out.jac.get(0, 0).unwrap().to_bits(), (-2.0_f64).to_bits());
}

/// REQ-002: each orientation gives exactly its sensitivity in the expanded sub-graph.
#[test]
fn every_orientation_expands_to_its_sensitivity() {
    let manifest = manifest();
    let t = table();
    for (o, s) in [
        (Orientation::ExternalDiameter, 2.0_f64),
        (Orientation::InternalDiameter, -2.0),
        (Orientation::ExternalRadius, 1.0),
        (Orientation::InternalRadius, -1.0),
    ] {
        let sub = expand_stylus_qual("p", &AC1, o, &sources(), &manifest).unwrap();
        let out = t.operator_jacobian(&sub.model().operators()[0], &[dr(-1e-6)]).unwrap();
        assert_eq!(out.jac.get(0, 0).unwrap().to_bits(), s.to_bits(), "{o:?}");
    }
}

// ------------------------------------------------------------------ AC-3 and REQ-003

/// AC-3: U_ref from a `declared` source is `source_kind_not_accepted`.
#[test]
fn ac3_declared_u_ref_is_refused() {
    let mut s = sources();
    s.insert("u_ref_expanded".to_owned(), src(InputSourceKind::Declared, b"typed in", "Operator"));
    let err = expand_stylus_qual("probe1", &AC1, Orientation::InternalDiameter, &s, &manifest()).unwrap_err();
    assert_eq!(err.code(), "source_kind_not_accepted");
    assert_eq!(
        err,
        ContribError::SourceKindNotAccepted {
            param: "u_ref_expanded".to_owned(),
            got: Some(InputSourceKind::Declared),
            accepted: vec![InputSourceKind::Certificate, InputSourceKind::Dcc],
        }
    );
}

/// REQ-003: U_ref (and its k) only from `certificate | dcc`, u_fit and F only from
/// `qualification`; a missing source is refused too.
#[test]
fn req_003_source_kinds() {
    use InputSourceKind::{Certificate, Dcc, Declared, Qualification, TypeADataset};
    let manifest = manifest();
    let refused = [
        ("u_ref_expanded", Qualification),
        ("u_ref_expanded", TypeADataset),
        ("coverage_factor", Declared),
        ("u_fit", Certificate),
        ("u_fit", Declared),
        ("form_range", Dcc),
        ("form_range", TypeADataset),
        ("tip_radius", Certificate),
        ("orientation", Qualification),
    ];
    for (param, kind) in refused {
        let mut s = sources();
        s.insert(param.to_owned(), src(kind, b"some record", "Someone"));
        let err = expand_stylus_qual("p", &AC1, Orientation::ExternalRadius, &s, &manifest).unwrap_err();
        assert!(
            matches!(err, ContribError::SourceKindNotAccepted { param: ref p, got: Some(k), .. } if p == param && k == kind),
            "{param} {kind:?}: {err:?}"
        );
    }
    for (param, kind) in [("u_ref_expanded", Dcc), ("coverage_factor", Dcc), ("u_fit", Qualification)] {
        let mut s = sources();
        s.insert(param.to_owned(), src(kind, b"some record", "Someone"));
        assert!(expand_stylus_qual("p", &AC1, Orientation::ExternalRadius, &s, &manifest).is_ok(), "{param}");
    }
    let mut s = sources();
    s.remove("form_range");
    let err = expand_stylus_qual("p", &AC1, Orientation::ExternalRadius, &s, &manifest).unwrap_err();
    assert!(matches!(err, ContribError::SourceKindNotAccepted { ref param, got: None, .. } if param == "form_range"));
}

// ------------------------------------------------------------------ ranges

fn is_out_of_range(err: &ContribError, name: &str) -> bool {
    matches!(err, ContribError::OutOfRange { param, .. } if param == name)
}

#[test]
fn out_of_range_parameters_are_refused() {
    let manifest = manifest();
    let cases = [
        (StylusQual { u_ref_expanded: 0.0, ..AC1 }, "u_ref_expanded"),
        (StylusQual { u_ref_expanded: 2e-4, ..AC1 }, "u_ref_expanded"),
        (StylusQual { coverage_factor: 0.5, ..AC1 }, "coverage_factor"),
        (StylusQual { coverage_factor: 11.0, ..AC1 }, "coverage_factor"),
        (StylusQual { u_fit: -1e-9, ..AC1 }, "u_fit"),
        (StylusQual { form_range: 1e-3, ..AC1 }, "form_range"),
        (StylusQual { form_range: f64::NAN, ..AC1 }, "form_range"),
    ];
    for (q, param) in cases {
        let err = expand_stylus_qual("p", &q, Orientation::ExternalRadius, &sources(), &manifest).unwrap_err();
        assert!(is_out_of_range(&err, param), "{param}: {err:?}");
    }
}

fn with_value(name: &str, v: f64) -> StylusQual {
    let mut q = AC1;
    match name {
        "u_ref_expanded" => q.u_ref_expanded = v,
        "coverage_factor" => q.coverage_factor = v,
        "u_fit" => q.u_fit = v,
        "form_range" => q.form_range = v,
        _ => panic!("{name}"),
    }
    q
}

/// Every declared bound is accepted exactly, and the next double outside it is refused.
#[test]
fn range_bounds_are_exact() {
    let manifest = manifest();
    let mut checks = 0;
    let bounds = [
        ("u_ref_expanded", 1e-9, 1e-4),
        ("coverage_factor", 1.0, 10.0),
        ("u_fit", 0.0, 1e-4),
        ("form_range", 0.0, 1e-4),
    ];
    for (name, min, max) in bounds {
        for v in [min, max] {
            let q = with_value(name, v);
            let got = expand_stylus_qual("p", &q, Orientation::ExternalRadius, &sources(), &manifest);
            assert!(got.is_ok(), "{name} {v:e}: {got:?}");
            checks += 1;
        }
        for v in [next_down(min), next_up(max)] {
            let q = with_value(name, v);
            let err = expand_stylus_qual("p", &q, Orientation::ExternalRadius, &sources(), &manifest).unwrap_err();
            assert!(is_out_of_range(&err, name), "{name} {v:e}: {err:?}");
            checks += 1;
        }
    }
    // Orientation: -2 and +2 are the internal and external diameter; just outside is refused.
    for o in [Orientation::InternalDiameter, Orientation::ExternalDiameter] {
        assert!(expand_stylus_qual("p", &AC1, o, &sources(), &manifest).is_ok());
        checks += 1;
    }
    // The tip radius' only value, 0, is the one the typed expansion writes (every success
    // above); the doubles next to it and to the orientation bounds are refused.
    let c = stylus_qual().unwrap();
    let outside = [
        ("orientation", next_down(-2.0)),
        ("orientation", next_up(2.0)),
        (TIP_RADIUS, next_down(0.0)),
        (TIP_RADIUS, next_up(0.0)),
    ];
    for (name, v) in outside {
        let err = expand_plain(&c, &AC1, &[(name, ParamInput::value(v))]);
        assert!(is_out_of_range(&err, name), "{name} {v:e}: {err:?}");
        checks += 1;
    }
    assert_eq!(checks, 22);
}

// ------------------------------------------------------------------ refusals that keep N(0, u_r)

/// No caller may override the distribution of a fixed-value parameter, not even with the
/// right one.
#[test]
fn fixed_value_distribution_override_is_refused() {
    let c = stylus_qual().unwrap();
    let u_r = stylus_radius(&AC1).unwrap();
    for dist in [normal_m(5.0, 100.0), normal_m(0.0, u_r)] {
        let err = expand_plain(&c, &AC1, &[(TIP_RADIUS, ParamInput::with_distribution(0.0, dist))]);
        assert_eq!(err, ContribError::BadParams { reason: FIXED }, "{dist:?}");
        assert_eq!(err.code(), "bad_params");
    }
}

/// An orientation inside [-2, 2] that is not one of the four sensitivities is refused by
/// `expand` as `out_of_range{orientation}`.
#[test]
fn non_orientation_in_range_is_out_of_range() {
    let c = stylus_qual().unwrap();
    for v in [0.5, 0.0, -1.5, 1.999] {
        let err = expand_plain(&c, &AC1, &[("orientation", ParamInput::value(v))]);
        assert_eq!(err, ContribError::OutOfRange { param: "orientation".to_owned(), value: v, min: -2.0, max: 2.0 });
    }
}

/// A direct `expand` with valid values recentres the template's placeholder spread, which is
/// not u_r, so it is refused: only the typed expansion builds the sub-graph.
#[test]
fn placeholder_spread_is_refused() {
    let c = stylus_qual().unwrap();
    assert_eq!(expand_plain(&c, &AC1, &[]), ContribError::BadParams { reason: NOT_N0UR });
}

/// The node check maps kernel refusals to the parameter that supplied the value, and refuses
/// a template that writes a value itself, another operator version or other ports.
#[test]
fn node_check_refusals() {
    // A widened range lets a zero U_ref reach the kernel: out_of_range for that parameter.
    let wide = variant(|p, _| {
        for spec in &mut p.params {
            if spec.name == "u_ref_expanded" {
                spec.min = 0.0;
            }
        }
    });
    let q0 = StylusQual { u_ref_expanded: 0.0, ..AC1 };
    let err = expand_plain(&wide, &q0, &[]);
    assert_eq!(err, ContribError::OutOfRange { param: "u_ref_expanded".to_owned(), value: 0.0, min: 0.0, max: 1e-4 });
    // A range down to 2^-1074 lets u_r underflow: bad_params.
    let tiny = variant(|p, _| {
        for spec in &mut p.params {
            if spec.name == "u_ref_expanded" {
                spec.min = 5e-324;
            }
        }
    });
    let qt = StylusQual { u_ref_expanded: 5e-324, coverage_factor: 1.0, u_fit: 0.0, form_range: 0.0 };
    assert_eq!(expand_plain(&tiny, &qt, &[]), ContribError::BadParams { reason: UNREPRESENTABLE });
    // The template writes the orientation itself: schema_invalid.
    let literal = variant(|_, t| {
        let Json::Obj(members) = &mut t.operators[0].params else { panic!("object") };
        for (k, v) in members.iter_mut() {
            if k == "orientation" {
                *v = Json::Str("3fe0000000000000".to_owned());
            }
        }
    });
    let err = expand_plain(&literal, &AC1, &[]);
    assert!(
        matches!(&err, ContribError::SchemaInvalid { field, detail }
            if field == "template.operators.params" && detail == "invalid_input{orientation: not_an_orientation}"),
        "{err:?}"
    );
    // Another operator version (in the test manifest): schema_invalid.
    let v101 = variant(|_, t| t.operators[0].algorithm_version = "1.0.1".to_owned());
    let err = expand_plain(&v101, &AC1, &[]);
    assert!(matches!(&err, ContribError::SchemaInvalid { field, .. } if field == "template.operators"), "{err:?}");
    // Another input port name: schema_invalid.
    let ports = variant(|_, t| {
        t.operators[0].ports_in[0].name = "q".to_owned();
        for e in &mut t.edges {
            if e.to.port == "r" {
                e.to.port = "q".to_owned();
            }
        }
    });
    let err = expand_plain(&ports, &AC1, &[]);
    assert!(
        matches!(&err, ContribError::SchemaInvalid { field, .. } if field == "template.operators.ports"),
        "{err:?}"
    );
}

/// Without the operator in the kernel manifest the expansion is `contributor_invalid` with
/// `unknown_operator` (REQ-UNC.MODEL.CONTRIB-002).
#[test]
fn operator_missing_from_manifest_is_contributor_invalid() {
    let err = expand_stylus_qual("p", &AC1, Orientation::ExternalRadius, &sources(), &toy_manifest()).unwrap_err();
    let ContribError::ContributorInvalid { findings } = err else { panic!("expected contributor_invalid") };
    assert_eq!(findings.len(), 1);
    assert!(matches!(&findings[0], ModelError::UnknownOperator { node, algorithm }
        if node == "p.radius_op" && algorithm == ALGORITHM_ID));
}
