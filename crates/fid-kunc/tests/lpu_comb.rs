//! Acceptance criteria of spec node UNC.PROP.LPU.COMB (AC-1 .. AC-5) and its rules.
//!
//! Models, manifest and expected numbers come from the independent Python reference
//! `fixtures/unc/lpu/comb/make_fixtures.py` (exact rational arithmetic, and a t-quantile by
//! quadrature), never from this crate. Small models built here have answers that can be checked
//! by hand.
//!
//! AC-5 (same bytes on every target): `crate_bits.txt` pins the SHA-256 of the canonical result
//! of every fixture; CI runs this test on each target. Regenerate with
//! `UNC_LPU_COMB_PRINT_BITS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;

use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::{
    parse_card, AlgorithmFailure, AlgorithmId, AlgorithmTable, CardRegistry, InputArity, KernelAlgorithm, KernelError,
    KernelManifest,
};
use fid_kunc::dist::{coverage_factor, Distribution, Quantity, UnitCode, COVERAGE_REL_BOUND, P_MAX, P_MIN};
use fid_kunc::model::{
    validate, CorrelationGroup, Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort,
    OutputNode, SourceRef, UncertaintyModel, ValidModel,
};
use fid_kunc::prop::lpu::comb::CombError;
use fid_kunc::prop::lpu::tan::{
    Kink, OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut, TangentTable,
};
use fid_kunc::prop::lpu::{combine, Dof, KMode, LpuProfile, LpuResult, ALGORITHM_ID};
use fid_kunc::prop::{assess_nonlinearity, propagate_lpu, propagate_lpu_at, Engine, Estimates, LpuError};
use fid_kunc::NlinVerdict;
use fid_num::la::Mat;
use fid_types::Digest;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/lpu/comb/");
const M: UnitCode = UnitCode::Metre;

fn read(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIX}{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A reader for the fixtures and the parameters of the test operators, which hold only objects,
/// arrays and strings without escapes.
fn parse(bytes: &[u8]) -> Json {
    /// The value at the start of `b`, and what follows it.
    fn value(b: &[u8]) -> (Json, &[u8]) {
        let b = b.trim_ascii_start();
        match b[0] {
            b'"' => {
                let end = 1 + b[1..].iter().position(|&c| c == b'"').unwrap();
                assert!(!b[1..end].contains(&b'\\'));
                (Json::Str(String::from_utf8(b[1..end].to_vec()).unwrap()), &b[end + 1..])
            }
            open @ (b'[' | b'{') => {
                let mut rest = b[1..].trim_ascii_start();
                let (mut items, mut members) = (Vec::new(), Vec::new());
                while !matches!(rest[0], b']' | b'}') {
                    let (first, after) = value(rest);
                    rest = after.trim_ascii_start();
                    if open == b'{' {
                        assert_eq!(rest[0], b':');
                        let (v, after) = value(&rest[1..]);
                        members.push((text(&first).to_owned(), v));
                        rest = after.trim_ascii_start();
                    } else {
                        items.push(first);
                    }
                    if rest[0] == b',' {
                        rest = rest[1..].trim_ascii_start();
                    }
                }
                (if open == b'{' { Json::Obj(members) } else { Json::Arr(items) }, &rest[1..])
            }
            c => panic!("unexpected byte {c}"),
        }
    }
    let (v, rest) = value(bytes);
    assert!(rest.trim_ascii().is_empty());
    v
}

fn json(name: &str) -> Json {
    parse(&read(name))
}

fn get<'j>(j: &'j Json, key: &str) -> &'j Json {
    let Json::Obj(m) = j else { panic!("not an object at {key}") };
    &m.iter().find(|(k, _)| k == key).unwrap_or_else(|| panic!("missing {key}")).1
}

fn arr(j: &Json) -> &[Json] {
    let Json::Arr(v) = j else { panic!("not an array") };
    v
}

fn text(j: &Json) -> &str {
    let Json::Str(s) = j else { panic!("not a string") };
    s
}

fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

fn num(j: &Json) -> f64 {
    bits(text(j))
}

#[track_caller]
fn near(got: f64, want: f64, rel: f64) {
    assert!((got - want).abs() <= rel * want.abs(), "{got:e}, expected {want:e}");
}

// ------------------------------------------------------------------ the test kernel

const LINEAR: &str = "test.lpu.linear@1.0.0";
const LINEAR2: &str = "test.lpu.linear2@1.0.0";
const ABS: &str = "test.lpu.abs@1.0.0";
const PRODUCT: &str = "test.lpu.product@1.0.0";
const FAIL: &str = "test.lpu.fail@1.0.0";

type Calls = Rc<RefCell<Vec<Vec<f64>>>>;

/// The matrix in the parameters of a linear operator.
fn rows_of(params: &[u8]) -> Vec<Vec<f64>> {
    let p = parse(params);
    arr(get(&p, "rows")).iter().map(|r| arr(r).iter().map(num).collect()).collect()
}

/// `linear`: every output is a row of the parameter matrix times the inputs. `abs`: |x|.
/// `product`: x1 x2. `fail`: fails.
struct Alg {
    id: &'static str,
    calls: Calls,
}

impl KernelAlgorithm for Alg {
    fn id(&self) -> AlgorithmId {
        AlgorithmId::parse(self.id).unwrap()
    }
    fn input_arity(&self) -> InputArity {
        InputArity::parse(if self.id == LINEAR2 { "2" } else { "1" }).unwrap()
    }
    fn validate(&self, _: &[u8]) -> Result<(), KernelError> {
        Ok(())
    }
    fn run(&self, params: &[u8], _: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        let x: Vec<f64> =
            inputs.iter().flat_map(|b| b.chunks_exact(8)).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect();
        self.calls.borrow_mut().push(x.clone());
        let y = match self.id {
            ABS => vec![x[0].abs()],
            PRODUCT => vec![x[0] * x[1]],
            FAIL => return Err(KernelError::Algorithm(AlgorithmFailure { code: "no_such_shape" })),
            _ => rows_of(params).iter().map(|r| r.iter().zip(&x).fold(0.0, |a, (c, x)| a + c * x)).collect(),
        };
        Ok(y.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
}

struct Tangent(AlgorithmId);

impl OperatorTangent for Tangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.0
    }
    fn jacobian(&self, params: &[u8], x: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let mut kinks = Vec::new();
        let rows = match self.0.to_string().as_str() {
            ABS => {
                kinks.push(Kink { input_component: 0, margin: x[0].value.abs() });
                vec![vec![if x[0].value < 0.0 { -1.0 } else { 1.0 }]]
            }
            PRODUCT => vec![vec![x[1].value, x[0].value]],
            FAIL => vec![vec![0.0]],
            _ => rows_of(params),
        };
        let (r, c) = (rows.len(), rows[0].len());
        Ok(TangentOut { jac: Mat::new(r, c, rows.concat()).unwrap(), kinks })
    }
    fn sample_points(&self) -> Vec<SamplePoint> {
        Vec::new()
    }
}

fn card(id: &str) -> String {
    let arity = if id == LINEAR2 { "2" } else { "1" };
    [
        format!("id = \"{id}\""),
        "title = \"Test operator of the UNC.PROP.LPU.COMB tests\"".to_string(),
        "method = \"Plain binary64 arithmetic on little-endian doubles.\"".to_string(),
        "applicability = \"Tests of linear propagation only.\"".to_string(),
        "references = [\"Spec node UNC.PROP.LPU.COMB.\"]".to_string(),
        "determinism = \"D0\"".to_string(),
        "failure_modes = [\"None beyond the test cases.\"]".to_string(),
        "validation = \"crates/fid-kunc/tests/lpu_comb.rs\"".to_string(),
        format!("input_arity = \"{arity}\""),
    ]
    .join("\n")
}

struct Kernel {
    manifest: KernelManifest,
    table: AlgorithmTable,
    tangents: TangentTable,
    calls: Calls,
}

impl Kernel {
    /// The test kernel, with a derivative for each operator but `without`.
    fn new(without: &str) -> Kernel {
        let calls = Calls::default();
        let ids = [LINEAR, LINEAR2, ABS, PRODUCT, FAIL];
        let algs = ids.iter().map(|&id| Box::new(Alg { id, calls: calls.clone() }) as Box<dyn KernelAlgorithm>);
        let cards = CardRegistry::new(ids.iter().map(|id| parse_card(&card(id)).unwrap()).collect()).unwrap();
        let core = Digest::parse(text(get(&json("expected.json"), "core_digest"))).unwrap();
        let table = AlgorithmTable::new(algs.collect(), cards).unwrap().with_manifest_core_digest(core);
        let mut tangents = TangentTable::new();
        for id in ids.iter().filter(|&&id| id != without) {
            tangents.register(Box::new(Tangent(AlgorithmId::parse(id).unwrap()))).unwrap();
        }
        let manifest = KernelManifest::parse_canonical(&read("manifest.json")).unwrap();
        Kernel { manifest, table, tangents, calls }
    }

    fn run(&self, m: &ValidModel, dof: &[(&str, f64)], profile: &LpuProfile) -> Result<LpuResult, LpuError> {
        let engine = Engine { manifest: &self.manifest, kernel: &self.table, tangents: &self.tangents };
        let dof: Vec<(String, f64)> = dof.iter().map(|(i, nu)| ((*i).to_owned(), *nu)).collect();
        propagate_lpu(m, &engine, &dof, profile)
    }
}

fn run(m: &ValidModel, dof: &[(&str, f64)], profile: &LpuProfile) -> Result<LpuResult, LpuError> {
    Kernel::new("").run(m, dof, profile)
}

fn valid(m: &UncertaintyModel) -> ValidModel {
    let manifest = KernelManifest::parse_canonical(&read("manifest.json")).unwrap();
    validate(m, &manifest).unwrap_or_else(|e| panic!("{:?}", e.iter().map(ToString::to_string).collect::<Vec<_>>()))
}

fn fixture(name: &str) -> ValidModel {
    let m = UncertaintyModel::parse(&read(name)).unwrap();
    assert_eq!(m.digest().as_str(), text(get(get(&json("expected.json"), "digests"), name)), "{name}");
    valid(&m)
}

fn welch(p: f64) -> LpuProfile {
    LpuProfile { k_mode: KMode::WelchSatterthwaite { p }, ..LpuProfile::DEFAULT }
}

// ------------------------------------------------------------------ small models

fn q(x: f64) -> Quantity {
    Quantity::new(x, M)
}

fn input(id: &str, kind: InputSourceKind, distribution: Distribution) -> InputNode {
    let source = Some(SourceRef { kind, digest: sha256_digest(id.as_bytes()), author: "tests".to_owned() });
    InputNode { id: id.into(), quantity_kind: "length".into(), unit: M, distribution, source }
}

fn normal(id: &str, mu: f64, u: f64) -> InputNode {
    input(id, InputSourceKind::Declared, Distribution::normal(q(mu), q(u)).unwrap())
}

fn student(id: &str, s: f64, nu: f64) -> InputNode {
    let d = Distribution::scaled_t(q(0.0), q(s), Quantity::new(nu, UnitCode::One)).unwrap();
    input(id, InputSourceKind::TypeADataset, d)
}

fn op(id: &str, alg: &str, params: Json, arity: u32) -> OperatorNode {
    let (name, version) = alg.split_once('@').unwrap();
    OperatorNode {
        id: id.into(),
        algorithm_id: name.into(),
        algorithm_version: version.into(),
        params,
        ports_in: vec![InPort { name: "x".into(), quantity_kind: "length".into(), unit: M, arity }],
        ports_out: vec![OutPort { name: "y0".into(), quantity_kind: "length".into(), unit: M }],
    }
}

/// The parameters of an operator that adds its inputs with the factors `c`.
fn factors(c: &[f64]) -> Json {
    let row = c.iter().map(|x| Json::Str(format!("{:016x}", x.to_bits()))).collect();
    Json::Obj(vec![("rows".to_owned(), Json::Arr(vec![Json::Arr(row)]))])
}

fn nothing() -> Json {
    Json::Obj(Vec::new())
}

fn edge(from: (&str, &str), to: (&str, &str)) -> Edge {
    let end = |(node, port): (&str, &str)| Endpoint { node: node.into(), port: port.into() };
    Edge { from: end(from), to: end(to) }
}

fn output_y() -> Vec<OutputNode> {
    vec![OutputNode { id: "y".into(), quantity_kind: "length".into(), unit: M, characteristic: None }]
}

/// One operator over all inputs, in ID order, and its output as `y`. `rho` is one group of all
/// the inputs it has rows for.
fn one(inputs: Vec<InputNode>, alg: &str, params: Json, rho: &[&[f64]]) -> ValidModel {
    let mut edges: Vec<Edge> = inputs.iter().map(|i| edge((&i.id, "value"), ("f", "x"))).collect();
    edges.push(edge(("f", "y0"), ("y", "value")));
    let operators = vec![op("f", alg, params, u32::try_from(inputs.len()).unwrap())];
    let group = CorrelationGroup {
        inputs: inputs.iter().take(rho.len()).map(|i| i.id.clone()).collect(),
        matrix: rho.iter().map(|r| r.to_vec()).collect(),
    };
    let correlations = if rho.is_empty() { Vec::new() } else { vec![group] };
    let (name, semver) = ("small".into(), "1.0.0".into());
    let parts = ModelParts { name, semver, inputs, operators, outputs: output_y(), edges, correlations };
    valid(&UncertaintyModel::new(parts).unwrap())
}

fn sum(inputs: Vec<InputNode>, c: &[f64], rho: &[&[f64]]) -> ValidModel {
    one(inputs, LINEAR, factors(c), rho)
}

// ------------------------------------------------------------------ the coverage factor

#[test]
fn coverage_factor_matches_the_reference() {
    let (mut worst, mut rows) = (0.0, 0);
    for line in String::from_utf8(read("coverage.csv")).unwrap().lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        let nu = if f[1] == "inf" { None } else { Some(bits(f[1])) };
        let (got, want) = (coverage_factor(bits(f[0]), nu).unwrap(), bits(f[2]));
        let rel = ((got - want) / want).abs();
        assert!(rel <= COVERAGE_REL_BOUND, "{line}: {got}");
        if rel > worst {
            worst = rel;
        }
        rows += 1;
    }
    assert_eq!(rows, 65);
    eprintln!("coverage_factor worst relative error {worst:e}");
}

#[test]
fn coverage_factor_at_the_edges() {
    // One and two degrees of freedom have closed forms.
    near(coverage_factor(0.5, Some(1.0)).unwrap(), 1.0, 1e-14);
    near(coverage_factor(0.5, Some(2.0)).unwrap(), (2.0f64 / 3.0).sqrt(), 1e-14);
    // It falls with the degrees of freedom towards the normal quantile, without a step where
    // the evaluation changes: at k^2 = nu / 4, at nu = 24 and at 1e18.
    for p in [P_MIN, 0.95, P_MAX] {
        let mut last = f64::INFINITY;
        for i in 0..2400 {
            let nu = 10f64.powf(f64::from(i) / 120.0);
            let k = coverage_factor(p, Some(nu)).unwrap();
            assert!(k <= last * (1.0 + COVERAGE_REL_BOUND), "p {p} nu {nu}: {k} after {last}");
            last = k;
        }
        near(last, coverage_factor(p, None).unwrap(), 1e-15);
        assert_eq!(coverage_factor(p, Some(f64::MAX)), coverage_factor(p, None));
    }
    let nan = f64::NAN;
    for (p, nu) in [(0.4999, 5.0), (0.99991, 5.0), (nan, 5.0), (0.95, 0.999), (0.95, nan), (0.95, f64::INFINITY)] {
        assert!(coverage_factor(p, Some(nu)).is_err(), "{p} {nu}");
    }
}

// ------------------------------------------------------------------ acceptance criteria

fn check_outputs(name: &str, got: &LpuResult) {
    let expected = json("expected.json");
    let want = arr(get(get(&expected, "outputs"), name));
    assert_eq!(want.len(), got.outputs.len());
    for (w, g) in want.iter().zip(&got.outputs) {
        assert_eq!(text(get(w, "id")), g.id);
        near(g.y, num(get(w, "y")), 1e-14);
        near(g.u_c, num(get(w, "u_c")), 1e-14);
        near(g.u_expanded, g.k * num(get(w, "u_c")), 1e-14);
        let c = arr(get(w, "sensitivities"));
        assert_eq!(c.len(), g.sensitivities.len());
        for (w, g) in c.iter().zip(&g.sensitivities) {
            assert!((num(w) - g).abs() <= 1e-14, "{} {g}", num(w));
        }
    }
}

/// AC-1, REQ-001 to REQ-003.
#[test]
fn ac1_gauge_block() {
    let got = run(&fixture("gauge_block.json"), &[], &LpuProfile::DEFAULT).unwrap();
    check_outputs("gauge_block.json", &got);
    let o = &got.outputs[0];
    assert_eq!((o.k, o.nu_eff, o.u_expanded), (2.0, None, 2.0 * o.u_c));
    // By hand: 25^2 + 5.8^2 + 40^2 / 12 + 4^2 + 3^2 - 2 * 0.5 * 4 * 3 nm^2.
    near(o.u_c, (625.0 + 33.64 + 1600.0 / 12.0 + 16.0 + 9.0 - 12.0f64).sqrt() * 1e-9, 1e-14);
    assert!(got.no_kink_in_reach() && !o.cancelled && !o.group_dof);
}

/// REQ-001 over a graph: operators that share inputs, several outputs, an order that is not that
/// of the IDs, and two groups of correlated inputs.
#[test]
fn network_matches_exact_arithmetic() {
    check_outputs("network.json", &run(&fixture("network.json"), &[], &LpuProfile::DEFAULT).unwrap());
}

/// AC-2.
#[test]
fn ac2_welch_satterthwaite() {
    let expected = json("ws_expected.json");
    for name in ["gauge_block.json", "network.json"] {
        let e = get(&expected, name);
        let dof: Vec<(&str, f64)> = arr(get(e, "dof")).iter().map(|d| (text(&arr(d)[0]), num(&arr(d)[1]))).collect();
        for (p, key) in [(0.95, "k_95"), (0.99, "k_99")] {
            let got = run(&fixture(name), &dof, &welch(p)).unwrap();
            check_outputs(name, &got);
            for (w, g) in arr(get(e, "outputs")).iter().zip(&got.outputs) {
                let Some(Dof::Finite(nu)) = g.nu_eff else { panic!("{g:?}") };
                near(nu, num(get(w, "nu_eff")), 1e-12);
                near(g.k, num(get(w, key)), 1e-12);
                assert_eq!(g.group_dof, text(get(w, "group_dof")) == "1", "{name} {}", g.id);
            }
        }
    }
}

/// AC-3: `diff` is a type-A input.
#[test]
fn ac3_dof_missing() {
    let m = fixture("gauge_block.json");
    let e = run(&m, &[("block", 18.0)], &LpuProfile::WELCH_SATTERTHWAITE).unwrap_err();
    assert_eq!((e.code(), e.to_string().as_str()), ("dof_missing", "dof_missing: diff"));
    // The others may be unknown: they count as exactly known.
    let got = run(&m, &[("diff", 24.0)], &LpuProfile::WELCH_SATTERTHWAITE).unwrap();
    let u = got.outputs[0].u_c;
    let Some(Dof::Finite(nu)) = got.outputs[0].nu_eff else { panic!() };
    near(nu, 24.0 * (u / 5.8e-9).powi(4), 1e-12);
    // A fixed k does not need them.
    assert!(run(&m, &[], &LpuProfile::DEFAULT).is_ok());
    // Nor does an input get away without them as the member of a group.
    let mean = input("a", InputSourceKind::TypeADataset, Distribution::normal(q(0.0), q(1.0)).unwrap());
    let m = sum(vec![mean, normal("b", 0.0, 1.0)], &[1.0, 1.0], &[&[1.0, 0.5], &[0.5, 1.0]]);
    let e = run(&m, &[("b", 5.0)], &LpuProfile::WELCH_SATTERTHWAITE).unwrap_err();
    assert_eq!(e.to_string(), "dof_missing: a");
}

/// AC-4: the kink is in an intermediate value, 1e-7 m away at u = 1e-6 m.
#[test]
fn ac4_kink_in_reach() {
    let m = fixture("abs_diff.json");
    let got = run(&m, &[], &LpuProfile::DEFAULT).unwrap();
    assert!(!got.no_kink_in_reach());
    let k = &got.kinks[0];
    assert_eq!((got.kinks.len(), k.operator.as_str(), k.component, k.margin), (1, "size", 0, 1e-7));
    near(k.u, 1e-6, 1e-15);
    near(got.outputs[0].u_c, 1e-6, 1e-15);
    // Reached only if the margin is below factor * u.
    assert!(got.outputs[0].kink_in_reach);
    let with = |kink_factor| {
        let p = LpuProfile { kink_factor, ..LpuProfile::DEFAULT };
        let got = run(&one(vec![normal("a", -0.5, 0.25)], ABS, nothing(), &[]), &[], &p).unwrap();
        assert_eq!(got.no_kink_in_reach(), !got.outputs[0].kink_in_reach);
        got.no_kink_in_reach()
    };
    assert!(with(1.0) && with(1.999) && with(2.0) && !with(2.001));
    // A kink in an input itself. At the limit exactly it is not in reach.
    let direct =
        |mu: f64| run(&one(vec![normal("a", mu, 0.25)], ABS, nothing(), &[]), &[], &LpuProfile::DEFAULT).unwrap();
    assert!(direct(-0.75).no_kink_in_reach());
    let hit = direct(-0.5);
    assert_eq!((hit.kinks[0].margin, hit.kinks[0].u, hit.outputs[0].sensitivities[0]), (0.5, 0.25, -1.0));
}

/// `y`, twice the size of `a - b`, beside `total`, which is `a + b` and does not depend on `abs`.
fn gap(inputs: [InputNode; 2], rho: f64) -> ValidModel {
    let mut both = op("minus", LINEAR, factors(&[1.0, -1.0]), 2);
    both.ports_out.push(OutPort { name: "y1".into(), quantity_kind: "length".into(), unit: M });
    let Json::Obj(members) = &mut both.params else { panic!() };
    let Json::Arr(rows) = &mut members[0].1 else { panic!() };
    rows.push(Json::Arr(vec![Json::Str(format!("{:016x}", 1f64.to_bits())); 2]));
    let mut outputs = output_y();
    outputs.insert(0, OutputNode { id: "total".into(), ..outputs[0].clone() });
    let edges = vec![
        edge(("a", "value"), ("minus", "x")),
        edge(("b", "value"), ("minus", "x")),
        edge(("minus", "y0"), ("size", "x")),
        edge(("size", "y0"), ("twice", "x")),
        edge(("twice", "y0"), ("y", "value")),
        edge(("minus", "y1"), ("unit", "x")),
        edge(("unit", "y0"), ("total", "value")),
    ];
    // `unit` is evaluated after `size`.
    let [twice, unit] = [("twice", 2.0), ("unit", 1.0)].map(|(id, c)| op(id, LINEAR, factors(&[c]), 1));
    let operators = vec![both, op("size", ABS, nothing(), 1), twice, unit];
    let matrix = vec![vec![1.0, rho], vec![rho, 1.0]];
    let correlations = vec![CorrelationGroup { inputs: vec!["a".into(), "b".into()], matrix }];
    let (name, semver) = ("gap".into(), "1.0.0".into());
    let parts = ModelParts { name, semver, inputs: inputs.into(), operators, outputs, edges, correlations };
    valid(&UncertaintyModel::new(parts).unwrap())
}

/// REQ-004: the uncertainty of the value with the kink has the correlations in it, and only the
/// outputs behind the kink are marked.
#[test]
fn a_kink_behind_correlated_inputs() {
    for (rho, hit) in [(0.0, true), (0.9, false), (-0.9, true)] {
        let m = gap([normal("a", 3.0, 1.0), normal("b", 0.0, 1.0)], rho);
        // The margin is 3: in reach of 3 u for u = sqrt(2), not for sqrt(0.2).
        let got = run(&m, &[], &LpuProfile::DEFAULT).unwrap();
        assert_eq!(got.kinks.len(), usize::from(hit), "{rho}");
        let marked: Vec<(&str, bool)> = got.outputs.iter().map(|o| (o.id.as_str(), o.kink_in_reach)).collect();
        assert_eq!(marked, [("total", false), ("y", hit)], "{rho}");
        if hit {
            near(got.kinks[0].u, (2.0 - 2.0 * rho).sqrt(), 1e-15);
        }
    }
}

/// Whether a kink is in reach does not depend on how `k` is chosen: a scaled-t input counts with
/// its standard deviation, 1.73 here, and not with its scale.
#[test]
fn a_kink_near_a_mean_of_few_readings() {
    let d = Distribution::scaled_t(q(4.0), q(1.0), Quantity::new(3.0, UnitCode::One)).unwrap();
    let x = || input("a", InputSourceKind::TypeADataset, d);
    for p in [LpuProfile::DEFAULT, LpuProfile::WELCH_SATTERTHWAITE] {
        let direct = run(&one(vec![x()], ABS, nothing(), &[]), &[], &p).unwrap();
        near(direct.kinks[0].u, 3f64.sqrt(), 1e-15);
        // The same in a value that is computed from it.
        let m = gap([x(), normal("b", 0.0, 1e-3)], 0.0);
        near(run(&m, &[], &p).unwrap().kinks[0].u, (3.0 + 1e-6f64).sqrt(), 1e-15);
    }
}

/// AC-5 within one target: the bytes are the same for any order of the nodes, and the pins hold.
#[test]
fn ac5_bytes() {
    let mut text = String::from(
        "# UNC.PROP.LPU.COMB bit pins: crate output, regenerate with UNC_LPU_COMB_PRINT_BITS=1\n\
         # case sha256 of LpuResult::canonical_json\n",
    );
    let network = fixture("network.json");
    let mut parts = network.model().parts().clone();
    parts.inputs.reverse();
    parts.operators.reverse();
    parts.edges.reverse();
    let shuffled = valid(&UncertaintyModel::new(parts).unwrap());
    let dof = [("x1", 9.0), ("x5", 3.0)];
    let bytes = |m: &ValidModel, dof: &[(&str, f64)], p: &LpuProfile| run(m, dof, p).unwrap().canonical_json().unwrap();
    for (name, p) in [("fixed", LpuProfile::DEFAULT), ("welch", welch(0.95))] {
        assert_eq!(bytes(&network, &dof, &p), bytes(&shuffled, &dof, &p));
        text += &format!("network_{name} {}\n", sha256_digest(&bytes(&network, &dof, &p)).as_str());
    }
    for name in ["gauge_block", "abs_diff"] {
        let got = bytes(&fixture(&format!("{name}.json")), &[], &LpuProfile::DEFAULT);
        text += &format!("{name}_fixed {}\n", sha256_digest(&got).as_str());
    }
    if std::env::var_os("UNC_LPU_COMB_PRINT_BITS").is_some() {
        std::fs::write(format!("{FIX}crate_bits.txt"), &text).unwrap();
    }
    assert_eq!(text, String::from_utf8(read("crate_bits.txt")).unwrap());
}

// ------------------------------------------------------------------ rules

#[test]
fn canonical_form() {
    let m = sum(vec![normal("a", 1.0, 3.0), normal("b", 0.5, 4.0)], &[1.0, -1.0], &[]);
    let got = run(&m, &[], &LpuProfile::DEFAULT).unwrap();
    let h = |x: f64| format!("{:016x}", x.to_bits());
    let covariance =
        format!(r#"{{"groups":[],"u":[{{"input":"a","u":"{}"}},{{"input":"b","u":"{}"}}]}}"#, h(3.0), h(4.0));
    let want = [
        format!(r#"{{"algorithm":"{ALGORITHM_ID}","covariance":"{}","#, sha256_digest(covariance.as_bytes()).as_str()),
        format!(r#""flags":[],"model":"{}","outputs":[{{"id":"y","k":"{}","#, m.model().digest().as_str(), h(2.0)),
        format!(r#""nu_eff":"absent","sensitivities":["{}","{}"],"u_c":"{}","#, h(1.0), h(-1.0), h(5.0)),
        format!(r#""u_expanded":"{}","unit":"si:m","y":"{}"}}],"#, h(10.0), h(0.5)),
        format!(r#""profile":{{"k":"{}","k_mode":"fixed","kink_factor":"{}","#, h(2.0), h(3.0)),
        r#""version":"lpu-profile@1"}}"#.to_owned(),
    ]
    .concat();
    assert_eq!(String::from_utf8(got.canonical_json().unwrap()).unwrap(), want);

    // The flags and the other profile.
    let mut r = run(&fixture("abs_diff.json"), &[], &welch(0.95)).unwrap();
    (r.outputs[0].cancelled, r.outputs[0].dof_floor, r.outputs[0].group_dof) = (true, true, true);
    let text = String::from_utf8(r.canonical_json().unwrap()).unwrap();
    let kink = format!(
        r#""flags":[{{"code":"lpu_not_applicable","component":"0","margin":"{}","operator":"size","u":"{}"}},"#,
        h(1e-7),
        h(r.kinks[0].u)
    );
    let others = ["cancelled", "dof_floor", "group_dof", "kink_in_reach"];
    let others = others.map(|code| format!(r#"{{"code":"{code}","output":"gap"}}"#)).join(",");
    assert!(text.contains(&(kink + &others + "]")), "{text}");
    assert!(text.contains(r#""nu_eff":"infinite""#), "{text}");
    let p = format!(r#""k_mode":"welch_satterthwaite","kink_factor":"{}","p":"{}""#, h(3.0), h(0.95));
    assert!(text.contains(&p), "{text}");
}

/// Groups enter the covariance digest, and so does every number.
#[test]
fn covariance_digest() {
    let digest = |u: f64, rho: &[&[f64]]| {
        let m = sum(vec![normal("a", 0.0, 1.0), normal("b", 0.0, u)], &[1.0, 1.0], rho);
        run(&m, &[], &LpuProfile::DEFAULT).unwrap().covariance_digest
    };
    let all = [
        digest(1.0, &[]),
        digest(2.0, &[]),
        digest(1.0, &[&[1.0, 0.5], &[0.5, 1.0]]),
        digest(1.0, &[&[1.0, 0.25], &[0.25, 1.0]]),
    ];
    for (i, a) in all.iter().enumerate() {
        assert!(all.iter().skip(i + 1).all(|b| a != b), "{i}");
    }
    // The degrees of freedom are in it where they count.
    let m = sum(vec![normal("a", 0.0, 1.0)], &[1.0], &[]);
    let of = |dof: &[(&str, f64)], p| run(&m, dof, &p).unwrap().covariance_digest;
    let (d, w) = (LpuProfile::DEFAULT, LpuProfile::WELCH_SATTERTHWAITE);
    assert_eq!(of(&[("a", 4.0)], d), of(&[], d));
    assert_eq!(of(&[], w), of(&[], d));
    assert!(of(&[("a", 4.0)], w) != of(&[("a", 5.0)], w) && of(&[("a", 4.0)], w) != of(&[], w));
    let h = |x: f64| format!("{:016x}", x.to_bits());
    let text = format!(r#"{{"groups":[],"u":[{{"input":"a","nu":"{}","u":"{}"}}]}}"#, h(4.0), h(1.0));
    assert_eq!(of(&[("a", 4.0)], w), sha256_digest(text.as_bytes()));
}

/// The engine evaluates each operator once, at the estimates.
#[test]
fn one_evaluation() {
    let kernel = Kernel::new("");
    kernel.run(&fixture("abs_diff.json"), &[], &LpuProfile::DEFAULT).unwrap();
    assert_eq!(*kernel.calls.borrow(), [vec![1e-7, 0.0], vec![1e-7]]);
    kernel.calls.borrow_mut().clear();
    kernel.run(&fixture("network.json"), &[], &LpuProfile::DEFAULT).unwrap();
    assert_eq!(kernel.calls.borrow().len(), 5);
}

/// A product: the sensitivities are those at the estimates.
#[test]
fn sensitivities_at_the_estimates() {
    let m = one(vec![normal("a", 3.0, 0.1), normal("b", -5.0, 0.2)], PRODUCT, nothing(), &[]);
    let o = run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs.remove(0);
    assert_eq!((o.y, o.sensitivities.as_slice()), (-15.0, [-5.0, 3.0].as_slice()));
    near(o.u_c, 0.5f64.hypot(0.6), 1e-15);
}

/// Rules 6 and 7.
#[test]
fn correlated_inputs_that_cancel() {
    let two = |u: [f64; 2], c: [f64; 2], r: f64| {
        let m = sum(vec![normal("a", 0.0, u[0]), normal("b", 0.0, u[1])], &c, &[&[1.0, r], &[r, 1.0]]);
        run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs.remove(0)
    };
    // Fully correlated and equal: nothing is left, but the matrix only says so to 2e-12 of the
    // squares, and the uncertainty is that limit and not zero.
    for (c, r) in [([1.0, -1.0], 1.0), ([1.0, 1.0], -1.0)] {
        let o = two([0.1, 0.1], c, r);
        near(o.u_c, (2e-12 * 0.02f64).sqrt(), 1e-14);
        near(o.u_expanded, 2.0 * o.u_c, 1e-15);
        assert!(o.cancelled);
    }
    // The difference of the two is what is left, to the last digits.
    let o = two([0.1, 0.1001], [1.0, -1.0], 1.0);
    near(o.u_c, 0.1001 - 0.1, 1e-14);
    assert!(!o.cancelled);
    near(two([0.1, 0.3], [1.0, 1.0], 1.0).u_c, 0.4, 1e-15);
    // Less than the matrix can tell: 2e-12 of the squares.
    let o = two([1.0, 1.0 + 1e-6], [1.0, -1.0], 1.0);
    assert!(o.cancelled && o.u_c > 1.99e-6 && o.u_c < 2.01e-6);
    assert!(!two([1.0, 1.0 + 3e-6], [1.0, -1.0], 1.0).cancelled);
    // Inputs of any size.
    for scale in [1e-150, 1e150] {
        near(two([3.0 * scale, 4.0 * scale], [1.0, 1.0], 0.0).u_c, 5.0 * scale, 1e-15);
        near(two([3.0 * scale, 4.0 * scale], [1.0, 1.0], 1.0).u_c, 7.0 * scale, 1e-15);
    }
    // Inputs of another distribution.
    let rect = input("a", InputSourceKind::Declared, Distribution::rect(q(-3.0), q(3.0)).unwrap());
    let m = sum(vec![rect, normal("b", 0.0, 1.0)], &[1.0, 1.0], &[&[1.0, 0.5], &[0.5, 1.0]]);
    near(run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs[0].u_c, (3.0 + 1.0 + 3f64.sqrt()).sqrt(), 1e-15);
}

/// A matrix with an eigenvalue a little below zero, which the model check accepts, cannot give
/// a negative variance.
#[test]
fn barely_indefinite() {
    // Three inputs with rho = -1/2 each: the sum has no variance, and -1/2 - 1e-13 gives -6e-13.
    let r = -0.5 - 1e-13;
    let m = sum(
        vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0), normal("c", 0.0, 1.0)],
        &[1.0, 1.0, 1.0],
        &[&[1.0, r, r], &[r, 1.0, r], &[r, r, 1.0]],
    );
    let o = run(&m, &[("a", 4.0)], &LpuProfile::WELCH_SATTERTHWAITE).unwrap().outputs.remove(0);
    near(o.u_c, 3e-6, 1e-14);
    assert_eq!((o.cancelled, o.nu_eff), (true, Some(Dof::Finite(4.0))));
}

/// An output that does not depend on the input.
#[test]
fn no_sensitivity() {
    let m = sum(vec![student("a", 1.0, 3.0)], &[0.0], &[]);
    let o = run(&m, &[], &LpuProfile::WELCH_SATTERTHWAITE).unwrap().outputs.remove(0);
    assert_eq!((o.u_c, o.cancelled, o.nu_eff, o.sensitivities[0].to_bits()), (0.0, false, Some(Dof::Infinite), 0));
}

/// Rules 2, 3 and 9.
#[test]
fn degrees_of_freedom() {
    // A single mean of 6 readings gives back its own 5 degrees of freedom, and U = t s.
    let m = sum(vec![student("a", 0.2, 5.0)], &[1.0], &[]);
    let o = run(&m, &[], &LpuProfile::WELCH_SATTERTHWAITE).unwrap().outputs.remove(0);
    let Some(Dof::Finite(nu)) = o.nu_eff else { panic!() };
    near(nu, 5.0, 1e-14);
    near(o.u_c, 0.2, 1e-15);
    near(o.u_expanded, 0.2 * 2.570_581_835_636_314, 1e-12);
    // With a fixed k the standard deviation of the distribution counts.
    near(run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs[0].u_c, 0.2 * (5.0f64 / 3.0).sqrt(), 1e-15);

    // A group of inputs is one part with the smallest degrees of freedom. Here a and b have the
    // variance 3 together, and c has 1.
    let group = |dof: &[(&str, f64)], b: f64| {
        let m = sum(
            vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0), normal("c", 0.0, 2.0)],
            &[1.0, b, 0.5],
            &[&[1.0, 0.5], &[0.5, 1.0]],
        );
        run(&m, dof, &LpuProfile::WELCH_SATTERTHWAITE).unwrap().outputs.remove(0)
    };
    let alone = 6.0 * 16.0 / 9.0;
    for (dof, want, flag) in [
        (vec![("a", 6.0), ("b", 6.0)], Some(alone), false),
        (vec![("a", 9.0), ("b", 6.0)], Some(alone), true),
        (vec![("b", 6.0)], Some(alone), true),
        (vec![("a", 6.0), ("b", 6.0), ("c", 2.0)], Some(16.0 / (9.0 / 6.0 + 1.0 / 2.0)), false),
        (vec![], None, false),
    ] {
        let o = group(&dof, 1.0);
        match (o.nu_eff, want) {
            (Some(Dof::Finite(nu)), Some(want)) => near(nu, want, 1e-14),
            (Some(Dof::Infinite), None) => near(o.k, 1.959_963_984_540_054, 1e-14),
            other => panic!("{other:?}"),
        }
        assert_eq!(o.group_dof, flag, "{dof:?}");
    }
    // A member that the output does not depend on does not count.
    let o = group(&[("a", 9.0), ("b", 2.0)], 0.0);
    let Some(Dof::Finite(nu)) = o.nu_eff else { panic!() };
    near(nu, 9.0 * 4.0, 1e-14);
    assert!(!o.group_dof);
    // Parts of a group that work against each other. If the two uncertainties were found apart
    // from each other, their errors do not cancel as the parts do: with `a_i` of 0.55 and -0.2 and
    // a variance of 0.35, the share is (0.75 / 0.35)^2.
    let against = |nu: f64, rho: f64| {
        let two = vec![normal("a", 0.0, 1.0), normal("b", 0.0, 0.5)];
        let m = sum(two, &[1.0, 1.0], &[&[1.0, rho], &[rho, 1.0]]);
        let o = run(&m, &[("a", nu), ("b", nu)], &LpuProfile::WELCH_SATTERTHWAITE).unwrap().outputs.remove(0);
        let Some(Dof::Finite(nu)) = o.nu_eff else { panic!() };
        near(o.u_c, (1.25 + rho).sqrt(), 1e-14);
        (nu, o.k, o.group_dof, o.dof_floor)
    };
    let (nu, _, bound, floor) = against(20.0, -0.9);
    near(nu, 20.0 * (0.35f64 / 0.75).powi(2), 1e-14);
    assert!(bound && !floor);
    // For few of them the bound is below 1, where there is no k.
    let (nu, k, bound, floor) = against(2.0, -0.9);
    near(k, 12.706_204_736_174_7, 1e-12);
    assert!(nu == 1.0 && bound && floor);
    // Both parts on one side: exact. The second is (0.25 - 0.2) here, so still not negative.
    for rho in [0.9, -0.4] {
        let (nu, _, bound, floor) = against(2.0, rho);
        near(nu, 2.0, 1e-14);
        assert!(!bound && !floor);
    }
    // A fixed k does not look at them, and has none of the flags.
    let two = vec![normal("a", 0.0, 1.0), normal("b", 0.0, 0.5)];
    let m = sum(two, &[1.0, 1.0], &[&[1.0, -0.9], &[-0.9, 1.0]]);
    let o = run(&m, &[("a", 2.0), ("b", 3.0)], &LpuProfile::DEFAULT).unwrap().outputs.remove(0);
    assert_eq!((o.nu_eff, o.dof_floor, o.group_dof), (None, false, false));
    let m = sum(vec![normal("a", 0.0, 1.0)], &[1.0], &[]);
    assert_eq!(run(&m, &[("a", 3.0)], &LpuProfile::DEFAULT).unwrap().outputs[0].nu_eff, None);
}

#[test]
fn refusals() {
    let m = sum(vec![normal("a", 0.0, 1.0), student("b", 1.0, 5.0)], &[1.0, 1.0], &[]);
    let code = |dof: &[(&str, f64)], p: &LpuProfile| run(&m, dof, p).unwrap_err().to_string();
    let d = LpuProfile::DEFAULT;
    for (dof, want) in [
        (vec![("a", 0.5)], "invalid_dof: a: range"),
        (vec![("a", f64::NAN)], "invalid_dof: a: range"),
        (vec![("a", f64::INFINITY)], "invalid_dof: a: range"),
        (vec![("z", 5.0)], "invalid_dof: z: unknown_input"),
        (vec![("a", 5.0), ("a", 5.0)], "invalid_dof: a: duplicate"),
        (vec![("b", 6.0)], "invalid_dof: b: conflict"),
    ] {
        assert_eq!(code(&dof, &d), want);
    }
    assert!(run(&m, &[("a", 1.0), ("b", 5.0)], &d).is_ok());

    for k in [0.0, -1.0, 0.999, 100.1, f64::NAN, f64::INFINITY] {
        assert_eq!(code(&[], &LpuProfile { k_mode: KMode::Fixed { k }, ..d }), "invalid_profile: k");
    }
    for p in [0.4999, 0.99991, f64::NAN] {
        assert_eq!(code(&[], &welch(p)), "invalid_profile: p");
    }
    for kink_factor in [-0.1, 0.0, 0.999, 1000.1, f64::NAN] {
        assert_eq!(code(&[], &LpuProfile { kink_factor, ..d }), "invalid_profile: kink_factor");
    }

    let e = Kernel::new(LINEAR).run(&m, &[], &d).unwrap_err();
    assert_eq!((e.code(), e.to_string().as_str()), ("no_derivative", "f: no_derivative: test.lpu.linear@1.0.0"));

    let broken = one(vec![normal("a", 0.0, 1.0)], FAIL, nothing(), &[]);
    let e = run(&broken, &[], &d).unwrap_err();
    assert_eq!(e.to_string(), "operator_failed: algorithm_failed: no_such_shape");

    // Another kernel than that of the manifest.
    let mut kernel = Kernel::new("");
    let other = AlgorithmTable::new(Vec::new(), CardRegistry::new(Vec::new()).unwrap()).unwrap();
    kernel.table = other.with_manifest_core_digest(sha256_digest(b"another"));
    assert_eq!(kernel.run(&m, &[], &d).unwrap_err().code(), "provenance");

    // Too large for a double.
    let big = sum(vec![normal("a", 0.0, 1e150)], &[1e200], &[]);
    assert_eq!(run(&big, &[], &d).unwrap_err().code(), "numeric");
    // Too small, which must not look like no uncertainty.
    let tiny = |u: f64, c: f64| run(&sum(vec![normal("a", 0.0, u)], &[c], &[]), &[], &d);
    for (u, c) in [(1e-200, 1e-200), (3.3e-300, 1.1e-17), (1e-151, 1.0)] {
        assert_eq!(tiny(u, c).unwrap_err().code(), "numeric", "{u} {c}");
    }
    near(tiny(1e-75, 1e-75).unwrap().outputs[0].u_c, 1e-150, 1e-15);
}

/// A sensitivity that is lost in the product of two small derivatives is an error too.
#[test]
fn a_chain_that_underflows() {
    let edges =
        vec![edge(("a", "value"), ("f", "x")), edge(("f", "y0"), ("g", "x")), edge(("g", "y0"), ("y", "value"))];
    let of = |c: f64| {
        let parts = ModelParts {
            name: "chain".into(),
            semver: "1.0.0".into(),
            inputs: vec![normal("a", 1.0, 1.0)],
            operators: vec![op("f", LINEAR, factors(&[c]), 1), op("g", LINEAR, factors(&[c]), 1)],
            outputs: output_y(),
            edges: edges.clone(),
            correlations: Vec::new(),
        };
        run(&valid(&UncertaintyModel::new(parts).unwrap()), &[], &LpuProfile::DEFAULT)
    };
    assert_eq!(of(1e-200).unwrap_err().code(), "numeric");
    assert_eq!(of(0.0).unwrap().outputs[0].u_c, 0.0);
    near(of(1e-50).unwrap().outputs[0].u_c, 1e-100, 1e-15);
}

/// The limit of rule 7 grows with the size of the group, and products of correlated parts keep
/// the digits that are left after they cancel.
#[test]
fn the_limit_and_the_digits_of_cancelling() {
    let of = |rho: f64, c: f64| {
        let m = sum(vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0)], &[1.0, -c], &[&[1.0, rho], &[rho, 1.0]]);
        run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs.remove(0)
    };
    // v is 2 (1 - rho), the sum of the squares 2, the limit for two inputs 2e-12 of it.
    assert_eq!((of(1.0 - 1.5e-12, 1.0).cancelled, of(1.0 - 2.5e-12, 1.0).cancelled), (true, false));
    let (rho, c) = (1.0 - 1e-10, 1.0 - 3e-6);
    let (short, apart) = (1.0 - c, 1.0 - rho);
    near(of(rho, c).u_c, (short * short + 2.0 * c * apart).sqrt(), 1e-14);
}

/// What is left of parts that cancel has the smallest degrees of freedom there are.
#[test]
fn degrees_of_freedom_of_cancelled_parts() {
    let m = sum(vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0)], &[1.0, -1.0], &[&[1.0, 1.0], &[1.0, 1.0]]);
    let got = run(&m, &[("a", 6.0), ("b", 4.0)], &welch(0.95)).unwrap().outputs.remove(0);
    assert_eq!((got.nu_eff, got.cancelled), (Some(Dof::Finite(4.0)), true));
    near(got.u_c, 2e-6, 1e-14);
    let got = run(&m, &[], &welch(0.95)).unwrap().outputs.remove(0);
    assert_eq!((got.nu_eff, got.cancelled), (Some(Dof::Infinite), true));
}

/// Zero has one sign.
#[test]
fn negative_zero() {
    let m = one(vec![normal("a", -1.0, 1.0), normal("b", 0.0, 1.0)], PRODUCT, nothing(), &[]);
    let got = run(&m, &[], &LpuProfile::DEFAULT).unwrap().outputs.remove(0);
    assert_eq!((got.y.to_bits(), got.u_c), (0, 1.0));
}

/// A profile that is not valid is refused before anything is evaluated, by both functions.
#[test]
fn the_profile_comes_first() {
    let m = sum(vec![normal("a", 0.0, 1.0)], &[1.0], &[]);
    let bad = LpuProfile { kink_factor: -1.0, ..LpuProfile::DEFAULT };
    let kernel = Kernel::new("");
    assert_eq!(kernel.run(&m, &[], &bad).unwrap_err().code(), "invalid_profile");
    assert!(kernel.calls.borrow().is_empty());
    assert_eq!(combine(&m, &[0.0, 0.0], &kernel.tangents, &[], &bad).unwrap_err().code(), "invalid_profile");
}

/// `combine` takes one finite value per slot.
#[test]
fn values_of_the_wrong_shape() {
    let m = sum(vec![normal("a", 0.0, 1.0)], &[1.0], &[]);
    let t = Kernel::new("").tangents;
    let code = |v: &[f64]| combine(&m, v, &t, &[], &LpuProfile::DEFAULT).map_err(|e| e.code().to_owned());
    assert!(code(&[0.0, 0.0]).is_ok());
    for v in [vec![], vec![0.0], vec![0.0; 3], vec![0.0, f64::NAN], vec![f64::INFINITY, 0.0]] {
        assert_eq!(code(&v).unwrap_err(), "values");
    }
}

/// `steps` operators in a row behind the sum of `n` inputs. With `twice`, an operator at the end
/// takes the values of all of them in both of its ports.
fn chain_of(n: usize, steps: usize, twice: bool) -> ValidModel {
    let inputs: Vec<InputNode> = (0..n).map(|i| normal(&format!("x{i:04}"), 1.0, 1e-3)).collect();
    // An operator takes at most 4096 values, so `half` adds up the first half of them.
    let h = n / 2;
    let mut edges = vec![edge(("half", "y0"), ("s0000", "x"))];
    for (i, x) in inputs.iter().enumerate() {
        edges.push(edge((&x.id, "value"), (if i < h { "half" } else { "s0000" }, "x")));
    }
    let adder = |id: &str, n: usize| op(id, LINEAR, factors(&vec![1.0; n]), u32::try_from(n).unwrap());
    let mut operators = vec![adder("half", h), adder("s0000", n - h + 1)];
    for k in 1..steps {
        let (last, id) = (format!("s{:04}", k - 1), format!("s{k:04}"));
        edges.push(edge((&last, "y0"), (&id, "x")));
        operators.push(op(&id, LINEAR, factors(&[1.0]), 1));
    }
    let mut end = format!("s{:04}", steps - 1);
    if twice {
        let mut all = op("t", LINEAR2, factors(&vec![1.0; 2 * steps]), u32::try_from(steps).unwrap());
        all.ports_in.push(InPort { name: "z".into(), ..all.ports_in[0].clone() });
        for k in 0..steps {
            edges.extend(["x", "z"].map(|port| edge((&format!("s{k:04}"), "y0"), ("t", port))));
        }
        operators.push(all);
        end = "t".into();
    }
    edges.push(edge((&end, "y0"), ("y", "value")));
    let (name, semver, correlations) = ("long".into(), "1.0.0".into(), Vec::new());
    let parts = ModelParts { name, semver, inputs, operators, outputs: output_y(), edges, correlations };
    valid(&UncertaintyModel::new(parts).unwrap())
}

/// More sensitivities than are kept, and more than are added up in one sum.
#[test]
fn too_large() {
    let of = |m: ValidModel| run(&m, &[], &LpuProfile::DEFAULT);
    assert_eq!(of(chain_of(8000, 2098, false)).unwrap_err().code(), "too_large");
    // 1049 rows of 8000 are kept, and twice that is the sum.
    assert_eq!(of(chain_of(8000, 1049, true)).unwrap_err().code(), "too_large");
    near(of(chain_of(16, 9, true)).unwrap().outputs[0].u_c, 18.0 * 4e-3, 1e-14);
}

/// The size the spec asks for: 30 000 inputs and 20 operators. The time is printed and not
/// tested, because that of a test build says little.
#[test]
fn many_inputs() {
    let n = 30_000;
    let inputs: Vec<InputNode> = (0..n).map(|i| normal(&format!("x{i:05}"), 1.0, 1e-3)).collect();
    let (mut operators, mut edges) = (Vec::new(), Vec::new());
    for g in 0..19 {
        let (from, to) = (g * n / 19, (g + 1) * n / 19);
        let id = format!("g{g:02}");
        edges.extend((from..to).map(|i| edge((&inputs[i].id, "value"), (&id, "x"))));
        edges.push(edge((&id, "y0"), ("total", "x")));
        operators.push(op(&id, LINEAR, factors(&vec![1.0; to - from]), u32::try_from(to - from).unwrap()));
    }
    operators.push(op("total", LINEAR, factors(&[1.0; 19]), 19));
    edges.push(edge(("total", "y0"), ("y", "value")));
    let (name, semver, correlations) = ("wide".into(), "1.0.0".into(), Vec::new());
    let parts = ModelParts { name, semver, inputs, operators, outputs: output_y(), edges, correlations };
    let m = valid(&UncertaintyModel::new(parts).unwrap());
    let kernel = Kernel::new("");
    let start = std::time::Instant::now();
    let got = kernel.run(&m, &[], &LpuProfile::DEFAULT).unwrap();
    eprintln!("30 000 inputs: {:?}", start.elapsed());
    near(got.outputs[0].u_c, 3f64.sqrt() * 0.1, 1e-14);
    assert_eq!(got.outputs[0].y, 30_000.0);
}

#[test]
fn the_card() {
    let card = parse_card(include_str!("../cards/unc.prop.lpu@1.0.0.toml")).unwrap();
    assert_eq!(card.id.to_string(), ALGORITHM_ID);
}

// ------------------------------------------------------------------ given estimates

fn run_at(k: &Kernel, m: &ValidModel, estimates: &Estimates) -> Result<LpuResult, LpuError> {
    let engine = Engine { manifest: &k.manifest, kernel: &k.table, tangents: &k.tangents };
    propagate_lpu_at(m, &engine, estimates, &[], &LpuProfile::DEFAULT)
}

/// Without a mapped input no bit of a result changes, and it does not name estimates. An input that is mapped
/// to a value equal to its expectation gives the same numbers, and the result names the estimates.
#[test]
fn estimates_equal_to_the_means_change_nothing() {
    for m in [
        fixture("gauge_block.json"),
        fixture("network.json"),
        one(vec![normal("a", 3.0, 0.1), normal("b", 2.0, 0.2)], PRODUCT, nothing(), &[]),
        sum(vec![normal("a", 0.0, 1.0), student("b", 1.0, 5.0)], &[1.0, 2.0], &[]),
    ] {
        let k = Kernel::new("");
        let before = k.run(&m, &[], &LpuProfile::DEFAULT).unwrap();
        let means = Estimates::of_means(&m).unwrap();
        assert!(!means.is_mapped());
        for e in [means.clone(), Estimates::new(&m, &vec![None; means.values().len()]).unwrap()] {
            let at = run_at(&k, &m, &e).unwrap();
            assert_eq!((at.estimates.clone(), at.canonical_json().unwrap()), (None, before.canonical_json().unwrap()));
        }
        // The first input whose distribution can be mapped.
        let first = m.model().inputs().iter().position(|i| !i.distribution.ends_at_zero()).unwrap();
        let mut some = vec![None; means.values().len()];
        some[first] = Some(if means.values()[first] == 0.0 { -0.0 } else { means.values()[first] });
        let at = run_at(&k, &m, &Estimates::new(&m, &some).unwrap()).unwrap();
        assert_eq!((at.outputs.clone(), at.kinks.clone()), (before.outputs.clone(), before.kinks.clone()));
        assert_eq!(at.estimates.unwrap(), means.values());
    }
}

/// At other estimates a model gives what the model with these means gives, and it stays the stored one.
#[test]
fn other_estimates_are_like_other_means() {
    let k = Kernel::new("");
    let rho: &[&[f64]] = &[&[1.0, 0.5], &[0.5, 1.0]];
    let product = |a: f64, b: f64| one(vec![normal("a", a, 0.1), normal("b", b, 0.2)], PRODUCT, nothing(), rho);
    let both = |m: &ValidModel, a: f64, b: f64| Estimates::new(m, &[Some(a), Some(b)]).unwrap();
    let (stored, moved) = (product(0.0, 0.0), product(0.1, 7.3));
    let at = run_at(&k, &stored, &both(&stored, 0.1, 7.3)).unwrap();
    let want = k.run(&moved, &[], &LpuProfile::DEFAULT).unwrap();
    assert_eq!(at.outputs, want.outputs);
    assert_eq!(at.outputs[0].sensitivities, [7.3, 0.1]);
    let near_zero = k.run(&stored, &[], &LpuProfile::DEFAULT).unwrap();
    assert_eq!((at.model_digest, at.covariance_digest), (stored.model().digest(), near_zero.covariance_digest));
    assert_eq!(at.estimates.as_deref(), Some(&[0.1, 7.3][..]));
    let doc = String::from_utf8(at.canonical_json().unwrap()).unwrap();
    assert!(doc.contains(r#""estimates":["3fb999999999999a","401d333333333333"]"#), "{doc}");
    // Only one of them is mapped: all are named.
    let one_mapped = run_at(&k, &moved, &Estimates::new(&moved, &[None, Some(7.0)]).unwrap()).unwrap();
    assert_eq!(one_mapped.estimates.as_deref(), Some(&[0.1, 7.0][..]));

    // The nonlinearity is assessed at the same point: a product at zero is no straight line, and far from
    // zero it is one.
    let engine = Engine { manifest: &k.manifest, kernel: &k.table, tangents: &k.tangents };
    let assess = |m: &ValidModel, r: &LpuResult| assess_nonlinearity(m, &engine, r).unwrap().remove(0);
    let (a, b) = (assess(&stored, &at), assess(&moved, &want));
    assert_eq!((a.verdict, a.v1), (b.verdict, b.v1));
    near(a.v2, b.v2, 1e-12);
    let far = run_at(&k, &stored, &both(&stored, 100.0, 200.0)).unwrap();
    assert_eq!(assess(&stored, &far).verdict, NlinVerdict::LinearAdequate);
    assert_eq!(assess(&stored, &near_zero).verdict, NlinVerdict::UseMcm);
    // The other way round: a model that is fine where it was made is not where it is used.
    let made_far = product(100.0, 200.0);
    let used_at_zero = run_at(&k, &made_far, &both(&made_far, 0.0, 0.0)).unwrap();
    assert_eq!(assess(&made_far, &used_at_zero).verdict, NlinVerdict::UseMcm);

    // A distribution that is no normal one moves as a whole, also one that leans.
    let shape = |by: f64| {
        let tri = Distribution::tri(q(1.0 + by), q(4.0 + by), q(2.0 + by)).unwrap();
        one(vec![input("a", InputSourceKind::Declared, tri), normal("b", 2.0, 0.5)], PRODUCT, nothing(), &[])
    };
    let (stored, moved) = (shape(0.0), shape(8.0));
    let x = Estimates::of_means(&moved).unwrap().values()[0];
    let at = run_at(&k, &stored, &Estimates::new(&stored, &[Some(x), None]).unwrap()).unwrap();
    let want = k.run(&moved, &[], &LpuProfile::DEFAULT).unwrap();
    near(at.outputs[0].u_c, want.outputs[0].u_c, 1e-15);
    let (a, b) = (assess(&stored, &at), assess(&moved, &want));
    assert_eq!(a.verdict, b.verdict);
    near(a.sampled, b.sampled, 1e-12);
}

#[test]
fn estimates_that_are_refused() {
    let m = sum(vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0)], &[1.0, 1.0], &[]);
    let code = |m: &ValidModel, x: &[Option<f64>]| Estimates::new(m, x).unwrap_err().code();
    assert_eq!((code(&m, &[None]), code(&m, &[None; 3])), ("estimate_count", "estimate_count"));
    for bad in [f64::NAN, f64::INFINITY] {
        assert_eq!(code(&m, &[None, Some(bad)]), "estimate_not_finite");
    }
    let other = sum(vec![normal("a", 0.0, 2.0), normal("b", 0.0, 1.0)], &[1.0, 1.0], &[]);
    let e = run_at(&Kernel::new(""), &m, &Estimates::of_means(&other).unwrap()).unwrap_err();
    assert_eq!(e, LpuError::Comb(CombError::Values));

    // D-089 rule 5: an effect in one direction only. Not mapped, or with both ends off zero, it is fine.
    let one_unit = |x| Quantity::new(x, UnitCode::One);
    for (d, one_sided) in [
        (Distribution::rect(q(0.0), q(2.0)), true),
        (Distribution::rect(q(-2.0), q(0.0)), true),
        (Distribution::tri(q(0.0), q(2.0), q(0.5)), true),
        (Distribution::arcsine(q(0.0), q(2.0)), true),
        (Distribution::trap(q(-1.0), q(0.0), one_unit(0.5)), true),
        (Distribution::rect(q(-1.0), q(2.0)), false),
        (Distribution::rect(q(1e-300), q(2.0)), false),
        (Distribution::normal(q(0.0), q(2.0)), false),
    ] {
        let m = sum(vec![input("a", InputSourceKind::Declared, d.unwrap()), normal("b", 0.0, 1.0)], &[1.0, 1.0], &[]);
        assert!(Estimates::new(&m, &[None, Some(1.0)]).is_ok());
        let found = Estimates::new(&m, &[Some(1.0), None]).map_err(|e| e.code());
        assert_eq!(found.err(), one_sided.then_some("one_sided_distribution_mapped"));
    }
}
