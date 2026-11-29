//! Spec node UNC.MODEL.CONTRIB.STYLUS on the contributor side: the shipped data file
//! `uc:stylus-qual@1.0.0`, AC-2 (the expanded sub-graph's sensitivity for an internal
//! diameter is -2) and AC-3 (`U_ref` from a `declared` source is `source_kind_not_accepted`),
//! plus REQ-003's source kinds for every parameter. AC-1 and the operator rules are tested in
//! `fid-kunc` (`tests/contrib_stylus.rs`).
//!
//! Expected digests come from the independent Python reference
//! `fixtures/unc/model/contrib/make_stylus_cases.py`, never from this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;

use fid_kci::kci::sha256_digest;
use fid_kci::manifest::{AlgorithmEntry, KernelManifest, ManifestCore};
use fid_kci::{AlgorithmId, CardRegistry};
use fid_kunc::contrib::stylus::{
    stylus_radius, InputReason, Orientation, StylusError, StylusParams, StylusQual, StylusTangent, ALGORITHM_ID,
};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::{InputSourceKind, ModelError, SourceRef};
use fid_kunc::prop::lpu::tan::{input_sources, ScalarView, TangentTable};
use fid_unc::contrib::stylus::{expand_stylus_qual, stylus_qual, stylus_qual_params, STYLUS_QUAL_ID, TIP_RADIUS_Z};
use fid_unc::contrib::{expand, ContribError, ContributorLibrary, ParamInput};

const CONTRIB_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/contributors");
const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/contrib/stylus_cases.json");
const TOY_MANIFEST: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/model/graph/store/toy_release_manifest.json");
const CARD: &str = include_str!("../../fid-kunc/cards/unc.contrib.stylus_radius@1.0.0.toml");

const AC1: StylusQual = StylusQual { u_ref_expanded: 0.4e-6, coverage_factor: 2.0, u_fit: 0.1e-6, form_range: 0.6e-6 };

fn toy_manifest() -> KernelManifest {
    KernelManifest::parse_canonical(&fs::read(TOY_MANIFEST).unwrap()).unwrap()
}

/// The test-only toy manifest plus the stylus operator, whose entry carries the digest of
/// its real spec card. Not a release manifest.
fn manifest() -> KernelManifest {
    let toy = toy_manifest();
    let card = fid_kci::parse_card(CARD).unwrap();
    let id = AlgorithmId::parse(ALGORITHM_ID).unwrap();
    let registry = CardRegistry::new(vec![card]).unwrap();
    let mut algorithms = toy.core().algorithms.clone();
    algorithms.push(AlgorithmEntry {
        id: id.clone(),
        card_digest: *registry.digest(&id).unwrap(),
        impl_digest: sha256_digest(b"test-only stylus implementation"),
    });
    algorithms.sort_by(|a, b| a.id.cmp(&b.id));
    KernelManifest::new(ManifestCore { algorithms, ..toy.core().clone() }, toy.artifacts().to_vec()).unwrap()
}

fn src(kind: InputSourceKind, label: &[u8], author: &str) -> SourceRef {
    SourceRef { kind, digest: sha256_digest(label), author: author.to_owned() }
}

/// Valid sources for every parameter; `tip_radius_z` carries the qualification record the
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
        TIP_RADIUS_Z.to_owned(),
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

// ------------------------------------------------------------------ the shipped file

/// A parameter declaration: name, unit, valid range and accepted source kinds.
type ParamRow<'a> = (&'a str, UnitCode, f64, f64, &'a [InputSourceKind]);

#[test]
fn shipped_contributor_declares_req_003_sources() {
    let c = stylus_qual().unwrap();
    assert_eq!(c.id(), STYLUS_QUAL_ID);
    assert_eq!(c.semver(), "1.0.0");
    // The declared digest was verified by the parser; the canonical form re-parses to it.
    let again = fid_unc::contrib::ContributorModel::parse(c.canonical_json()).unwrap();
    assert_eq!(again, c);
    assert_eq!(
        c.param_names(),
        ["coverage_factor", "form_range", "orientation", "tip_radius_z", "u_fit", "u_ref_expanded"]
    );
    use InputSourceKind::{Certificate, Dcc, Declared, Qualification};
    let want: [ParamRow<'_>; 6] = [
        ("coverage_factor", UnitCode::One, 1.0, 10.0, &[Certificate, Dcc]),
        ("form_range", UnitCode::Metre, 0.0, 1e-4, &[Qualification]),
        ("orientation", UnitCode::One, -2.0, 2.0, &[Declared]),
        ("tip_radius_z", UnitCode::One, 0.0, 0.0, &[Qualification]),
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
    // The library loader reads the shipped directory: exactly this contributor.
    let lib = ContributorLibrary::load_dir(std::path::Path::new(CONTRIB_DIR)).unwrap();
    assert_eq!(lib.len(), 1);
    assert_eq!(lib.get(STYLUS_QUAL_ID), Some(&c));
}

// ------------------------------------------------------------------ AC-2

/// AC-2: for an internal diameter characteristic the expanded sub-graph's sensitivity is
/// -2: the operator node carries the orientation -2, and its LPU derivative with respect to
/// the standardised deviation is exactly -2 times u_r, i.e. -2 with respect to the tip
/// radius deviation `u_r z`. The expanded sub-graph's digest equals the independent
/// reference.
#[test]
fn ac2_internal_diameter_sensitivity_is_minus_two() {
    let manifest = manifest();
    let sub = expand_stylus_qual("probe1", &AC1, Orientation::InternalDiameter, &sources(), &manifest).unwrap();
    assert_eq!(sub.contributor_id(), STYLUS_QUAL_ID);
    assert_eq!(sub.digest().as_str(), ac2_expected_digest());

    let model = sub.model();
    let [op] = model.operators() else { panic!("one operator") };
    assert_eq!(op.id, "probe1.radius_op");
    let p = StylusParams::from_json(&op.params).unwrap();
    assert_eq!(p, StylusParams { qual: AC1, orientation: Orientation::InternalDiameter });
    assert_eq!(p.orientation.sensitivity(), -2.0);

    // The input is the qualification-sourced standardised deviation.
    let [input] = model.inputs() else { panic!("one input") };
    assert_eq!(input.id, "probe1.tip_radius_z");
    assert_eq!(input.source.as_ref().unwrap().kind, InputSourceKind::Qualification);
    let from = input_sources(model, op);
    assert_eq!(from.len(), 1);
    assert_eq!(from[0].node, "probe1.tip_radius_z");

    let mut table = TangentTable::new();
    table.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    let u_r = stylus_radius(&AC1).unwrap();
    let out = table.operator_jacobian(op, &[ScalarView { value: 0.3, unit: UnitCode::One }]).unwrap();
    let d = out.jac.get(0, 0).unwrap();
    assert_eq!(d.to_bits(), (-2.0 * u_r).to_bits());
    assert_eq!(d / u_r, -2.0);
}

/// REQ-002: each orientation gives its sensitivity in the expanded sub-graph.
#[test]
fn every_orientation_expands_to_its_sensitivity() {
    let manifest = manifest();
    let mut table = TangentTable::new();
    table.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    let u_r = stylus_radius(&AC1).unwrap();
    for (o, s) in [
        (Orientation::ExternalDiameter, 2.0),
        (Orientation::InternalDiameter, -2.0),
        (Orientation::ExternalRadius, 1.0),
        (Orientation::InternalRadius, -1.0),
    ] {
        let sub = expand_stylus_qual("p", &AC1, o, &sources(), &manifest).unwrap();
        let op = &sub.model().operators()[0];
        let out = table.operator_jacobian(op, &[ScalarView { value: -1.0, unit: UnitCode::One }]).unwrap();
        assert_eq!(out.jac.get(0, 0).unwrap() / u_r, s, "{o:?}");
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
        ("tip_radius_z", Certificate),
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

// ------------------------------------------------------------------ ranges and the contract's limits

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
        assert!(matches!(err, ContribError::OutOfRange { param: ref p, .. } if p == param), "{param}: {err:?}");
    }
    // Through the generic entry: a non-zero standardised mean and an orientation beyond 2.
    let c = stylus_qual().unwrap();
    for (name, value) in [(TIP_RADIUS_Z, 0.5), ("orientation", 3.0), ("orientation", -2.5)] {
        let mut params = stylus_qual_params(&AC1, Orientation::ExternalRadius);
        params.insert(name.to_owned(), ParamInput::value(value));
        let err = expand(&c, "p", &params, &sources(), &manifest).unwrap_err();
        assert!(matches!(err, ContribError::OutOfRange { ref param, .. } if param == name), "{name}: {err:?}");
    }
}

/// Pinned gap: `contributor/v1` has no enumerated parameters, so a direct `expand` with an
/// orientation inside [-2, 2] that is not one of the four sensitivities succeeds; the
/// operator then refuses its parameters, so the sub-graph cannot be differentiated or
/// evaluated. `expand_stylus_qual` cannot produce such a sub-graph.
#[test]
fn non_orientation_in_range_is_refused_by_the_operator() {
    let manifest = manifest();
    let c = stylus_qual().unwrap();
    let mut params = stylus_qual_params(&AC1, Orientation::ExternalRadius);
    params.insert("orientation".to_owned(), ParamInput::value(0.5));
    let sub = expand(&c, "p", &params, &sources(), &manifest).unwrap();
    let op = &sub.model().operators()[0];
    assert_eq!(
        StylusParams::from_json(&op.params),
        Err(StylusError::InvalidInput { name: "orientation", reason: InputReason::NotAnOrientation })
    );
    let mut table = TangentTable::new();
    table.register(Box::new(StylusTangent::new().unwrap())).unwrap();
    let err = table.operator_jacobian(op, &[ScalarView { value: 0.0, unit: UnitCode::One }]).unwrap_err();
    assert_eq!(err.code(), "tangent_provider_error");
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
