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
use fid_kunc::prop::lpu::tan::{
    Kink, OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut, TangentTable,
};
use fid_kunc::prop::lpu::{combine, Dof, KMode, LpuProfile, LpuResult, ALGORITHM_ID};
use fid_kunc::prop::{propagate_lpu, Engine, LpuError};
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
    assert_eq!(rows, 60);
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
    let with = |kink_factor| run(&m, &[], &LpuProfile { kink_factor, ..LpuProfile::DEFAULT }).unwrap();
    assert!(with(0.0999).no_kink_in_reach() && !with(0.1001).no_kink_in_reach() && with(0.0).no_kink_in_reach());
    // A kink in an input itself. At the limit exactly it is not in reach.
    let direct =
        |mu: f64| run(&one(vec![normal("a", mu, 0.25)], ABS, nothing(), &[]), &[], &LpuProfile::DEFAULT).unwrap();
    assert!(direct(-0.75).no_kink_in_reach());
    let hit = direct(-0.5);
    assert_eq!((hit.kinks[0].margin, hit.kinks[0].u, hit.outputs[0].sensitivities[0]), (0.5, 0.25, -1.0));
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
    (r.outputs[0].cancelled, r.outputs[0].group_dof) = (true, true);
    let text = String::from_utf8(r.canonical_json().unwrap()).unwrap();
    let kink = format!(
        r#""flags":[{{"code":"lpu_not_applicable","component":"0","margin":"{}","operator":"size","u":"{}"}},"#,
        h(1e-7),
        h(r.kinks[0].u)
    );
    let others = r#"{"code":"cancelled","output":"gap"},{"code":"group_dof","output":"gap"}]"#;
    assert!(text.contains(&(kink + others)), "{text}");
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
    // Fully correlated: the difference of the two is what is left, to the last digits.
    let o = two([0.1, 0.1], [1.0, -1.0], 1.0);
    assert_eq!((o.u_c, o.u_expanded, o.cancelled), (0.0, 0.0, true));
    let o = two([0.1, 0.1], [1.0, 1.0], -1.0);
    assert_eq!((o.u_c, o.cancelled), (0.0, true));
    let o = two([0.1, 0.1001], [1.0, -1.0], 1.0);
    near(o.u_c, 0.1001 - 0.1, 1e-14);
    assert!(!o.cancelled);
    near(two([0.1, 0.3], [1.0, 1.0], 1.0).u_c, 0.4, 1e-15);
    // Less than the matrix can tell: 2e-12 of the squares.
    assert!(two([1.0, 1.0 + 1e-6], [1.0, -1.0], 1.0).cancelled);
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
    assert_eq!((o.u_c, o.cancelled, o.nu_eff), (0.0, true, Some(Dof::Infinite)));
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
    // A fixed k does not look at them.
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

    for k in [0.0, -1.0, 100.1, f64::NAN, f64::INFINITY] {
        assert_eq!(code(&[], &LpuProfile { k_mode: KMode::Fixed { k }, ..d }), "invalid_profile: k");
    }
    for p in [0.4999, 0.99991, f64::NAN] {
        assert_eq!(code(&[], &welch(p)), "invalid_profile: p");
    }
    for kink_factor in [-0.1, 1000.1, f64::NAN] {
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

/// Parts that cancel to nothing leave no degrees of freedom to speak of.
#[test]
fn cancelled_parts_have_no_degrees_of_freedom() {
    let m = sum(vec![normal("a", 0.0, 1.0), normal("b", 0.0, 1.0)], &[1.0, -1.0], &[&[1.0, 1.0], &[1.0, 1.0]]);
    let got = run(&m, &[("a", 4.0), ("b", 4.0)], &welch(0.95)).unwrap().outputs.remove(0);
    assert_eq!((got.u_c, got.nu_eff, got.cancelled), (0.0, Some(Dof::Infinite), true));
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
