//! Acceptance criteria of spec node UNC.PROP.NLIN (AC-1 .. AC-6) and its rules.
//!
//! The fixtures and their expected numbers come from `fixtures/unc/nlin/make_fixtures.py`, which
//! takes second derivatives symbolically in exact arithmetic. The models built here are
//! polynomials whose variance can be written down.
//!
//! AC-6 (same bytes on every target): `crate_bits.txt` pins the SHA-256 of the canonical outcome
//! of every fixture; CI runs this test on each target. Regenerate with `UNC_NLIN_PRINT_BITS=1`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::{
    parse_card, AlgorithmFailure, AlgorithmId, AlgorithmTable, CardRegistry, InputArity, KernelAlgorithm, KernelError,
    KernelManifest,
};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{
    validate, CorrelationGroup, Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort,
    OutputNode, SourceRef, UncertaintyModel, ValidModel,
};
use fid_kunc::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut, TangentTable};
use fid_kunc::prop::lpu::{LpuProfile, LpuResult};
use fid_kunc::prop::nlin::{assess_nonlinearity, NlinOutcome, NlinReason, ALGORITHM_ID, CRITERIA, DRAWS, MAX_PAIRED};
use fid_kunc::prop::{propagate_lpu, Engine, LpuError};
use fid_kunc::{EvidenceClass, Expanded, Method, NlinVerdict, StatementParts, UncertaintyStatement};
use fid_num::la::Mat;

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/unc/nlin/");
const M: UnitCode = UnitCode::Metre;

fn read(name: &str) -> Vec<u8> {
    std::fs::read(format!("{FIX}{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn bits(s: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(s, 16).unwrap())
}

/// A row of `expected.csv`.
fn expected(model: &str, quantity: &str) -> String {
    let csv = String::from_utf8(read("expected.csv")).unwrap();
    let start = format!("{model},{quantity},");
    csv.lines().find_map(|l| l.strip_prefix(&start)).unwrap_or_else(|| panic!("{start}")).to_owned()
}

#[track_caller]
fn near(got: f64, want: f64, rel: f64) {
    assert!((got - want).abs() <= rel * want.abs(), "{got:e}, expected {want:e}");
}

// ------------------------------------------------------------------ the test kernel

const COSINE: &str = "test.nlin.cosine@1.0.0";
const KNEE: &str = "test.nlin.knee@1.0.0";
const POLY: &str = "test.nlin.poly@1.0.0";
const WALL: &str = "test.nlin.wall@1.0.0";

/// The text in the only parameter, `terms`: a coefficient as hex and the numbers of its factors,
/// `c*i*j`, terms with a space between.
fn terms(params: &[u8]) -> Vec<(f64, Vec<usize>)> {
    let text = std::str::from_utf8(params).unwrap().strip_prefix("{\"terms\":\"").unwrap().strip_suffix("\"}").unwrap();
    let term = |t: &str| {
        let (c, factors) = t.split_once('*').unwrap_or((t, ""));
        (bits(c), factors.split('*').filter(|f| !f.is_empty()).map(|f| f.parse().unwrap()).collect())
    };
    text.split(' ').map(term).collect()
}

fn poly(terms: &[(f64, Vec<usize>)], x: &[f64]) -> f64 {
    terms.iter().fold(0.0, |sum, (c, f)| sum + f.iter().fold(*c, |p, &i| p * x[i]))
}

/// `poly`: a polynomial. `cosine`: x0 cos(x1). `knee`: the sum, ten times as steep from 1.01 on.
/// `wall`: the sum, and no value if any input is above 5 or all of them are above 4 in size
/// together.
struct Alg {
    id: &'static str,
    calls: Rc<Cell<usize>>,
}

impl KernelAlgorithm for Alg {
    fn id(&self) -> AlgorithmId {
        AlgorithmId::parse(self.id).unwrap()
    }
    fn input_arity(&self) -> InputArity {
        InputArity::parse(if self.id == COSINE { "2" } else { "1" }).unwrap()
    }
    fn validate(&self, _: &[u8]) -> Result<(), KernelError> {
        Ok(())
    }
    fn run(&self, params: &[u8], _: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        self.calls.set(self.calls.get() + 1);
        let x: Vec<f64> =
            inputs.iter().flat_map(|b| b.chunks_exact(8)).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect();
        let y = match self.id {
            COSINE => x[0] * fid_num::f::cos(x[1]).unwrap(),
            POLY => poly(&terms(params), &x),
            KNEE => x.iter().fold(0.0, |a, x| a + x + 9.0 * (x - 1.01).max(0.0)),
            _ if x.iter().any(|x| x.abs() > 5.0) || x.iter().all(|x| x.abs() > 4.0) => {
                return Err(KernelError::Algorithm(AlgorithmFailure { code: "behind_the_wall" }))
            }
            _ => x.iter().fold(0.0, |a, x| a + x),
        };
        Ok(y.to_le_bytes().to_vec())
    }
}

struct Tangent(&'static str, AlgorithmId);

impl OperatorTangent for Tangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.1
    }
    fn jacobian(&self, params: &[u8], x: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let x: Vec<f64> = x.iter().map(|v| v.value).collect();
        let row: Vec<f64> = match self.0 {
            COSINE => vec![fid_num::f::cos(x[1]).unwrap(), -x[0] * fid_num::f::sin(x[1]).unwrap()],
            POLY => {
                let mut row = vec![0.0; x.len()];
                for (c, f) in terms(params) {
                    for (k, &i) in f.iter().enumerate() {
                        let rest = f.iter().enumerate().filter(|(j, _)| *j != k);
                        row[i] += rest.fold(c, |p, (_, &i)| p * x[i]);
                    }
                }
                row
            }
            _ => vec![1.0; x.len()],
        };
        Ok(TangentOut { jac: Mat::new(1, row.len(), row).unwrap(), kinks: Vec::new() })
    }
    fn sample_points(&self) -> Vec<SamplePoint> {
        Vec::new()
    }
}

fn card(id: &str) -> String {
    let arity = if id == COSINE { "2" } else { "1" };
    [
        format!("id = \"{id}\""),
        "title = \"Test operator of the UNC.PROP.NLIN tests\"".to_string(),
        "method = \"Plain binary64 arithmetic on little-endian doubles.\"".to_string(),
        "applicability = \"Tests of the nonlinearity assessment only.\"".to_string(),
        "references = [\"Spec node UNC.PROP.NLIN.\"]".to_string(),
        "determinism = \"D0\"".to_string(),
        "failure_modes = [\"None beyond the test cases.\"]".to_string(),
        "validation = \"crates/fid-kunc/tests/nlin.rs\"".to_string(),
        format!("input_arity = \"{arity}\""),
    ]
    .join("\n")
}

struct Kernel {
    manifest: KernelManifest,
    table: AlgorithmTable,
    tangents: TangentTable,
    calls: Rc<Cell<usize>>,
}

impl Kernel {
    fn new() -> Kernel {
        let calls = Rc::new(Cell::new(0));
        let ids = [COSINE, KNEE, POLY, WALL];
        let algs = ids.iter().map(|&id| Box::new(Alg { id, calls: calls.clone() }) as Box<dyn KernelAlgorithm>);
        let cards = CardRegistry::new(ids.iter().map(|id| parse_card(&card(id)).unwrap()).collect()).unwrap();
        let manifest = KernelManifest::parse_canonical(&read("manifest.json")).unwrap();
        let core = *manifest.core_digest();
        let table = AlgorithmTable::new(algs.collect(), cards).unwrap().with_manifest_core_digest(core);
        let mut tangents = TangentTable::new();
        for id in ids {
            tangents.register(Box::new(Tangent(id, AlgorithmId::parse(id).unwrap()))).unwrap();
        }
        Kernel { manifest, table, tangents, calls }
    }

    fn engine(&self) -> Engine<'_> {
        Engine { manifest: &self.manifest, kernel: &self.table, tangents: &self.tangents }
    }
}

fn valid(m: &UncertaintyModel) -> ValidModel {
    let manifest = KernelManifest::parse_canonical(&read("manifest.json")).unwrap();
    validate(m, &manifest).unwrap_or_else(|e| panic!("{:?}", e.iter().map(ToString::to_string).collect::<Vec<_>>()))
}

fn fixture(name: &str) -> ValidModel {
    let m = UncertaintyModel::parse(&read(&format!("{name}.json"))).unwrap();
    assert_eq!(m.digest().as_str(), expected(name, "digest"), "{name}");
    valid(&m)
}

fn both(m: &ValidModel) -> (LpuResult, Vec<NlinOutcome>) {
    let kernel = Kernel::new();
    let lpu = propagate_lpu(m, &kernel.engine(), &[], &LpuProfile::DEFAULT).unwrap();
    let outcomes = assess_nonlinearity(m, &kernel.engine(), &lpu).unwrap();
    (lpu, outcomes)
}

/// The outcome of the only output.
fn assess(m: &ValidModel) -> NlinOutcome {
    let [one] = both(m).1.try_into().unwrap();
    one
}

// ------------------------------------------------------------------ small models

fn q(x: f64) -> Quantity {
    Quantity::new(x, M)
}

fn input(i: usize, distribution: Distribution) -> InputNode {
    let id = format!("x{i:03}");
    let digest = sha256_digest(id.as_bytes());
    let source = Some(SourceRef { kind: InputSourceKind::Declared, digest, author: "tests".to_owned() });
    InputNode { id, quantity_kind: "length".into(), unit: M, distribution, source }
}

/// Normal inputs `(mean, u)`.
fn normals(of: &[(f64, f64)]) -> Vec<InputNode> {
    of.iter().enumerate().map(|(i, (mu, u))| input(i, Distribution::normal(q(*mu), q(*u)).unwrap())).collect()
}

type Terms<'a> = &'a [(f64, &'a [usize])];

fn written(terms: Terms<'_>) -> Json {
    let term =
        |(c, f): &(f64, &[usize])| f.iter().fold(format!("{:016x}", c.to_bits()), |text, i| format!("{text}*{i}"));
    let text = terms.iter().map(term).collect::<Vec<_>>().join(" ");
    Json::Obj(vec![("terms".to_owned(), Json::Str(text))])
}

/// One operator per output over all inputs. `rho` correlates the first inputs.
fn model(inputs: Vec<InputNode>, operators: &[(&str, Json)], rho: &[&[f64]]) -> ValidModel {
    let end = |node: &str, port: &str| Endpoint { node: node.into(), port: port.into() };
    let (mut ops, mut outputs, mut edges) = (Vec::new(), Vec::new(), Vec::new());
    for (k, (alg, params)) in operators.iter().enumerate() {
        let (name, version) = alg.split_once('@').unwrap();
        let arity = u32::try_from(inputs.len()).unwrap();
        let (f, y) = (format!("f{k}"), format!("y{k}"));
        edges.extend(inputs.iter().map(|i| Edge { from: end(&i.id, "value"), to: end(&f, "x") }));
        edges.push(Edge { from: end(&f, "out"), to: end(&y, "value") });
        ops.push(OperatorNode {
            id: f,
            algorithm_id: name.into(),
            algorithm_version: version.into(),
            params: params.clone(),
            ports_in: vec![InPort { name: "x".into(), quantity_kind: "length".into(), unit: M, arity }],
            ports_out: vec![OutPort { name: "out".into(), quantity_kind: "length".into(), unit: M }],
        });
        outputs.push(OutputNode { id: y, quantity_kind: "length".into(), unit: M, characteristic: None });
    }
    let correlations = if rho.is_empty() {
        Vec::new()
    } else {
        let members = inputs.iter().take(rho.len()).map(|i| i.id.clone()).collect();
        vec![CorrelationGroup { inputs: members, matrix: rho.iter().map(|r| r.to_vec()).collect() }]
    };
    let (name, semver) = ("small".into(), "1.0.0".into());
    valid(
        &UncertaintyModel::new(ModelParts { name, semver, inputs, operators: ops, outputs, edges, correlations })
            .unwrap(),
    )
}

fn of(inputs: &[(f64, f64)], terms: Terms<'_>, rho: &[&[f64]]) -> ValidModel {
    model(normals(inputs), &[(POLY, written(terms))], rho)
}

// ------------------------------------------------------------------ acceptance criteria

/// AC-1.
#[test]
fn ac1_linear() {
    let o = assess(&fixture("linear"));
    assert_eq!((o.verdict, o.reason, o.lpu_reportable()), (NlinVerdict::LinearAdequate, None, true));
    assert_eq!((o.v2, o.curvature, o.cubic, o.ratio), (0.0, 0.0, 0.0, Some(0.0)));
    near(o.v1, bits(&expected("linear", "v1")), 1e-14);
    assert_eq!((o.probed_inputs, o.probed_pairs, o.cross_terms_truncated), (5, 10, false));
}

/// AC-2.
#[test]
fn ac2_cosine_error() {
    let o = assess(&fixture("cosine_error"));
    assert_eq!((o.verdict, o.lpu_reportable()), (NlinVerdict::UseMcm, false));
    near(o.v1, bits(&expected("cosine_error", "v1")), 1e-12);
    // A cosine is not quite a parabola: relative u^2 / 6.
    near(o.curvature, bits(&expected("cosine_error", "curvature")), 2e-7);
    near(o.ratio.unwrap(), 0.5, 1e-3);
}

/// AC-3: `x1 x2` at zero. No sensitivity at all, and a variance of 1.
#[test]
fn ac3_product() {
    let o = assess(&fixture("product"));
    assert_eq!((o.verdict, o.reason), (NlinVerdict::UseMcm, Some(NlinReason::FirstOrderVanishes)));
    assert_eq!((o.v1, o.ratio), (0.0, None));
    near(o.v2, bits(&expected("product", "curvature")), 1e-12);
}

/// A quadratic polynomial with correlated inputs: the differences give the same as the second
/// derivatives.
#[test]
fn quadratic_with_correlations() {
    let o = assess(&fixture("quadratic"));
    near(o.v1, bits(&expected("quadratic", "v1")), 1e-13);
    near(o.curvature, bits(&expected("quadratic", "curvature")), 1e-11);
    assert!(o.cubic < 1e-10 * o.curvature, "{:e}", o.cubic);
}

/// AC-4.
#[test]
fn ac4_many_inputs() {
    let all: Vec<Vec<usize>> = (0..100).map(|i| vec![i]).collect();
    let terms: Vec<(f64, &[usize])> = all.iter().map(|f| (1.0, f.as_slice())).collect();
    let m = of(&[(0.5, 0.25); 100], &terms, &[]);
    let kernel = Kernel::new();
    let lpu = propagate_lpu(&m, &kernel.engine(), &[], &LpuProfile::DEFAULT).unwrap();
    kernel.calls.set(0);
    let o = assess_nonlinearity(&m, &kernel.engine(), &lpu).unwrap().remove(0);
    let pairs = MAX_PAIRED * (MAX_PAIRED - 1) / 2;
    assert_eq!((o.probed_inputs, o.probed_pairs as usize, o.cross_terms_truncated), (100, pairs, true));
    assert_eq!((o.verdict, o.v2), (NlinVerdict::LinearAdequate, 0.0));
    assert_eq!(kernel.calls.get(), 1 + 2 * 100 + 4 * pairs + 2 * DRAWS as usize);
    // With 32 inputs every pair is probed.
    let o = assess(&of(&[(0.5, 0.25); 32], &terms[..32], &[]));
    assert_eq!((o.probed_pairs as usize, o.cross_terms_truncated), (pairs, false));
}

/// AC-5: the outcome fits into a statement.
#[test]
fn ac5_statement() {
    let (lpu, mut outcomes) = both(&fixture("linear"));
    let o = outcomes.remove(0);
    let mut parts = StatementParts::new(EvidenceClass::Uec1);
    parts.method = Some(Method::Lpu);
    parts.unit = Some("si:m".to_owned());
    parts.u_std = Some(lpu.outputs[0].u_c);
    parts.expanded = Some(Expanded { value: lpu.outputs[0].u_expanded, k: lpu.outputs[0].k });
    parts.model = Some(fixture("linear").model().model_ref());
    parts.sources.push(fid_kunc::SourceRef {
        kind: fid_kunc::SourceKind::Declared,
        id: "declared:1".to_owned(),
        digest: sha256_digest(b"declared"),
        unverified: false,
    });
    parts.nonlinearity = Some(o.to_statement());
    let s = UncertaintyStatement::new(parts).unwrap();
    let n = s.nonlinearity().unwrap();
    assert_eq!((n.version.as_str(), n.verdict, n.lpu_reportable()), (CRITERIA, NlinVerdict::LinearAdequate, true));
    assert_eq!((n.v1, n.v2, n.ratio, &n.reason), (o.v1, 0.0, Some(0.0), &None));
    assert_eq!((n.probed_inputs, n.probed_pairs, n.cross_terms_truncated), (5, 10, false));
    let o = assess(&fixture("product"));
    assert_eq!(o.to_statement().reason.as_deref(), Some("first_order_vanishes"));
}

/// AC-6.
#[test]
fn ac6_bytes() {
    let mut text = String::from(
        "# UNC.PROP.NLIN bit pins: crate output, regenerate with UNC_NLIN_PRINT_BITS=1\n# model sha256 of NlinOutcome::canonical_json\n",
    );
    for name in ["cosine_error", "linear", "product", "quadratic"] {
        let digest = sha256_digest(&assess(&fixture(name)).canonical_json().unwrap());
        text += &format!("{name} {}\n", digest.as_str());
    }
    let all: Vec<Vec<usize>> = (0..40).map(|i| vec![i, (i * 7 + 3) % 40]).collect();
    let terms: Vec<(f64, &[usize])> = all.iter().map(|f| (0.1, f.as_slice())).collect();
    let many = assess(&of(&[(0.3, 0.02); 40], &terms, &[&[1.0, 0.4], &[0.4, 1.0]]));
    text += &format!("forty {}\n", sha256_digest(&many.canonical_json().unwrap()).as_str());
    if std::env::var_os("UNC_NLIN_PRINT_BITS").is_some() {
        std::fs::write(format!("{FIX}crate_bits.txt"), &text).unwrap();
    }
    assert_eq!(String::from_utf8(read("crate_bits.txt")).unwrap(), text);
}

// ------------------------------------------------------------------ the estimates

/// `x + a x^3` has no curvature at zero. Its variance is `u^2 + 6 a u^4 + 15 a^2 u^6`.
#[test]
fn cubic_terms_count() {
    for (a, verdict) in [
        (1e-4, NlinVerdict::LinearAdequate),
        (-1e-2, NlinVerdict::SecondOrderNeeded),
        (0.1, NlinVerdict::UseMcm),
        (100.0, NlinVerdict::UseMcm),
    ] {
        let o = assess(&of(&[(0.0, 1.0)], &[(1.0, &[0]), (a, &[0, 0, 0])], &[]));
        assert_eq!((o.curvature, o.verdict), (0.0, verdict), "{a}");
        near(o.cubic, 6.0 * a.abs() + 15.0 * a * a, 1e-12);
        assert_eq!(o.v2, o.cubic);
    }
}

/// `x + a x y^2`: nothing along the axes, nothing in the mixed difference. The variance is
/// `1 + 2 a + 3 a^2`.
#[test]
fn mixed_cubic_terms_count() {
    let a = 0.25;
    for f in [[0, 1, 1], [1, 1, 0]] {
        let o = assess(&of(&[(0.0, 1.0); 2], &[(1.0, &[0]), (a, &f)], &[]));
        assert_eq!((o.curvature, o.verdict), (0.0, NlinVerdict::UseMcm));
        near(o.cubic, 2.0 * a + 3.0 * a * a, 1e-12);
        let o = assess(&of(&[(0.0, 1.0); 2], &[(1.0, &[1]), (a, &[0, 0, 1])], &[]));
        near(o.cubic, 2.0 * a + 3.0 * a * a, 1e-12);
    }
    // With a cubic term along the axis as well, the mixed one is what is left.
    let o = assess(&of(&[(0.0, 1.0); 2], &[(1.0, &[0]), (0.5, &[0, 0, 0]), (a, &[0, 1, 1])], &[]));
    near(o.cubic, 6.0 * 0.5 + 15.0 * 0.25 + 2.0 * a + 3.0 * a * a, 1e-12);
}

/// Two inputs that are one and the same thing: `x y` is `x^2`, with the variance `2 u^4`.
#[test]
fn correlated_factors() {
    let product = |rho: f64| assess(&of(&[(0.0, 1.0); 2], &[(1.0, &[0, 1])], &[&[1.0, rho], &[rho, 1.0]])).v2;
    assert_eq!((product(0.0), product(1.0), product(-1.0), product(0.5)), (1.0, 2.0, 2.0, 1.25));
}

/// A length times a coefficient times a distance from 20 degrees, of which the last is zero
/// within 0.5: the case in which a thermal budget is too small.
#[test]
fn a_factor_near_zero() {
    let budget = |u_alpha: f64, alpha: f64| assess(&of(&[(alpha, u_alpha), (0.0, 0.5)], &[(1.0, &[0, 1])], &[]));
    let (steel, invar) = (budget(1.0, 11.5), budget(1.0, 1.2));
    assert_eq!((steel.verdict, invar.verdict), (NlinVerdict::LinearAdequate, NlinVerdict::UseMcm));
    near(steel.ratio.unwrap(), 1.0 / (11.5 * 11.5), 1e-12);
    near(invar.ratio.unwrap(), 1.0 / (1.2 * 1.2), 1e-12);
}

/// What one standard uncertainty away looks like a straight line, or nearly. Without the draws each
/// of them would be `linear_adequate`. The variances are closed forms for normal inputs.
#[test]
fn what_the_probes_along_the_axes_do_not_show() {
    let unit = [(0.0, 1.0); 33];
    let tenfold: Vec<Vec<usize>> = (0..10).flat_map(|i| [vec![i], vec![i; 3]]).collect();
    let tenfold: Vec<(f64, &[usize])> =
        tenfold.iter().map(|f| (if f.len() == 1 { 1.0 } else { 0.015 }, f.as_slice())).collect();
    let alike: Vec<Vec<f64>> = (0..10).map(|i| (0..10).map(|j| if i == j { 1.0 } else { 0.95 }).collect()).collect();
    let alike: Vec<&[f64]> = alike.iter().map(Vec::as_slice).collect();
    let squares: Vec<Vec<usize>> = (2..32).map(|j| vec![1, j, j]).collect();
    let mut common: Vec<(f64, &[usize])> = squares.iter().map(|f| (1.1e-4_f64.sqrt(), f.as_slice())).collect();
    common.push((1.0, &[0]));
    for (name, m, ratio) in [
        ("fourth power", of(&unit[..1], &[(1.0, &[0]), (0.07, &[0; 4])], &[]), 96.0 * 0.0049),
        ("three factors", of(&unit[..4], &[(1.0, &[0]), (3.0, &[1, 2, 3])], &[]), 9.0),
        // `tr` and the cubes of inputs that move together.
        ("correlated cubes", of(&unit[..10], &tenfold, &alike), 0.093),
        ("one factor in common", of(&unit[..32], &common, &[]), 1.1e-4 * (900.0 + 60.0)),
    ] {
        let o = assess(&m);
        let along = (o.curvature + o.cubic) / o.v1;
        assert!(along < 0.01, "{name}: {along}");
        assert!(o.verdict != NlinVerdict::LinearAdequate && !o.lpu_reportable(), "{name}: {o:?}");
        assert_eq!((o.v2, o.ratio), (o.sampled, Some(o.sampled / o.v1)), "{name}");
        let share = o.sampled / o.v1 / ratio;
        assert!((0.5..2.0).contains(&share), "{name}: {share}");
    }
    // The sixth power has a variance of 10170, most of it where few draws are.
    let o = assess(&of(&unit[..1], &[(1.0, &[0]), (0.07, &[0; 6])], &[]));
    assert_eq!(o.verdict, NlinVerdict::UseMcm);
    // An angle that is known to about one turn.
    let turn = 2.0 * std::f64::consts::PI;
    for turns in [1.0, 1.01, 2.0] {
        let o = separate(&[(1.0, 0.1), (0.0, turns * turn)]);
        assert_eq!(o.verdict, NlinVerdict::UseMcm, "{turns}");
        assert!((o.curvature + o.cubic) / o.v1 < 0.01 && o.ratio.unwrap() > 20.0, "{o:?}");
    }
    // A kink just behind the probes.
    let o = assess(&model(normals(&unit[..1]), &[(KNEE, written(&[(1.0, &[0])]))], &[]));
    assert_eq!((o.verdict, o.curvature, o.cubic), (NlinVerdict::UseMcm, 0.0, 0.0));
}

/// The cosine operator, which has a port for each input.
fn separate(inputs: &[(f64, f64)]) -> NlinOutcome {
    let mut parts = UncertaintyModel::parse(&read("cosine_error.json")).unwrap().parts().clone();
    for (node, (mu, u)) in parts.inputs.iter_mut().zip(inputs) {
        node.distribution = Distribution::normal(Quantity::new(*mu, node.unit), Quantity::new(*u, node.unit)).unwrap();
    }
    assess(&valid(&UncertaintyModel::new(parts).unwrap()))
}

/// What the draws add to a model that is good enough must not change the outcome.
#[test]
fn no_false_alarm() {
    let chain: Vec<Vec<usize>> = (0..12).map(|i| vec![i]).collect();
    for seed in 0..12 {
        let mut terms: Vec<(f64, &[usize])> = chain.iter().map(|f| (1.0, f.as_slice())).collect();
        // Odd terms that have nothing in common with the line: the covariance is only noise.
        let three = [seed, (seed + 1) % 12, (seed + 5) % 12];
        terms.extend([(0.1, &three[..]), (0.1, &three[..2])]);
        let o = assess(&of(&[(0.0, 1.0); 12], &terms, &[]));
        assert_eq!(o.verdict, NlinVerdict::LinearAdequate, "{seed}: {o:?}");
        assert_eq!(o.v2, o.curvature + o.cubic);
    }
    // The last digits of the estimate: the steps are what the model gets, not `u`.
    for (x, u) in [(1e8, 1e-8), (1e8, 1e-6), (4.29e14, 0.004), (1.0, 1e-15)] {
        let o = assess(&of(&[(x, u)], &[(1.0, &[0])], &[]));
        assert_eq!((o.verdict, o.v2, o.sampled), (NlinVerdict::LinearAdequate, 0.0, 0.0), "{x} {u}");
    }
}

/// The draws have the distributions of the inputs: `x^2` beside a line. The variance of what the
/// line leaves over is `(kurtosis - 1) u^4`, and a distribution that leans to one side has
/// `2 c skewness u^3` in common with the line.
#[test]
fn draws_have_the_distributions_of_the_inputs() {
    let (lo, hi) = (q(-1.0), q(1.0));
    let leans = 8.0_f64.sqrt() / 5.0;
    for (d, kurtosis, skewness) in [
        (Distribution::normal(q(0.0), q(1.0)), 3.0, 0.0),
        (Distribution::rect(lo, hi), 1.8, 0.0),
        (Distribution::arcsine(lo, hi), 1.5, 0.0),
        (Distribution::tri(lo, hi, q(0.0)), 2.4, 0.0),
        (Distribution::tri(lo, hi, q(-1.0)), 2.4, leans),
        (Distribution::tri(lo, hi, q(1.0)), 2.4, leans),
        (Distribution::scaled_t(q(0.0), q(1.0), Quantity::new(30.0, UnitCode::One)), 3.0 + 6.0 / 26.0, 0.0),
    ] {
        let d = d.unwrap();
        let (mu, u) = (d.expectation().unwrap(), d.std_uncertainty().unwrap());
        // Twelve of them, which scatter less than one.
        let terms: Vec<Vec<usize>> = (0..12).flat_map(|i| [vec![i], vec![i, i]]).collect();
        let terms: Vec<(f64, &[usize])> = terms.iter().map(|f| (1.0, f.as_slice())).collect();
        let inputs = (0..12).map(|i| input(i, d)).collect();
        let o = assess(&model(inputs, &[(POLY, written(&terms))], &[]));
        let c = 1.0 + 2.0 * mu;
        near(o.v1, 12.0 * c * c * u * u, 1e-12);
        let exact = 12.0 * ((kurtosis - 1.0) * u.powi(4) + 2.0 * (c * skewness).abs() * u.powi(3));
        near(o.sampled, exact, 0.15);
    }
    // The normal distribution is the one that `curvature` is for.
    for rho in [-0.9, 0.0, 0.6] {
        let o = assess(&of(&[(0.0, 1.0); 2], &[(1.0, &[0, 1])], &[&[1.0, rho], &[rho, 1.0]]));
        near(o.sampled, 1.0 + rho * rho, 0.25);
    }
    // With few degrees of freedom there is more far away than `curvature` has.
    let t = Distribution::scaled_t(q(0.0), q(1.0), Quantity::new(5.0, UnitCode::One)).unwrap();
    let o = assess(&model(vec![input(0, t)], &[(POLY, written(&[(1.0, &[0]), (0.05, &[0, 0])]))], &[]));
    assert!(o.curvature / o.v1 < 0.01 && o.verdict == NlinVerdict::SecondOrderNeeded, "{o:?}");
}

/// A term that lowers the variance counts with its size.
#[test]
fn a_negative_covariance_counts() {
    for a in [0.01, -0.01] {
        let o = assess(&of(&[(0.0, 1.0)], &[(1.0, &[0]), (a, &[0; 3])], &[]));
        near(o.sampled, 0.0615, 0.3);
    }
}

/// More inputs than are paired: what two of the others do together is still found.
#[test]
fn a_hidden_pair_among_many() {
    let all: Vec<Vec<usize>> = (0..60).map(|i| vec![i]).collect();
    let mut terms: Vec<(f64, &[usize])> = all[..58].iter().map(|f| (1.0, f.as_slice())).collect();
    terms.push((8.0, &[58, 59]));
    let o = assess(&of(&[(0.0, 0.5); 60], &terms, &[]));
    assert_eq!((o.verdict, o.curvature), (NlinVerdict::UseMcm, 0.0));
    near(o.v1, 58.0 * 0.25, 1e-14);
    near(o.v2, 4.0, 0.35);
}

/// The same for a cubic term: `x + 8 x y^2` with `u` 0.5 and 1. The variance is 48 for the term
/// and 8 for what it has in common with the line.
#[test]
fn a_hidden_cubic_term_among_many() {
    let all: Vec<Vec<usize>> = (0..58).map(|i| vec![i]).collect();
    let mut terms: Vec<(f64, &[usize])> = all.iter().map(|f| (1.0, f.as_slice())).collect();
    terms.extend([(1.0, &[58][..]), (8.0, &[58, 59, 59][..])]);
    let mut inputs = vec![(0.0, 0.75); 60];
    (inputs[58].1, inputs[59].1) = (0.5, 1.0);
    let o = assess(&of(&inputs, &terms, &[]));
    assert_eq!((o.curvature, o.cubic, o.verdict), (0.0, 0.0, NlinVerdict::UseMcm));
    // One standard deviation of the estimate is about a quarter.
    let share = o.v2 / 52.0;
    assert!((0.5..2.0).contains(&share), "{share}");
}

/// The curvature of inputs that are not paired counts, without their mixed terms.
#[test]
fn inputs_outside_the_pairs_count() {
    let squares: Vec<Vec<usize>> = (0..40).map(|i| vec![i, i]).collect();
    let mut terms: Vec<(f64, &[usize])> = squares.iter().map(|f| (1.0, f.as_slice())).collect();
    terms.extend([(0.3, &[0, 1][..]), (1.0, &[2, 3][..])]);
    let mut inputs = vec![(0.0, 0.9); 40];
    inputs[..6].fill((0.0, 1.0));
    let o = assess(&of(&inputs, &terms, &[]));
    // `d` is 2 u^2.
    near(o.curvature, 2.0 * (6.0 + 34.0 * 0.9_f64.powi(4)) + 0.09 + 1.0, 1e-12);
}

/// With 32 inputs every pair is probed, and nothing is estimated: the curvature is the exact one.
#[test]
fn the_largest_model_without_an_estimate() {
    for k in 1..=12 {
        let a = 0.1 * f64::from(k);
        let squares: Vec<Vec<usize>> = (0..32).map(|i| vec![i, i]).collect();
        let mut terms: Vec<(f64, &[usize])> = squares.iter().map(|f| (1.0, f.as_slice())).collect();
        terms.extend([(a, &[0, 1][..]), (1.0, &[2, 3][..]), (1.3 - a, &[4, 5][..]), (1.0, &[1, 2][..])]);
        let o = assess(&of(&[(0.0, 1.0); 32], &terms, &[]));
        near(o.curvature, 2.0 * 32.0 + a * a + (1.3 - a) * (1.3 - a) + 2.0, 1e-12);
        assert_eq!((o.probed_pairs, o.cross_terms_truncated), (496, false));
    }
}

/// `a (sum x)^2` over 40 inputs has the variance `2 a^2 n^2 u^4`, nearly all of it in mixed
/// terms.
#[test]
fn many_mixed_terms() {
    let all: Vec<Vec<usize>> = (0..40).flat_map(|i| (0..40).map(move |j| vec![i, j])).collect();
    let mut terms: Vec<(f64, &[usize])> = all.iter().map(|f| (0.01, f.as_slice())).collect();
    terms.push((1.0, &[0]));
    let o = assess(&of(&[(0.0, 1.0); 40], &terms, &[]));
    near(o.sampled, 2.0 * 1e-4 * 1600.0, 0.35);
}

/// Which inputs are paired goes by what they do, not only by their sensitivity.
#[test]
fn inputs_are_ranked_by_their_effect() {
    let all: Vec<Vec<usize>> = (0..38).map(|i| vec![i]).collect();
    let mut terms: Vec<(f64, &[usize])> = all.iter().map(|f| (1.0, f.as_slice())).collect();
    // No slope at zero and a large effect: only if they are paired is their mixed term there.
    terms.extend([(2.0, &[38, 38][..]), (2.0, &[39, 39][..]), (4.0, &[38, 39][..])]);
    let o = assess(&of(&[(0.0, 1.0); 40], &terms, &[]));
    near(o.curvature, 2.0 * 8.0 + 16.0, 1e-12);
}

/// `V1` is that of the sensitivities and of the correlations, whatever the result says it is.
#[test]
fn the_first_order_variance_is_not_taken_on_trust() {
    let m = of(&[(0.0, 1.0); 3], &[(1.0, &[0]), (2.0, &[1]), (3.0, &[2]), (0.5, &[0, 1])], &[&[1.0, 0.5], &[0.5, 1.0]]);
    let (lpu, honest) = both(&m);
    near(honest[0].v1, 1.0 + 4.0 + 2.0 + 9.0, 1e-14);
    near(honest[0].v1, lpu.outputs[0].u_c * lpu.outputs[0].u_c, 1e-12);
    let kernel = Kernel::new();
    let mut forged = lpu.clone();
    forged.outputs[0].u_c *= 20.0;
    assert_eq!(assess_nonlinearity(&m, &kernel.engine(), &forged).unwrap(), honest);
    // A wrong sensitivity leaves something over.
    let mut forged = lpu;
    forged.outputs[0].sensitivities[0] = 20.0;
    assert_eq!(assess_nonlinearity(&m, &kernel.engine(), &forged).unwrap()[0].verdict, NlinVerdict::UseMcm);
}

/// A kink that the first-order result has found makes it unfit, also if no probe shows it.
#[test]
fn a_kink_in_reach() {
    let m = of(&[(0.0, 1.0)], &[(1.0, &[0])], &[]);
    let (mut lpu, plain) = both(&m);
    assert!(plain[0].lpu_reportable());
    lpu.outputs[0].kink_in_reach = true;
    let o = assess_nonlinearity(&m, &Kernel::new().engine(), &lpu).unwrap().remove(0);
    assert_eq!((o.verdict, o.reason, o.lpu_reportable()), (NlinVerdict::UseMcm, Some(NlinReason::KinkInReach), false));
    assert_eq!(o.to_statement().reason.as_deref(), Some("kink_in_reach"));
}

/// Two outputs with other inputs in their pairs: the pairs of both are probed, the rest once.
#[test]
fn pairs_go_by_output() {
    let all: Vec<Vec<usize>> = (0..40).map(|i| vec![i]).collect();
    let rising: Vec<(f64, &[usize])> = all.iter().enumerate().map(|(i, f)| (1.0 + i as f64, f.as_slice())).collect();
    let falling: Vec<(f64, &[usize])> = all.iter().enumerate().map(|(i, f)| (40.0 - i as f64, f.as_slice())).collect();
    let m = model(normals(&[(0.0, 1.0); 40]), &[(POLY, written(&rising)), (POLY, written(&falling))], &[]);
    let kernel = Kernel::new();
    let lpu = propagate_lpu(&m, &kernel.engine(), &[], &LpuProfile::DEFAULT).unwrap();
    kernel.calls.set(0);
    let got = assess_nonlinearity(&m, &kernel.engine(), &lpu).unwrap();
    assert!(got.iter().all(|o| o.probed_pairs == 496));
    // 24 inputs are in both, with 276 pairs.
    assert_eq!(kernel.calls.get(), 2 * (1 + 80 + 4 * (2 * 496 - 276) + 2 * DRAWS as usize));
}

/// Every output has its own outcome, from one set of probes.
#[test]
fn several_outputs() {
    let line = (POLY, written(&[(1.0, &[0]), (1.0, &[1])]));
    let bent = (POLY, written(&[(1.0, &[0]), (1.0, &[0, 1])]));
    let m = model(normals(&[(0.0, 1.0); 2]), &[line, bent], &[]);
    let kernel = Kernel::new();
    let lpu = propagate_lpu(&m, &kernel.engine(), &[], &LpuProfile::DEFAULT).unwrap();
    kernel.calls.set(0);
    let got = assess_nonlinearity(&m, &kernel.engine(), &lpu).unwrap();
    let verdicts: Vec<_> = got.iter().map(|o| (o.output.as_str(), o.verdict, o.v2)).collect();
    assert_eq!(verdicts, [("y0", NlinVerdict::LinearAdequate, 0.0), ("y1", NlinVerdict::UseMcm, 1.0)]);
    assert_eq!(kernel.calls.get(), 2 * (1 + 4 + 4 + 2 * DRAWS as usize));
}

// ------------------------------------------------------------------ failures

/// REQ-006: a probe that fails is an outcome.
#[test]
fn failed_probes() {
    let wall = |inputs: &[(f64, f64)]| assess(&model(normals(inputs), &[(WALL, written(&[(1.0, &[0])]))], &[]));
    let failed = |input| Some(NlinReason::ProbeFailed { input });
    for (inputs, reason) in [
        (vec![(0.0, 1.0), (0.0, 1.0)], None),
        (vec![(0.0, 1.0), (1.0, 4.5)], failed(Some(1))),
        (vec![(0.0, 1.0), (-1.0, 4.5)], failed(Some(1))),
        // Each alone is fine, both together are not.
        (vec![(0.0, 4.5), (0.0, 4.5)], failed(Some(0))),
        // Not one and not two of them, but some draw.
        (vec![(0.0, 4.5); 3], failed(None)),
        (vec![(0.0, 1.0); 33], None),
    ] {
        let o = wall(&inputs);
        assert_eq!(o.reason, reason, "{inputs:?}");
        if reason.is_some() {
            assert_eq!((o.verdict, o.v2, o.ratio), (NlinVerdict::UseMcm, 0.0, None));
            assert!(o.v1 > 0.0);
            assert_eq!(o.to_statement().reason.as_deref(), Some("probe_failed"));
        } else {
            assert_eq!(o.verdict, NlinVerdict::LinearAdequate);
        }
        let text = String::from_utf8(o.canonical_json().unwrap()).unwrap();
        assert_eq!(text.contains("\"input\":\"1\""), reason == failed(Some(1)), "{text}");
    }
}

#[test]
fn estimates_that_overflow() {
    let o = assess(&of(&[(0.0, 1.0)], &[(1.0, &[0]), (1e200, &[0, 0])], &[]));
    assert_eq!((o.verdict, o.reason, o.v2), (NlinVerdict::UseMcm, Some(NlinReason::NotFinite), 0.0));
    let o = assess(&of(&[(0.0, 1.0)], &[(1e160, &[0])], &[]));
    assert_eq!((o.verdict, o.reason, o.v1), (NlinVerdict::UseMcm, Some(NlinReason::NotFinite), 0.0));
}

/// A first-order result of another model is not assessed.
#[test]
fn a_result_of_another_model() {
    let kernel = Kernel::new();
    let (a, b) = (of(&[(0.0, 1.0)], &[(1.0, &[0])], &[]), of(&[(0.0, 2.0)], &[(1.0, &[0])], &[]));
    let lpu = propagate_lpu(&a, &kernel.engine(), &[], &LpuProfile::DEFAULT).unwrap();
    let code = |m: &ValidModel, lpu: &LpuResult| {
        assess_nonlinearity(m, &kernel.engine(), lpu).map_err(|e: LpuError| e.code()).map(|o| o.len())
    };
    assert_eq!(code(&a, &lpu), Ok(1));
    assert_eq!(code(&b, &lpu), Err("values"));
    let mut cut = lpu.clone();
    cut.outputs[0].sensitivities.clear();
    assert_eq!(code(&a, &cut), Err("values"));
    let mut cut = lpu.clone();
    cut.outputs.clear();
    assert_eq!(code(&a, &cut), Err("values"));
    let mut renamed = lpu;
    renamed.outputs[0].id = "z".to_owned();
    assert_eq!(code(&a, &renamed), Err("values"));
}

/// The probes stay where each distribution has values.
#[test]
fn probes_are_within_the_support() {
    let (lo, hi) = (q(-1.0), q(1.0));
    let shapes = [
        Distribution::rect(lo, hi),
        Distribution::tri(lo, hi, q(-1.0)),
        Distribution::tri(lo, hi, q(1.0)),
        Distribution::arcsine(lo, hi),
        Distribution::trap(lo, hi, Quantity::new(1.0, UnitCode::One)),
    ];
    for d in shapes {
        let d = d.unwrap();
        let (mu, u) = (d.expectation().unwrap(), d.std_uncertainty().unwrap());
        assert!(mu - u >= -1.0 && mu + u <= 1.0, "{d:?}");
    }
}

#[test]
fn the_card() {
    let card = parse_card(include_str!("../cards/unc.prop.assess_nonlinearity@1.0.0.toml")).unwrap();
    assert_eq!(card.id.to_string(), ALGORITHM_ID);
}
