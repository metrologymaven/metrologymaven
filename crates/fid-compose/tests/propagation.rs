//! `UNC.PROP.LPU.CMD` and `UNC.PROP.MCM.CMD` on a real project over the bus: a results file, a stored model,
//! its binding and what propagation gives. The kernel is the one of this program, released for the test by a
//! manifest that the test writes. The shipped program has none and marks what it calculates (D-108).
//!
//! The expected standard uncertainties are the budgets of `fixtures/unc/model/contrib/linear_cases.json`,
//! worked out there with 40 digits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost, ProjectRef};
use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::manifest::{AlgorithmEntry, ManifestCore};
use fid_kci::{
    parse_card, AlgorithmId, AlgorithmTable, CardRegistry, KernelCall, KernelError, KernelManifest, KernelResult,
};
use fid_kunc::contrib::linear::{LinearParams, Term};
use fid_kunc::dist::{Distribution, Quantity, UnitCode};
use fid_kunc::model::{
    CorrelationGroup, Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort,
    OutputNode, SourceRef, UncertaintyModel,
};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::Digest;
use fid_unc::model_store::{ReleaseManifestSource, RunningKernel};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const M: UnitCode = UnitCode::Metre;
const K: UnitCode = UnitCode::Kelvin;
const LPU: &str = "unc.propagate_lpu@1";

fn fixture(rel: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)).unwrap()
}

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

// ------------------------------------------------------------------ the kernel of a release

/// TEST ONLY: the algorithms of this program, with a manifest that lists them.
struct Released(KernelManifest);

impl Released {
    fn new() -> Released {
        let toy = fixture("unc/model/graph/store/toy_release_manifest.json");
        let toy = KernelManifest::parse_canonical(&toy).unwrap();
        let known = fid_kernel::table().unwrap().ids();
        let cards = fid_fit::cards::CARDS.iter().chain(&fid_kunc::cards::CARDS).map(|c| parse_card(c).unwrap());
        let cards = CardRegistry::new(cards.filter(|c| known.contains(&c.id)).collect()).unwrap();
        let entry = |id: &AlgorithmId| AlgorithmEntry {
            id: id.clone(),
            card_digest: *cards.digest(id).unwrap(),
            impl_digest: sha256_digest(b"test only"),
        };
        let mut algorithms: Vec<_> = known.iter().map(entry).collect();
        algorithms.sort_by(|a, b| a.id.cmp(&b.id));
        Released(KernelManifest::new(ManifestCore { algorithms, ..toy.core().clone() }, vec![]).unwrap())
    }

    fn table(&self) -> AlgorithmTable {
        fid_kernel::table().unwrap().with_manifest_core_digest(*self.0.core_digest())
    }
}

impl RunningKernel for Released {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        fid_kci::evaluate(&self.table(), call)
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        run(&self.table());
        Ok(())
    }
}

impl ReleaseManifestSource for Released {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.canonical_json().to_vec())
    }
}

// ------------------------------------------------------------------ the models

fn normal(mean: f64, u: f64, unit: UnitCode) -> Distribution {
    let q = |value| Quantity { value, unit };
    Distribution::normal(q(mean), q(u)).unwrap()
}

fn input(id: &str, kind: &str, distribution: Distribution) -> InputNode {
    let source = SourceRef { kind: InputSourceKind::Declared, digest: sha256_digest(b"test"), author: "test".into() };
    InputNode {
        id: id.into(),
        quantity_kind: kind.into(),
        unit: distribution.unit(),
        distribution,
        source: Some(source),
    }
}

fn split(id: &str) -> (String, String) {
    let (id, version) = id.split_once('@').unwrap();
    (id.into(), version.into())
}

fn at(node: &str, port: &str) -> Endpoint {
    Endpoint { node: node.into(), port: port.into() }
}

/// `y = sum c_i x_i`, reported for `characteristic`.
fn budget(name: &str, characteristic: &str, terms: &[(f64, InputNode)], rho: Option<f64>) -> ModelParts {
    let term = |(factor, x): &(f64, InputNode)| Term { port: x.id.clone(), unit: x.unit, factor: *factor };
    let params: Json = LinearParams::new(terms.iter().map(term).collect(), M).unwrap().to_json();
    let (algorithm_id, algorithm_version) = split("unc.op.linear@1.0.0");
    let port =
        |x: &InputNode| InPort { name: x.id.clone(), quantity_kind: x.quantity_kind.clone(), unit: x.unit, arity: 1 };
    let out = || OutPort { name: "y".into(), quantity_kind: "length".into(), unit: M };
    let mut edges: Vec<Edge> =
        terms.iter().map(|(_, x)| Edge { from: at(&x.id, "value"), to: at("sum", &x.id) }).collect();
    edges.push(Edge { from: at("sum", "y"), to: at("out", "value") });
    ModelParts {
        name: name.into(),
        semver: "1.0.0".into(),
        operators: vec![OperatorNode {
            id: "sum".into(),
            algorithm_id,
            algorithm_version,
            params,
            ports_in: terms.iter().map(|(_, x)| port(x)).collect(),
            ports_out: vec![out()],
        }],
        inputs: terms.iter().map(|(_, x)| x.clone()).collect(),
        outputs: vec![OutputNode {
            id: "out".into(),
            quantity_kind: "length".into(),
            unit: M,
            characteristic: Some(characteristic.into()),
        }],
        edges,
        correlations: rho
            .map(|r| CorrelationGroup {
                inputs: terms.iter().map(|(_, x)| x.id.clone()).collect(),
                matrix: vec![vec![1.0, r], vec![r, 1.0]],
            })
            .into_iter()
            .collect(),
    }
}

/// The budget `diameter`: indication, probe, form and temperature.
fn diameter() -> ModelParts {
    let terms = [
        (1.0, input("indication", "length", normal(0.0, 4e-7, M))),
        (2.0, input("probe", "length", normal(0.0, 1.5e-7, M))),
        (1.0, input("form_dev", "length", normal(0.0, 2.5e-7, M))),
        (-2.875e-7, input("temperature", "temperature", normal(0.0, 0.3, K))),
    ];
    budget("diameter", "C01", &terms, None)
}

/// The budget `difference`, with the correlation or without it.
fn difference(name: &str, rho: Option<f64>) -> ModelParts {
    let terms = [(1.0, input("a", "length", normal(0.0, 3e-7, M))), (-1.0, input("b", "length", normal(0.0, 4e-7, M)))];
    budget(name, "C01", &terms, rho)
}

/// `u_c` of a budget of the fixture.
fn u_c(name: &str) -> f64 {
    let doc = String::from_utf8(fixture("unc/model/contrib/linear_cases.json")).unwrap();
    let block = doc.split_once(&format!("\"name\": \"{name}\"")).unwrap().1;
    block.split_once("\"u_c\": \"").unwrap().1.split_once('"').unwrap().0.parse().unwrap()
}

// ------------------------------------------------------------------ the project

const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},
{"field":"nominal","header":"nominal","required":false}]}"#;

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    /// C01 and C02 in one file, C03 in another one.
    fn new(name: &str) -> Project {
        let p = Project::empty(name);
        p.import("one", &[("C01", "10.004"), ("C02", "10.008")]);
        p.import("two", &[("C03", "9.999")]);
        p
    }

    fn empty(name: &str) -> Project {
        let p = Project(temp_dir(name));
        new_project(&p.0);
        std::fs::create_dir(p.0.join("in")).unwrap();
        std::fs::write(p.0.join("in/map.json"), MAP).unwrap();
        p
    }

    /// Imports a file with these values, in mm, into the active stage.
    fn import(&self, file: &str, values: &[(&str, &str)]) {
        let rows: String = values.iter().map(|(c, v)| format!("{c};{v};mm;9.99;10.01;10\n")).collect();
        let text = format!("characteristic_id;actual;unit;lsl;usl;nominal\n{rows}");
        std::fs::write(self.0.join(format!("in/{file}.csv")), text).unwrap();
        let source = format!("root:in/{file}.csv");
        let params = [
            ("source", s(&source)),
            ("map", s("root:in/map.json")),
            ("source_software", s("Other CMM")),
            ("source_version", s("1")),
            ("create_missing", CValue::Bool(true)),
        ];
        self.done(false, "import.results_csv@1", &params);
    }

    /// Makes something and returns its ID, the member `what` of the answer.
    fn make(&self, command: &str, params: &[(&str, &str)], what: &str) -> String {
        let params: Vec<_> = params.iter().map(|(k, v)| (*k, s(v))).collect();
        text(&self.done(true, command, &params), what)
    }

    /// A new part with a revision, a plan and a run.
    fn run(&self, part: &str) -> String {
        let part = self.make("project.create_part@1", &[("label", part)], "part");
        let revision = self.make("project.create_revision@1", &[("part", &part), ("label", "A")], "revision");
        let plan = self.make("project.create_plan@1", &[("revision", &revision)], "plan");
        self.make("project.create_run@1", &[("plan", &plan), ("revision", &revision)], "run")
    }

    /// A new stage of `run`, which is active from now on.
    fn stage(&self, run: &str, serial: &str) -> String {
        let stage = self.make("project.add_stage@1", &[("run", run), ("label", serial), ("serial", serial)], "stage");
        self.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
        stage
    }

    /// The ID of the result of C01 in the active stage.
    fn result(&self) -> String {
        text(&self.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))]), "result")
    }

    fn call_with(
        &self,
        inputs: uncertainty::Inputs,
        person: bool,
        command: &str,
        params: &[(&str, CValue)],
    ) -> Envelope {
        let given = inspection::Inputs { uncertainty: inputs, ..Default::default() };
        self.call_on(Composition::workspace().unwrap().with_inspection(given), person, command, params)
    }

    fn call_on(&self, composition: Composition, person: bool, command: &str, params: &[(&str, CValue)]) -> Envelope {
        let root = |id: &str, kind: &str, dir: PathBuf| {
            obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
        };
        let roots = Roots::from_value(&CValue::Arr(vec![
            root("work", "export", self.0.clone()),
            root("in", "import", self.0.join("in")),
        ]));
        let session = if person { confirming_host() } else { plain_host() };
        let mut h = InProcessHost::with_host(session, PortKind::Cli, roots.unwrap(), composition).unwrap();
        if person {
            h.confirm_human().unwrap();
        }
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        send(&mut tracker(h.into_transport()), command, obj(params))
    }

    /// A call in a session of its own, so everything comes back from the journal.
    fn call(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> Envelope {
        let inputs = uncertainty::Inputs {
            kernel: Some(Arc::new(Released::new())),
            release_manifest: Some(Arc::new(Released::new())),
            ..Default::default()
        };
        self.call_with(inputs, person, command, params)
    }

    fn done(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> CValue {
        let e = self.call(person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    }

    /// Stores the model and returns its reference with the digest.
    fn store(&self, parts: ModelParts) -> String {
        let model = UncertaintyModel::new(parts).unwrap();
        let text = String::from_utf8(model.canonical_json().to_vec()).unwrap();
        self.done(false, "unc.create_model@1", &[("inline", s(&text))]);
        format!("{}#{}", model.id(), model.digest())
    }

    fn bind(&self, person: bool, model: &str, map: &[&str]) -> Envelope {
        let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| s(i)).collect());
        self.call(person, "unc.bind_model@1", &[("model", s(model)), ("chars", list(&["C01"])), ("map", list(map))])
    }

    fn bound(&self, person: bool, model: &str, map: &[&str]) {
        let e = self.bind(person, model, map);
        assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    }

    fn lpu(&self) -> CValue {
        self.done(false, LPU, &[("result", s("C01"))])
    }

    fn refused(&self, params: &[(&str, CValue)]) -> (ErrorCode, String) {
        refused(self.call(false, LPU, params))
    }

    fn entries(&self) -> usize {
        journal_headers(&self.0.join("p")).len()
    }
}

fn refused(e: Envelope) -> (ErrorCode, String) {
    assert!(!matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{e:?}");
    let error = e.error.clone().unwrap();
    (error.code, format!("{e:?}"))
}

fn get<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key} in {v:?}"))
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("no {key} in {v:?}"))
}

fn number(v: &CValue, key: &str) -> f64 {
    text(v, key).parse().unwrap()
}

fn texts(v: &CValue, key: &str) -> Vec<String> {
    let CValue::Arr(a) = get(v, key) else { panic!("{key}") };
    a.iter().map(|v| if let CValue::Str(s) = v { s.clone() } else { panic!("{v:?}") }).collect()
}

fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(a) = get(v, key) else { panic!("{key}") };
    a
}

fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= 1e-14 * want.abs(), "{got} {want}");
}

const DIAMETER: [&str; 4] = ["indication:value", "probe:model", "form_dev:model", "temperature:model"];

/// AC-1, AC-3 and the identical bytes of AC-4: a budget for a diameter, bound by a script and propagated.
#[test]
fn the_uncertainty_of_a_diameter_from_its_budget() {
    let p = Project::new("lpu-diameter");
    let model = p.store(diameter());
    p.bound(false, &model, &DIAMETER);
    let before = p.entries();
    let got = p.lpu();
    assert_eq!(p.entries(), before, "nothing is journaled");
    close(number(&got, "u_c"), u_c("diameter"));
    close(number(&got, "U"), 2.0 * u_c("diameter"));
    assert_eq!((number(&got, "k"), text(&got, "unit").as_str()), (2.0, "si:m"));
    assert_eq!((text(&got, "value"), text(&got, "y")), ("0.010004".into(), "0.010004".into()));
    assert_eq!((get(&got, "reportable"), text(&got, "linearity").as_str()), (&CValue::Bool(true), "linear_adequate"));
    assert_eq!((texts(&got, "marks").len(), texts(&got, "flags").len()), (0, 0));
    // A script bound it and stored the model, which holds nothing back (D-072).
    assert!(texts(&got, "held_back_by").is_empty());
    assert_eq!(model, format!("{}#{}", text(&got, "model"), text(&got, "model_digest")));
    // Every input, with what it was evaluated at and where that comes from (D-089 rule 8).
    let inputs = rows(&got, "inputs");
    let ids: Vec<String> = inputs.iter().map(|i| text(i, "input")).collect();
    assert_eq!(ids, ["form_dev", "indication", "probe", "temperature"]);
    let sensitivities: Vec<f64> = inputs.iter().map(|i| number(i, "sensitivity")).collect();
    assert_eq!(sensitivities, [1.0, 1.0, 2.0, -2.875e-7]);
    let own = &inputs[1];
    assert_eq!((number(own, "estimate"), number(own, "model_mean"), number(own, "u")), (0.010004, 0.0, 4e-7));
    assert_eq!(text(own, "characteristic"), text(&got, "characteristic"));
    assert!(Digest::parse(&text(own, "result_digest")).is_ok());
    assert_eq!((number(&inputs[2], "estimate"), text_at(&inputs[2], &["result"])), (0.0, None));
    // The document is the canonical result of the engine, and the same call gives the same bytes.
    let bytes = fid_canon::to_canonical_bytes(get(&got, "lpu_result")).unwrap();
    assert_eq!(text(&got, "lpu_digest"), sha256_digest(&bytes).as_str());
    assert_eq!(p.lpu(), got);
    // No decision uses it.
    let decision = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))]);
    assert_eq!(text(&decision, "uncertainty_class"), "UEC-0");
}

/// D-125, 8: a step of a program propagates the uncertainty of the run's own result, with the model that the
/// project has bound, and later steps use what it gives. The result of the recorded part is never it.
#[test]
fn a_program_propagates_the_result_of_its_own_run() {
    let p = Project::new("lpu-program");
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let recorded = p.lpu();
    let row = "characteristic_id;actual;unit;lsl;usl\nC01;10.007;mm;9.99;10.01\n";
    std::fs::write(p.0.join("in/next.csv"), row).unwrap();
    let id = |n: u32| format!("0190d000-0000-7000-8000-{n:012}");
    let map = Digest::from_bytes(fid_canon::digest_bytes(MAP.as_bytes()).0);
    let step = |n: u32, command: &str, args: &str, more: &str| {
        format!(r#"{{"args":{{{args}}},{more}"command":"{command}","kind":"invoke","major":1,"step_id":"{}"}}"#, id(n))
    };
    let import = r#""create_missing":{"literal":true},"map":{"literal":"root:in/map.json"},"source":{"literal":"root:in/next.csv"},"source_software":{"literal":"Other CMM"},"source_version":{"literal":"1"}"#;
    let c01 = r#""result":{"literal":"C01"}"#;
    let monte = format!(r#""max_trials":{{"literal":40000}},{c01},"seed":{{"literal":7}}"#);
    let steps = [
        step(1, "import.results_csv", import, ""),
        step(2, "unc.propagate_lpu", c01, r#""bind":"found","#),
        step(3, "unc.propagate_mcm", &monte, r#""bind":"random","#),
    ]
    .join(",");
    let group = step(4, "project.create_group", r#""name":{"literal":"own value"}"#, "");
    let own = r#"found.value == \"0.010007\" and random.value == found.value and found.unit == \"si:m\""#;
    let check = format!(
        r#"{{"branches":[{{"body":[{group}],"cond":"{own}"}}],"else_body":[],"kind":"if","step_id":"{}"}}"#,
        id(5)
    );
    let meta = format!(
        r#"{{"shared_elements":["root:in/map.json"],"shared_files":{{"root:in/map.json":"{}"}}}}"#,
        map.as_str()
    );
    let program = format!(
        r#"{{"format":"fid-program","format_version":1,"main":[{steps},{check}],"meta":{meta},"params":[],"program_id":"{}","subroutines":[],"variables":[]}}"#,
        id(9)
    );
    // Not every answer has the degrees of freedom, so the check refuses a step that uses them.
    let unsure = program.replace("found.unit", "found.nu_eff").replace(&id(9), &id(8));
    std::fs::write(p.0.join("in/prog.json"), unsure).unwrap();
    p.done(true, "program.import_draft@1", &[("source", s("root:in/prog.json"))]);
    let checked = format!("{:?}", p.done(false, "program.check@1", &[("program_id", s(&id(8)))]));
    assert!(checked.contains("type_unknown") && checked.contains("nu_eff"), "{checked}");
    std::fs::write(p.0.join("in/prog.json"), program).unwrap();
    let made = p.done(true, "program.import_draft@1", &[("source", s("root:in/prog.json"))]);
    let ran = p.done(
        true,
        "program.run@1",
        &[
            ("program", s(&id(9))),
            ("program_digest", s(&text(&made, "draft_digest"))),
            ("trial", CValue::Bool(true)),
            ("use_recorded_inputs", CValue::Bool(true)),
        ],
    );
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    // The value and its unit were those of the run, or the last step would not have been sent.
    let branch = text(&ran, "branch");
    let sent = journal_headers(&p.0.join("p"))
        .iter()
        .filter(|h| text_at(h, &["branch"]).as_deref() == Some(&branch))
        .any(|h| format!("{h:?}").contains("project.create_group"));
    assert!(sent, "{ran:?}");
    // The project has what it had.
    assert_eq!(text(&recorded, "value"), "0.010004");
    assert_eq!(p.lpu(), recorded);
}

/// The files below `dir` with their sizes.
fn files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        if entry.file_type().unwrap().is_dir() {
            out.extend(files(&entry.path()));
        } else {
            out.push((entry.path(), entry.metadata().unwrap().len()));
        }
    }
    out.sort();
    out
}

/// `UNC.PROP.MCM.CMD`: the same budget with random values, in two sessions with other threads. Nothing is
/// written, neither to the journal nor to the store.
#[test]
fn the_same_budget_by_monte_carlo() {
    let p = Project::new("mcm-diameter");
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let (before, stored) = (p.entries(), files(&p.0.join("p").join(fid_store::layout::BLOBS_DIR)));
    let run = |threads: f64| {
        let n = CValue::Num;
        let params = [("result", s("C01")), ("seed", n(7.0)), ("threads", n(threads)), ("max_trials", n(40_000.0))];
        p.done(false, "unc.propagate_mcm@1", &params)
    };
    let got = run(2.0);
    assert_eq!(p.entries(), before);
    assert_eq!(run(1.0), got);
    let (u, tolerance) = (u_c("diameter"), number(&got, "tolerance"));
    assert_eq!(tolerance, 5e-9);
    assert!((number(&got, "u") - u).abs() < 2.0 * tolerance, "{}", text(&got, "u"));
    let ends = texts(&got, "interval");
    for (end, k) in ends.iter().zip([-1.959964, 1.959964]) {
        assert!((end.parse::<f64>().unwrap() - (0.010004 + k * u)).abs() < 3.0 * tolerance, "{ends:?}");
    }
    assert_eq!(text(&got, "y"), "0.010004");
    // The command only calculates: the folder of the project is as it was.
    assert!(Digest::parse(&text(&got, "samples_digest")).is_ok());
    assert_eq!(files(&p.0.join("p").join(fid_store::layout::BLOBS_DIR)), stored);
}

/// AC-2.
#[test]
fn without_a_model_there_is_no_number() {
    let p = Project::new("lpu-refused");
    let (code, why) = p.refused(&[("result", s("C01"))]);
    assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
    assert!(why.contains("model_missing") && why.contains("unc.bind_model@1"), "{why}");
    assert_eq!(p.refused(&[("result", s("C99"))]).0, ErrorCode::NotFound);
    let (code, why) = p.refused(&[("result", s("C01")), ("profile", s("lpu-profile@2"))]);
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
}

/// D-108: the program as it is shipped, without a released manifest. A budget can be tried out from beginning to
/// end, and everything that comes of it says what it is.
#[test]
fn the_shipped_program_marks_what_it_calculates() {
    let p = Project::new("lpu-shipped");
    let shipped = |person: bool, command: &str, params: &[(&str, CValue)]| {
        let e = p.call_with(uncertainty::Inputs::default(), person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    };
    let yes = |v: &CValue| get(v, "kernel_unreleased") == &CValue::Bool(true);
    let model = UncertaintyModel::new(diameter()).unwrap();
    let inline = [("inline", s(std::str::from_utf8(model.canonical_json()).unwrap()))];
    assert!(yes(&shipped(false, "unc.validate_model@1", &inline)));
    assert!(yes(&shipped(false, "unc.create_model@1", &inline)));
    let reference = format!("{}#{}", model.id(), model.digest());
    assert!(yes(&shipped(false, "unc.show_model@1", &[("ref", s(&reference))])));
    let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| s(i)).collect());
    let bind = [("model", s(&reference)), ("chars", list(&["C01"])), ("map", list(&DIAMETER))];
    assert!(yes(&shipped(true, "unc.bind_model@1", &bind)));

    let c01 = ("result", s("C01"));
    let n = CValue::Num;
    let mcm = [c01.clone(), ("seed", n(7.0)), ("max_trials", n(20_000.0))];
    for got in [shipped(false, LPU, std::slice::from_ref(&c01)), shipped(false, "unc.propagate_mcm@1", &mcm)] {
        assert_eq!(text(&got, "notice"), "calculated by a version that has not been released");
        assert_eq!(texts(&got, "marks"), ["kernel_unreleased"]);
        assert!(texts(&got, "held_back_by").contains(&"kernel_unreleased".to_owned()));
        assert!(Digest::parse(&text(&got, "kernel_manifest_digest")).is_ok());
    }
    let own = shipped(false, LPU, std::slice::from_ref(&c01));
    close(number(&own, "u_c"), u_c("diameter"));

    // A released program takes over model and binding, checks the model itself, and calculates again.
    let released = p.lpu();
    assert!(texts(&released, "held_back_by").is_empty() && text_at(&released, &["notice"]).is_none());
    assert_ne!(text(&released, "kernel_manifest_digest"), text(&own, "kernel_manifest_digest"));
    // A manifest that is not of this kernel is still refused, and does not become an unreleased one.
    let wrong = uncertainty::Inputs { release_manifest: Some(Arc::new(Released::new())), ..Default::default() };
    let (_, why) = refused(p.call_with(wrong, false, LPU, &[c01]));
    assert!(why.contains("kernel_manifest_unset"), "{why}");
}

/// Rules 3 and 7, and values of files that may be for different parts.
#[test]
fn the_value_of_another_characteristic() {
    let p = Project::new("lpu-other");
    let stated = p.store(difference("stated", Some(0.9)));
    p.bound(false, &stated, &["a:value", "b:C02.value"]);
    let got = p.lpu();
    close(number(&got, "u_c"), u_c("difference"));
    assert!((number(&got, "y") + 4e-6).abs() < 1e-17, "10.004 mm - 10.008 mm");
    // The difference is not what was measured of C01.
    assert_eq!(texts(&got, "marks"), ["value_differs", "value_uncertainty_unknown"]);
    let held = ["value_differs", "value_uncertainty_unknown"];
    assert_eq!(texts(&got, "held_back_by"), held);

    let silent = p.store(difference("silent", None));
    p.bound(false, &silent, &["a:value", "b:C02.value"]);
    let got = p.lpu();
    close(number(&got, "u_c"), 5e-7);
    assert_eq!(texts(&got, "marks"), ["correlation_not_declared", "value_differs", "value_uncertainty_unknown"]);
    assert_eq!(texts(&got, "correlation_not_declared"), ["a/b"]);

    // C03 is in another file, and nobody has said that it is for the same part.
    p.bound(false, &stated, &["a:value", "b:C03.value"]);
    assert_eq!(texts(&p.lpu(), "marks"), ["part_unclear", "value_differs", "value_uncertainty_unknown"]);

    // Its own uncertainty is an obstacle, and that of the evaluated one is not.
    let declare = |id: &str| [("char", s(id)), ("U", s("0.001")), ("unit", s("mm")), ("source", s("gauge cert 1"))];
    p.done(false, "unc.declare_uncertainty@1", &declare("C01"));
    // It is shown, because a new one would take its place.
    let shown = p.lpu();
    let shown = get(&shown, "in_force");
    assert_eq!(
        (text(shown, "U"), text(shown, "k"), text(shown, "method")),
        ("1e-6".into(), "2.0".into(), "DECLARED".into())
    );
    p.done(false, "unc.declare_uncertainty@1", &declare("C03"));
    let (code, why) = p.refused(&[("result", s("C01"))]);
    assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
    assert!(why.contains("value_uncertainty_unresolved"), "{why}");
}

/// Rule 5: a distribution that ends at zero is not moved.
#[test]
fn a_one_sided_effect_gets_no_value() {
    let p = Project::new("lpu-one-sided");
    let q = |value| Quantity { value, unit: M };
    let terms = [
        (1.0, input("a", "length", normal(0.0, 3e-7, M))),
        (1.0, input("b", "length", Distribution::rect(q(0.0), q(2e-6)).unwrap())),
    ];
    let model = p.store(budget("one-sided", "C01", &terms, None));
    let (code, why) = refused(p.bind(false, &model, &["a:model", "b:value"]));
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
    assert!(why.contains("one_sided_distribution_mapped: b"), "{why}");
    p.bound(false, &model, &["a:value", "b:model"]);
    // Its mean of 1 um is part of what the model says.
    let got = p.lpu();
    assert!((number(&got, "y") - 0.010005).abs() < 1e-17);
    assert_eq!(texts(&got, "marks"), ["value_differs"]);
}

/// A stage is one measured part. The other value is that of the same part, whichever stage is active.
#[test]
fn the_other_value_is_of_the_same_part() {
    let p = Project::empty("lpu-stages");
    let run = p.run("P1");
    p.stage(&run, "SN-1");
    p.import("sn1", &[("C01", "10.004"), ("C02", "10.001")]);
    let first = p.result();
    p.bound(false, &p.store(difference("stated", Some(0.9))), &["a:value", "b:C02.value"]);
    let of = |result: &str| p.done(false, LPU, &[("result", s(result))]);
    let alone = of(&first);
    assert!((number(&alone, "y") - 3e-6).abs() < 1e-17);

    p.stage(&run, "SN-2");
    p.import("sn2", &[("C01", "10.007"), ("C02", "9.992")]);
    assert_eq!(of(&first), alone, "10.004 mm - 10.001 mm, and not - 9.992 mm");
    assert!((number(&of("C01"), "y") - 15e-6).abs() < 1e-17);

    // A part without the other value has no number, and what is missing is said.
    p.stage(&run, "SN-3");
    p.import("sn3", &[("C01", "10.002")]);
    let (code, why) = p.refused(&[("result", s("C01"))]);
    assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
    assert!(why.contains("result_not_found") && why.contains("has none of it"), "{why}");

    // Nor one with two of them. What helps is said, and it is not to choose a stage.
    p.stage(&run, "SN-4");
    p.import("sn4", &[("C01", "10.002"), ("C02", "9.999")]);
    p.import("sn4-again", &[("C02", "9.998")]);
    let (_, why) = p.refused(&[("result", s("C01"))]);
    assert!(why.contains("result_ambiguous") && why.contains("a stage of its own"), "{why}");

    // Nor does it matter that the active stage is of another plan.
    p.stage(&p.run("P2"), "SN-1");
    p.import("other", &[("C01", "10.000"), ("C02", "9.991")]);
    assert_eq!(of(&first), alone);
}

/// D-089 rule 1: a sum corrects the value as well, once an input that nobody measured has a mean.
#[test]
fn a_model_whose_value_is_not_the_measured_one_is_held_back() {
    let p = Project::new("lpu-differs");
    let terms = [
        (1.0, input("indication", "length", normal(0.0, 4e-7, M))),
        (-1.15e-7, input("temperature", "temperature", normal(2.0, 0.3, K))),
    ];
    let model = p.store(budget("corrects", "C01", &terms, None));
    p.bound(true, &model, &["indication:value", "temperature:model"]);
    let got = p.lpu();
    assert!((number(&got, "y") - (0.010004 - 2.3e-7)).abs() < 1e-15);
    assert_eq!(texts(&got, "held_back_by"), ["value_differs"]);
    // Nor does it use the value at all.
    p.bound(true, &model, &["indication:model", "temperature:model"]);
    let got = p.lpu();
    assert!((number(&got, "y") + 2.3e-7).abs() < 1e-20);
    assert_eq!(texts(&got, "held_back_by"), ["value_differs"]);
}

/// Rules 1 and 6: a model with the shipped thermal operator is made for one length and corrects the value.
#[test]
fn a_model_with_the_thermal_operator_is_held_back() {
    let p = Project::new("lpu-thermal");
    let alpha = |u| normal(1.15e-5, u, UnitCode::PerKelvin);
    let mut parts = budget(
        "thermal",
        "C01",
        &[
            (1.0, input("indication", "length", normal(0.0, 4e-7, M))),
            (-1.0, input("expansion", "length", normal(0.0, 1e-7, M))),
        ],
        None,
    );
    // The second term comes from the operator instead of an input.
    parts.inputs.retain(|i| i.id != "expansion");
    parts
        .inputs
        .extend([input("alpha", "thermal_expansion", alpha(1e-6)), input("t", "temperature", normal(295.15, 0.3, K))]);
    let ports = fid_kunc::contrib::thermal::INPUT_PORTS;
    let (algorithm_id, algorithm_version) = split("unc.contrib.thermal@1.0.0");
    let kinds = ["temperature", "thermal_expansion"];
    let of = |unit| if unit == K { ("t", kinds[0]) } else { ("alpha", kinds[1]) };
    parts.operators.push(OperatorNode {
        id: "thermal".into(),
        algorithm_id,
        algorithm_version,
        params: Json::Obj(vec![("length".into(), Json::Str(format!("{:016x}", 0.01f64.to_bits())))]),
        ports_in: ports[..2]
            .iter()
            .map(|(name, unit)| InPort {
                name: (*name).into(),
                quantity_kind: of(*unit).1.into(),
                unit: *unit,
                arity: 1,
            })
            .collect(),
        ports_out: vec![OutPort {
            name: fid_kunc::contrib::thermal::OUTPUT_PORT.into(),
            quantity_kind: "length".into(),
            unit: M,
        }],
    });
    for e in &mut parts.edges {
        if e.from.node == "expansion" {
            e.from = at("thermal", fid_kunc::contrib::thermal::OUTPUT_PORT);
        }
    }
    parts.edges.extend(ports[..2].iter().map(|(n, u)| Edge { from: at(of(*u).0, "value"), to: at("thermal", n) }));
    let model = p.store(parts);
    p.bound(false, &model, &["indication:value", "alpha:model", "t:model"]);
    let got = p.lpu();
    assert_eq!(texts(&got, "marks"), ["corrections_unknown", "operator_size_fixed", "value_differs"]);
    let [note] = rows(&got, "operators") else { panic!("{got:?}") };
    assert_eq!((text(note, "operator"), text(note, "size")), ("thermal".into(), "length=0.01".into()));
    // By hand: 2 K above 20 degrees make 10 mm of steel 0.23 um longer, which the model takes off.
    assert!((number(&got, "y") - (0.010004 - 2.3e-7)).abs() < 1e-15);
    let terms = [4e-7, 0.01 * 2.0 * 1e-6, 0.01 * 1.15e-5 * 0.3_f64];
    let want = terms.iter().map(|t| t * t).sum::<f64>().sqrt();
    assert!((number(&got, "u_c") - want).abs() < 1e-9 * want);
}

const AUTO: &str = "unc.propagate_auto@1";
const COMMIT: &str = "unc.propagate_commit@1";

fn seeded(result: &str) -> [(&'static str, CValue); 2] {
    [("result", s(result)), ("seed", CValue::Num(7.0))]
}

fn attach(result: &str, digest: &str) -> Vec<(&'static str, CValue)> {
    seeded(result).into_iter().chain([("statement", s(digest))]).collect()
}

/// `UNC.PROP.SELECT` AC-4 and AC-5 in a real project: calculated by a script, attached, and used by a decision. Every call is a session of its own.
#[test]
fn an_uncertainty_is_attached_and_decides() {
    let p = Project::new("select-attach");
    // Without a model it says so, and the explanation names both ways out.
    let none = p.done(false, AUTO, &seeded("C01"));
    assert_eq!((text(&none, "class"), text(&none, "reason")), ("UEC-0".into(), "model_missing".into()));
    let e = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    let fixes: Vec<String> = rows(&e, "fixes").iter().map(|f| text(f, "command")).collect();
    assert_eq!(fixes, [AUTO, "unc.declare_uncertainty@1"]);

    let model = p.store(diameter());
    p.bound(true, &model, &DIAMETER);
    let before = p.entries();
    let got = p.done(false, AUTO, &seeded("C01"));
    assert_eq!(p.entries(), before, "nothing is journaled");
    let digest = text(&got, "statement_digest");
    assert!(texts(&got, "held_back_by").is_empty() && text_at(&got, &["notice"]).is_none());

    let decide = |p: &Project| {
        let rule = [("result", s("C01")), ("rule", s("dr:simple-acceptance@1"))];
        p.done(false, "decide.evaluate_rule@1", &rule)
    };
    assert_eq!(text(&decide(&p), "uncertainty_class"), "UEC-0");
    // A wrong digest commits nothing.
    let (code, why) = refused(p.call(false, COMMIT, &attach("C01", &format!("sha256:{}", "0".repeat(64)))));
    assert_eq!((code, p.entries()), (ErrorCode::Conflict, before), "{why}");
    assert!(why.contains("stale_statement") && why.contains(&digest), "{why}");

    let done = p.done(false, COMMIT, &attach("C01", &digest));
    assert_eq!(p.entries(), before + 1);
    assert_eq!(
        (text(get(&done, "attached"), "author_kind"), get(&done, "in_force")),
        ("script".into(), &CValue::Bool(true))
    );
    let stored = text(get(&done, "attached"), "statement_digest");
    // The decision and the explanation use it, and the statement is found by its digest.
    let d = decide(&p);
    assert_eq!((text(&d, "statement_digest"), text(&d, "uncertainty_class")), (stored.clone(), "UEC-1".into()));
    close(number(&d, "U"), 2.0 * u_c("diameter"));
    let e = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    assert_eq!((text(&e, "label"), rows(&e, "contributors").len()), ("evaluated".into(), 4));
    assert_eq!(text(get(&e, "method"), "author_kind"), "script");
    // Another seed is another calculation, also where no number changes.
    let mut other = attach("C01", &digest);
    other[1].1 = CValue::Num(8.0);
    let (_, why) = refused(p.call(true, COMMIT, &other));
    assert!(why.contains("stale_statement"), "{why}");
    // Another result has nothing of it.
    let other = p.done(false, "unc.explain_result@1", &[("result", s("C02"))]);
    assert_eq!(text(&other, "class"), "UEC-0");
    let (_, why) = refused(p.call(false, COMMIT, &attach("C01", &digest)));
    assert!(why.contains("already_attached"), "{why}");

    // Nor does a person have to do it again: it counts, and a second time is refused.
    let (_, why) = refused(p.call(true, COMMIT, &attach("C01", &digest)));
    assert!(why.contains("already_attached"), "{why}");
    let now = stored;

    // It goes before a declaration, and a new binding changes the statement that would come out, not this one.
    let declare = [("char", s("C01")), ("U", s("0.1")), ("unit", s("um")), ("source", s("cert"))];
    p.done(true, "unc.declare_uncertainty@1", &declare);
    p.bound(true, &model, &["indication:C01.value", "probe:model", "form_dev:model", "temperature:model"]);
    assert_eq!(text(&decide(&p), "statement_digest"), now);
    let (_, why) = refused(p.call(true, COMMIT, &attach("C01", &digest)));
    assert!(why.contains("stale_statement"), "{why}");
}

const BUDGET: &str = "unc.show_budget@1";

/// `UNC.UEC.BUDGET` AC-1, AC-4 and AC-5 in a real project: the budget of the fixture, before and after it was attached.
#[test]
fn the_budget_of_a_diameter() {
    let p = Project::new("budget");
    let c01 = [("result", s("C01"))];
    let (code, why) = refused(p.call(false, BUDGET, &c01));
    assert_eq!(code, ErrorCode::PreconditionFailed);
    assert!(why.contains("model_missing") && why.contains("unc.bind_model@1"), "{why}");
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let before = p.entries();
    let got = p.done(false, BUDGET, &c01);
    let inputs = rows(&got, "inputs");
    let ids: Vec<String> = inputs.iter().map(|i| text(i, "input")).collect();
    assert_eq!(ids, ["indication", "probe", "form_dev", "temperature"]);
    let u = u_c("diameter");
    let want = [4e-7, 2.0 * 1.5e-7, 2.5e-7, 2.875e-7 * 0.3];
    for (row, want) in inputs.iter().zip(want) {
        close(number(row, "contribution"), want);
        assert!((number(row, "share") - want * want / (u * u)).abs() < 1e-12, "{row:?}");
    }
    let calculated = p.done(false, AUTO, &seeded("C01"));
    for key in ["u_c", "k", "U", "y"] {
        assert_eq!(text(&got, key), text(get(&calculated, "lpu"), key), "{key}");
    }
    assert_eq!((get(&got, "in_force_is_this"), text_at(&got, &["notice"])), (&CValue::Bool(false), None));
    assert_eq!(p.entries(), before, "nothing is journaled");

    p.done(false, COMMIT, &attach("C01", &text(&calculated, "statement_digest")));
    assert_eq!(get(&p.done(false, BUDGET, &c01), "in_force_is_this"), &CValue::Bool(true));
    // Another model gives another budget, and what was attached stays in force.
    p.bound(false, &p.store(difference("other", Some(0.5))), &["a:value", "b:model"]);
    let got = p.done(false, BUDGET, &c01);
    assert_eq!((get(&got, "in_force_is_this"), texts(&got, "correlated").len()), (&CValue::Bool(false), 2));
    close(number(get(&got, "in_force"), "U"), 2.0 * u);

    // The program as it is shipped says what it is, also on paper.
    for format in ["table", "csv"] {
        let params = [("result", s("C01")), ("format", s(format))];
        let got = p.call_with(uncertainty::Inputs::default(), false, BUDGET, &params).result.unwrap();
        let said = "calculated by a version that has not been released";
        assert_eq!(text(&got, "notice"), said);
        assert!(texts(&got, "printout").iter().any(|l| l.contains(said)), "{got:?}");
        assert!(texts(&got, "held_back_by").contains(&"kernel_unreleased".to_owned()));
    }
}

/// One file in two stages gives two results with one ID. What is attached to one is not that of the other, and it
/// needs the values that the model took to be there.
#[test]
fn an_attached_uncertainty_is_that_of_one_measurement() {
    let p = Project::empty("select-stages");
    let run = p.run("P1");
    let removed = p.stage(&run, "SN-1");
    p.import("same", &[("C01", "10.004"), ("C02", "10.001")]);
    p.bound(false, &p.store(difference("stated", Some(0.9))), &["a:value", "b:C02.value"]);
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    let first = text(get(&p.done(false, COMMIT, &attach("C01", &digest)), "attached"), "statement_digest");
    let explain = |p: &Project| p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    let class = |p: &Project| text(&explain(p), "class");
    assert_eq!(class(&p), "UEC-1");
    p.stage(&run, "SN-2");
    p.import("same", &[("C01", "10.004"), ("C02", "10.001")]);
    assert_eq!(class(&p), "UEC-0");
    // It is the same measurement, so what was attached there stays in sight, also behind a much smaller one.
    let shown = |v: &CValue| text(get(v, "replaced"), "statement_digest");
    assert_eq!(shown(&explain(&p)), first);
    p.bound(
        false,
        &p.store(budget("small", "C01", &[(1.0, input("a", "length", normal(0.0, 1e-9, M)))], None)),
        &["a:value"],
    );
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    let done = p.done(false, COMMIT, &attach("C01", &digest));
    for answer in [&done, &explain(&p), &p.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))])] {
        assert_eq!(shown(answer), first);
        // It is far below the one before, and 0.002 um is less than any length measuring machine reaches.
        let warnings = texts(answer, "warnings");
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("less than half of another one"), "{warnings:?}");
        assert!(warnings[1].contains("0.000002 mm is smaller than length measuring machines reach"), "{warnings:?}");
    }
    // The flag is about the first of the two warnings only.
    let declared = [("char", s("C02")), ("U", s("0.05")), ("unit", s("um")), ("source", s("cert"))];
    assert_eq!(texts(&p.done(false, "unc.declare_uncertainty@1", &declared), "warnings").len(), 1);
    let flagged = |id: &str| {
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s(id))]);
        (texts(&d, "warnings").len(), texts(&d, "flags").contains(&"uncertainty_much_smaller".to_owned()))
    };
    assert_eq!((flagged("C01"), flagged("C02")), ((2, true), (1, false)));
    // Also once that stage is removed: its data stays in the project.
    p.done(true, "project.remove_stage@1", &[("stage", s(&removed))]);
    assert_eq!(shown(&explain(&p)), first);
    // A file with another value is another measurement.
    p.stage(&run, "SN-3");
    p.import("other", &[("C01", "10.003"), ("C02", "10.001")]);
    assert!(text_at(&explain(&p), &["replaced", "U"]).is_none());
}

/// D-108: the shipped program attaches its uncertainty with the mark. Nothing is decided by it, a declared one goes
/// before it, and both are shown with their values.
#[test]
fn the_shipped_program_attaches_with_the_mark() {
    let p = Project::new("select-shipped");
    let shipped = |person: bool, command: &str, params: &[(&str, CValue)]| {
        let e = p.call_with(uncertainty::Inputs::default(), person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    };
    let model = UncertaintyModel::new(diameter()).unwrap();
    let inline = [("inline", s(std::str::from_utf8(model.canonical_json()).unwrap()))];
    shipped(true, "unc.create_model@1", &inline);
    let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| s(i)).collect());
    let reference = format!("{}#{}", model.id(), model.digest());
    let bind = [("model", s(&reference)), ("chars", list(&["C01"])), ("map", list(&DIAMETER))];
    shipped(true, "unc.bind_model@1", &bind);

    let words = "calculated by a version that has not been released";
    let got = shipped(false, AUTO, &seeded("C01"));
    assert_eq!((text(&got, "notice").as_str(), texts(&got, "held_back_by")), (words, vec!["kernel_unreleased".into()]));
    let done = shipped(true, COMMIT, &attach("C01", &text(&got, "statement_digest")));
    assert_eq!((text(&done, "notice").as_str(), get(&done, "in_force")), (words, &CValue::Bool(true)));
    let ask = |command: &str| shipped(false, command, &[("result", s("C01"))]);
    let rule = [("result", s("C01")), ("rule", s("dr:simple-acceptance@1"))];
    let d = shipped(false, "decide.evaluate_rule@1", &rule);
    assert_eq!((text(&d, "outcome"), text(&d, "reason")), ("NOT_DECIDABLE".into(), "kernel_unreleased".into()));
    assert_eq!(text(&d, "notice"), words);
    assert_eq!(text(get(&ask("unc.explain_result@1"), "method"), "notice"), words);

    let declare = [("char", s("C01")), ("U", s("0.1")), ("unit", s("um")), ("source", s("cert"))];
    shipped(true, "unc.declare_uncertainty@1", &declare);
    let calculated = text(get(&done, "attached"), "U");
    let d = shipped(false, "decide.evaluate_rule@1", &rule);
    assert_eq!((text(&d, "outcome"), text(&d, "U")), ("CONFORMS".into(), "1e-7".into()));
    for shown in [d, ask("unc.explain_result@1"), shipped(false, AUTO, &seeded("C01"))] {
        let other = get(&shown, "calculated_not_used");
        assert_eq!((text(other, "U"), text(other, "notice").as_str()), (calculated.clone(), words));
    }
    // A released program calculates again: its statement has another digest and goes before the declaration.
    let again = p.done(false, AUTO, &seeded("C01"));
    assert!(texts(get(&again, "uncertainty"), "marks").is_empty());
    let done = p.done(true, COMMIT, &attach("C01", &text(&again, "statement_digest")));
    assert_eq!(get(&done, "in_force"), &CValue::Bool(true));
    let d = p.done(false, "decide.evaluate_rule@1", &rule);
    assert_eq!((text(&d, "U"), text_at(&d, &["notice"])), (text(get(&done, "attached"), "U"), None));
}

/// What a person looked at is what is attached: with another value in the active stage the statement is another one,
/// though a straight line gives the same U.
#[test]
fn a_changed_value_is_noticed() {
    let p = Project::empty("select-stale");
    let run = p.run("P1");
    p.stage(&run, "SN-1");
    p.import("one", &[("C01", "10.004")]);
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.stage(&run, "SN-2");
    p.import("two", &[("C01", "10.0099")]);
    let before = p.entries();
    let (code, why) = refused(p.call(false, COMMIT, &attach("C01", &digest)));
    assert_eq!((code, p.entries()), (ErrorCode::Conflict, before), "{why}");
}

/// D-072 and D-118: what a script attaches counts like what a person states. The one before stays visible with its author,
/// and an uncertainty that is much smaller says so in the decision.
#[test]
fn the_last_uncertainty_counts_and_the_one_before_is_shown() {
    let p = Project::empty("select-order");
    p.import("one", &[("C01", "10.0085")]);
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let decide = || {
        let rule = [("result", s("C01")), ("rule", s("dr:guard-band(r=1)@1"))];
        p.done(false, "decide.evaluate_rule@1", &rule)
    };
    let declare = [("char", s("C01")), ("U", s("5")), ("unit", s("um")), ("source", s("cert"))];
    p.done(true, "unc.declare_uncertainty@1", &declare);
    assert_eq!(text(&decide(), "outcome"), "NONCONFORMS");
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    let done = p.done(false, COMMIT, &attach("C01", &digest));
    assert_eq!(get(&done, "in_force"), &CValue::Bool(true));
    let d = decide();
    assert_eq!((text(&d, "outcome"), text(&d, "U")), ("CONFORMS".into(), text(get(&done, "attached"), "U")));
    for answer in [&d, &p.done(false, "unc.explain_result@1", &[("result", s("C01"))])] {
        let other = get(answer, "declared_not_used");
        assert_eq!((text(other, "U"), text(other, "author_kind")), ("5e-6".into(), "human".into()));
        assert_eq!(texts(answer, "warnings").len(), 1);
    }
    assert!(texts(&d, "flags").contains(&"uncertainty_much_smaller".to_owned()));
    assert_eq!(texts(&done, "warnings").len(), 1);

    // Attached again after a comparison by another author: the first one is what it replaced.
    let compared = p.done(false, "unc.compare_methods@1", &seeded("C01"));
    let mut params = attach("C01", &text(&compared, "statement_digest"));
    params.push(("kind", s("compared")));
    let again = p.done(true, COMMIT, &params);
    let first = text(get(&done, "attached"), "statement_digest");
    assert_eq!(
        (text(&again, "supersedes"), text(get(&again, "replaced"), "author_kind")),
        (first.clone(), "script".into())
    );
    let e = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    assert_eq!(text(get(&e, "method"), "author_kind"), "human");
    assert_eq!(text(get(&e, "replaced"), "statement_digest"), first);
}

/// Attached again and again, the large one before stays in sight.
#[test]
fn another_calculation_does_not_hide_the_largest_one() {
    let p = Project::empty("select-largest");
    p.import("one", &[("C01", "10.0085")]);
    let wide = [(1.0, input("indication", "length", normal(0.0, 4e-6, M)))];
    let attach_it = |kind: &str, seed: f64| {
        let command = if kind == "auto" { AUTO } else { "unc.compare_methods@1" };
        let asked = [("result", s("C01")), ("seed", CValue::Num(seed))];
        let digest = text(&p.done(false, command, &asked), "statement_digest");
        let commit = [&asked[..], &[("statement", s(&digest)), ("kind", s(kind))]].concat();
        p.done(false, COMMIT, &commit)
    };
    p.bound(false, &p.store(budget("wide", "C01", &wide, None)), &["indication:value"]);
    let first = attach_it("auto", 7.0);
    assert!(text_at(&first, &["replaced", "U"]).is_none());
    p.bound(false, &p.store(diameter()), &DIAMETER);
    for (kind, seed) in [("auto", 7.0), ("auto", 8.0), ("compared", 7.0)] {
        let done = attach_it(kind, seed);
        let decided = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))]);
        for answer in [&done, &decided, &p.done(false, "unc.explain_result@1", &[("result", s("C01"))])] {
            assert_eq!(text(get(answer, "replaced"), "U"), "8e-6", "{kind} {seed}");
            assert_eq!(texts(answer, "warnings").len(), 1);
        }
    }
}

/// `UNC.MODEL.BIND` AC-3: a script stores the model, connects it, attaches the uncertainty and binds the rule. The
/// decision can be released, and it says who did all that.
#[test]
fn what_a_script_connected_can_be_released() {
    let p = Project::empty("select-script");
    p.import("one", &[("C01", "10.004")]);
    p.bound(false, &p.store(diameter()), &DIAMETER);
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.done(false, COMMIT, &attach("C01", &digest));
    let chars = CValue::Arr(vec![s("C01")]);
    let rule = [("chars", chars), ("rule", s("dr:guard-band(r=1)@1")), ("reason", s("drawing"))];
    p.done(false, "decide.change_rule@1", &rule);
    let d = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))]);
    assert_eq!((text(&d, "outcome"), get(&d, "releasable")), ("CONFORMS".into(), &CValue::Bool(true)), "{d:?}");
    assert_eq!((text(&d, "uncertainty_author_kind"), text(&d, "rule_author_kind")), ("script".into(), "script".into()));
    assert!(!text(&d, "uncertainty_by").is_empty() && !text(&d, "rule_by").is_empty());
}

fn place_model(name: &str) -> Vec<(&'static str, CValue)> {
    let three = |x: [f64; 3]| CValue::Arr(x.map(CValue::Num).to_vec());
    vec![
        ("name", s(name)),
        ("scan", s("scan-3")),
        ("alignment", s("fit-1")),
        ("registration", s("none")),
        ("place", three([0.2, 0.0, 0.0])),
        ("normal", three([0.0, 0.0, 1.0])),
        ("centre", three([0.0; 3])),
        ("shift", three([5e-7; 3])),
        ("turn", three([5e-6; 3])),
        ("u_noise", CValue::Num(1e-6)),
    ]
}

/// D-130 again, for every other way to a verdict: the uncertainty of the place was looked at and never attached, a second
/// scan came in, another model was attached after it. A characteristic that gets the model of a probe is decided again.
#[test]
fn a_place_of_a_scan_stays_one_whatever_is_attached() {
    let p = Project::empty("select-place-ways");
    let run = p.run("P1");
    p.stage(&run, "SN-1");
    p.import("one", &[("C01", "10.004")]);
    let made = p.done(false, "unc.derive_place_model@1", &place_model("p17"));
    p.done(false, "unc.create_model@1", &[("inline", get(&made, "model").clone())]);
    let chars = CValue::Arr(vec![s("C01")]);
    // The rule of a result from a file decides nothing, and another one would not help this place either.
    let fixes = || {
        let why = p.done(false, "decide.explain_decision@1", &[("result", s("C01"))]);
        (text(get(&why, "decision"), "reason"), rows(&why, "fixes").len())
    };
    assert_eq!(fixes(), ("label_only".into(), 1));
    let bind =
        [("model", get(&made, "reference").clone()), ("chars", chars.clone()), ("map", get(&made, "map").clone())];
    p.done(false, "unc.bind_model@1", &bind);
    assert_eq!(fixes(), ("label_only".into(), 0));
    let cert =
        [("char", s("C01")), ("U", s("0.0004")), ("unit", s("mm")), ("source", s("cert")), ("coverage_p", s("0.95"))];
    p.done(false, "unc.declare_uncertainty@1", &cert);
    let no_verdict = |when: &str| {
        for rule in ["dr:simple-acceptance@1", "dr:guard-band(r=1)@1", "dr:iso14253-1:2017/default@1"] {
            let ask = [("result", s("C01")), ("rule", s(rule)), ("risk", CValue::Bool(true))];
            let what_if = p.done(false, "decide.evaluate_rule@1", &ask);
            let set = [("chars", chars.clone()), ("rule", s(rule)), ("reason", s("drawing"))];
            p.done(false, "decide.change_rule@1", &set);
            let own = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01")), ("risk", CValue::Bool(true))]);
            for d in [what_if, own] {
                let said = (text(&d, "outcome"), text(&d, "reason"));
                assert_eq!(said, ("NOT_DECIDABLE".into(), "sampled_only".into()), "{when} {rule} {d:?}");
                let CValue::Obj(all) = &d else { panic!() };
                assert!(!all.contains_key("p") && !all.contains_key("risk"), "{when} {rule} {d:?}");
                assert_eq!(get(&d, "releasable"), &CValue::Bool(false));
                assert!(texts(&d, "flags").contains(&"sampled_only".to_owned()));
                assert!(texts(&d, "warnings").iter().any(|w| w.contains("place of a scan")), "{when} {d:?}");
            }
        }
        let why = p.done(false, "decide.explain_decision@1", &[("result", s("C01"))]);
        assert!(rows(&why, "fixes").is_empty(), "nothing makes it decidable: {why:?}");
    };
    no_verdict("never attached");
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.done(false, COMMIT, &attach("C01", &digest));
    p.stage(&run, "SN-2");
    p.import("two", &[("C01", "10.003")]);
    no_verdict("a second scan");
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.done(false, COMMIT, &attach("C01", &digest));
    // The model of a probe, attached to the same result.
    let probe = budget("probe", "C01", &[(1.0, input("a", "length", normal(0.0, 1e-6, M)))], None);
    p.bound(false, &p.store(probe), &["a:value"]);
    no_verdict("another model bound");
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.done(false, COMMIT, &attach("C01", &digest));
    no_verdict("another model attached");
    let e = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    assert!(texts(&e, "warnings").iter().any(|w| w.contains("place of a scan")), "{e:?}");
    // Measured with that probe, it is another result, and no longer of a scan.
    p.stage(&run, "SN-3");
    p.import("three", &[("C01", "10.002")]);
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    p.done(false, COMMIT, &attach("C01", &digest));
    let d = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01")), ("rule", s("dr:simple-acceptance@1"))]);
    assert_eq!(text(&d, "outcome"), "CONFORMS", "{d:?}");
}

/// D-130: a characteristic that is measured with a probe and then scanned, or the other way round. Each result is what it
/// was evaluated as, whatever model is bound afterwards, and one that nothing speaks for is not decided.
#[test]
fn a_probe_and_a_scan_of_one_characteristic_stay_apart() {
    let p = Project::empty("select-place-probe");
    let run = p.run("P1");
    let chars = CValue::Arr(vec![s("C01")]);
    let probe = p.store(budget("probe", "C01", &[(1.0, input("a", "length", normal(0.0, 1e-6, M)))], None));
    let made = p.done(false, "unc.derive_place_model@1", &place_model("p17"));
    p.done(false, "unc.create_model@1", &[("inline", get(&made, "model").clone())]);
    let scan = |map: &CValue| {
        let bind = [("model", get(&made, "reference").clone()), ("chars", chars.clone()), ("map", map.clone())];
        p.done(false, "unc.bind_model@1", &bind);
    };
    let evaluate = || {
        let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
        p.done(false, COMMIT, &attach("C01", &digest));
    };
    let decide = |result: &str| {
        let ask = [("result", s(result)), ("rule", s("dr:guard-band(r=1)@1"))];
        let d = p.done(false, "decide.evaluate_rule@1", &ask);
        (text(&d, "result"), text(&d, "outcome"), d)
    };
    p.stage(&run, "SN-1");
    p.import("one", &[("C01", "10.004"), ("C02", "10.003")]);
    p.bound(false, &probe, &["a:value"]);
    evaluate();
    let (first, outcome, _) = decide("C01");
    assert_eq!(outcome, "CONFORMS");
    let cert = |c: &str| {
        let cert = [("char", s(c)), ("U", s("0.0004")), ("unit", s("mm")), ("source", s("cert"))];
        p.done(false, "unc.declare_uncertainty@1", &cert);
    };
    cert("C01");
    // The scan is a new result, and its uncertainty is never attached.
    p.stage(&run, "SN-2");
    p.import("two", &[("C01", "10.005")]);
    scan(get(&made, "map"));
    let (second, outcome, d) = decide("C01");
    assert!(second != first && outcome == "NOT_DECIDABLE" && text(&d, "reason") == "sampled_only", "{d:?}");
    assert_eq!(decide(&first).1, "CONFORMS", "the binding came after it");
    // The model of the probe is bound for the next part. The scan stays a scan.
    p.bound(false, &probe, &["a:value"]);
    let (_, outcome, d) = decide(&second);
    assert!(outcome == "NOT_DECIDABLE" && texts(&d, "warnings")[0].contains("Never do that for a scan"), "{d:?}");
    assert!(texts(&d, "warnings")[0].contains(&format!("by its ID {second} and not")), "{d:?}");
    assert_eq!(get(&d, "releasable"), &CValue::Bool(false));
    let (_, outcome, d) = decide(&first);
    assert!(outcome == "CONFORMS" && texts(&d, "warnings")[0].contains("was scanned as well"), "{d:?}");
    assert_eq!(get(&d, "releasable"), &CValue::Bool(false), "a what-if");
    // Nothing says of the next result what it is, until it is evaluated with that model.
    p.stage(&run, "SN-3");
    p.import("three", &[("C01", "10.002"), ("C02", "10.003")]);
    assert_eq!(decide("C01").1, "NOT_DECIDABLE");
    evaluate();
    assert_eq!(decide("C01").1, "CONFORMS");
    // A place model can take the value of the scan from another characteristic, which is then of that scan too.
    cert("C02");
    assert_eq!(decide("C02").1, "CONFORMS");
    let CValue::Arr(map) = get(&made, "map") else { panic!() };
    let other = |m: &CValue| if *m == s("noise:value") { s("noise:C02.value") } else { m.clone() };
    scan(&CValue::Arr(map.iter().map(other).collect()));
    assert_eq!(decide("C02").1, "NOT_DECIDABLE");
}

/// D-130: a place of a scan gets its uncertainty and no verdict, under any rule, with a released program, and also when
/// somebody declares another uncertainty beside it. Whoever reads the attached number hears what it belongs to.
#[test]
fn a_place_of_a_scan_is_described_and_not_decided() {
    let p = Project::empty("select-place");
    p.import("one", &[("C01", "10.004")]);
    let ask = place_model("p17");
    let made = p.done(false, "unc.derive_place_model@1", &ask);
    p.done(false, "unc.create_model@1", &[("inline", get(&made, "model").clone())]);
    let chars = CValue::Arr(vec![s("C01")]);
    let bind =
        [("model", get(&made, "reference").clone()), ("chars", chars.clone()), ("map", get(&made, "map").clone())];
    p.done(false, "unc.bind_model@1", &bind);
    let got = p.done(false, AUTO, &seeded("C01"));
    assert_eq!(texts(&got, "held_back_by"), ["sampled_only"]);
    let done = p.done(false, COMMIT, &attach("C01", &text(&got, "statement_digest")));
    let explain = || p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    let told = |v: &CValue| texts(v, "warnings").iter().any(|w| w.contains("one place of one scan with one alignment"));
    assert!(told(&done) && told(&explain()), "{done:?}");
    for declared in [false, true] {
        if declared {
            let cert = [("char", s("C01")), ("U", s("0.02")), ("unit", s("mm")), ("source", s("cert"))];
            p.done(false, "unc.declare_uncertainty@1", &cert);
        }
        for rule in ["dr:simple-acceptance@1", "dr:iso14253-1:2017/default@1", "dr:guard-band(r=1)@1"] {
            let set = [("chars", chars.clone()), ("rule", s(rule)), ("reason", s("drawing"))];
            p.done(false, "decide.change_rule@1", &set);
            let ask = [("result", s("C01")), ("risk", CValue::Bool(true))];
            let d = p.done(false, "decide.evaluate_rule@1", &ask);
            assert_eq!(
                (text(&d, "outcome"), text(&d, "reason")),
                ("NOT_DECIDABLE".into(), "sampled_only".into()),
                "{rule}"
            );
            assert_eq!(get(&d, "releasable"), &CValue::Bool(false));
            let CValue::Obj(all) = &d else { panic!() };
            assert!(!all.contains_key("p") && !all.contains_key("risk") && told(&d), "{d:?}");
            assert!(number(&d, "U") < 1e-5, "that of the place and not the declared one: {d:?}");
        }
    }
    let why = p.done(false, "decide.explain_decision@1", &[("result", s("C01"))]);
    assert!(format!("{why:?}").contains("one place of one scan"), "{why:?}");
    // The program as it is shipped: a declared uncertainty goes before what it calculates, but not for such a place.
    let shipped = |command: &str, params: &[(&str, CValue)]| {
        let e = p.call_with(uncertainty::Inputs::default(), false, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    };
    let digest = text(&shipped(AUTO, &seeded("C01")), "statement_digest");
    let done = shipped(COMMIT, &attach("C01", &digest));
    assert_eq!(texts(get(&done, "attached"), "marks"), ["kernel_unreleased", "sampled_only"]);
    let d = shipped("decide.evaluate_rule@1", &[("result", s("C01"))]);
    assert_eq!((text(&d, "outcome"), text(&d, "reason")), ("NOT_DECIDABLE".into(), "sampled_only".into()), "{d:?}");
}

/// `UNC.UEC.BUDGET` AC-6 with the command itself: the characteristic of a file may be called anything, and a reader of
/// CSV gets the name back in its field.
#[test]
fn any_name_survives_the_csv_of_a_budget() {
    let p = Project::empty("budget-names");
    let name = r#"=1+1,"x" y"#;
    let quoted = format!("\"{}\"", name.replace('"', "\"\""));
    p.import("one", &[(&quoted, "10.004")]);
    // A name in a model is of a narrower kind, so this model names none.
    let mut parts = budget("any", "C01", &[(1.0, input("indication", "length", normal(0.0, 4e-7, M)))], None);
    parts.outputs[0].characteristic = None;
    let model = p.store(parts);
    let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| s(i)).collect());
    let bind = [("model", s(&model)), ("chars", list(&[name])), ("map", list(&["indication:value"]))];
    p.done(false, "unc.bind_model@1", &bind);
    let got = p.done(false, BUDGET, &[("result", s(name)), ("format", s("csv"))]);
    assert_eq!(get(&got, "printout_only"), &CValue::Bool(true));
    let rows: Vec<Vec<String>> = texts(&got, "printout").iter().map(|l| fields(l)).collect();
    assert!(rows.iter().all(|r| r.len() == 11), "{rows:?}");
    let own = rows.iter().find(|r| r[1] == "indication").unwrap();
    assert_eq!(own[7], text(&got, "characteristic"));
    assert!(own[7].ends_with(name));
}

/// The fields of one line of RFC 4180.
fn fields(line: &str) -> Vec<String> {
    let (mut out, mut quoted, mut chars) = (vec![String::new()], false, line.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => out.last_mut().unwrap().push(chars.next().unwrap()),
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// D-076, 9: what the shipped program stores of models, bindings and uncertainties replays from the entries alone,
/// without the files. `replay_record.rs` relies on this for every command of `unc` that commits.
#[test]
fn what_the_shipped_program_stores_replays() {
    use fid_compose::observe::AUDITED;
    use std::collections::BTreeSet;
    let p = Project::new("unc-replay");
    let shipped = |person: bool, command: &str, params: &[(&str, CValue)]| {
        // Without inputs of a host, whose entries would say that they lack them.
        let e = p.call_on(Composition::workspace().unwrap(), person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    };
    let input = p.0.join("in");
    let model = UncertaintyModel::new(diameter()).unwrap();
    std::fs::write(input.join("model.json"), model.canonical_json()).unwrap();
    std::fs::write(input.join("tracker.json"), fixture("unc/inst/tracker_example.json")).unwrap();
    shipped(false, "unc.create_model@1", &[("file", s("root:in/model.json"))]);
    let reference = format!("{}#{}", model.id(), model.digest());
    let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| s(i)).collect());
    let bind = [("model", s(&reference)), ("chars", list(&["C01"])), ("map", list(&DIAMETER))];
    shipped(true, "unc.bind_model@1", &bind);
    shipped(true, "unc.adopt_model@1", &[("model", s(&reference))]);
    shipped(false, "unc.import_instrument_model@1", &[("file", s("root:in/tracker.json"))]);
    // The same again stores nothing, and its entry names the file all the same.
    shipped(false, "unc.import_instrument_model@1", &[("file", s("root:in/tracker.json"))]);
    let tracker = [("model", s("im:tracker-example@1.0.0")), ("project", CValue::Bool(true))];
    shipped(false, "unc.bind_instrument_model@1", &tracker);
    let got = shipped(false, AUTO, &seeded("C01"));
    shipped(true, COMMIT, &attach("C01", &text(&got, "statement_digest")));
    let declare = [("char", s("C02")), ("U", s("0.1")), ("unit", s("um")), ("source", s("cert"))];
    shipped(true, "unc.declare_uncertainty@1", &declare);

    std::fs::remove_dir_all(&input).unwrap();
    let report = worker(&p.0.join("p"), &p.0.join("fid-replay-0"), &[]).unwrap();
    let (mut run, mut wrong) = (BTreeSet::new(), Vec::new());
    for e in rows(&report, "entries") {
        let command = text(e, "command");
        if command.starts_with("unc.") && text(e, "outcome") != "IDENTICAL" {
            wrong.push(format!("{e:?}"));
        }
        run.insert(command);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let missing: Vec<_> = AUDITED.iter().filter(|c| c.starts_with("unc.") && !run.contains(**c)).collect();
    assert!(missing.is_empty(), "audited and not run here: {missing:?}");
}

/// D-099: the uncertainty that was attached while recording is calculated again for every part. The digest that
/// was typed is that of the recorded part, so the program has a step that finds the one of its own.
#[test]
fn a_recorded_uncertainty_is_attached_to_the_next_part() {
    let p = Project::empty("select-program");
    let ring = p.run("Ring");
    p.stage(&ring, "zero");
    p.import("zero", &[("C01", "10.004")]);
    p.bound(true, &p.store(diameter()), &DIAMETER);
    p.stage(&ring, "first");
    let row = |file: &str, value: &str| {
        let text = format!("characteristic_id;actual;unit;lsl;usl\nC01;{value};mm;9.99;10.01\n");
        std::fs::write(p.0.join(format!("in/{file}.csv")), text).unwrap();
    };
    row("first", "10.003");
    row("next", "10.007");
    let import = [
        ("create_missing", CValue::Bool(true)),
        ("map", s("root:in/map.json")),
        ("source", s("root:in/first.csv")),
        ("source_software", s("Other CMM")),
        ("source_version", s("1")),
    ];
    let from = p.call(false, "import.results_csv@1", &import).journal_entry_hash.unwrap();
    let digest = text(&p.done(false, AUTO, &seeded("C01")), "statement_digest");
    let to = p.call(true, COMMIT, &attach("C01", &digest)).journal_entry_hash.unwrap();
    let shared = CValue::Arr(vec![s("root:in/map.json")]);
    let made = p.done(true, "program.from_journal@1", &[("from", s(&from)), ("shared", shared), ("to", s(&to))]);
    let program = text(&made, "program_id");
    let lift = [("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&program))];
    let draft = text(&p.done(true, "program.lift_parameters@1", &lift), "draft_digest");
    let checked = p.done(false, "program.check@1", &[("program_id", s(&program))]);
    assert_eq!(get(&checked, "passed"), &CValue::Bool(true), "{checked:?}");
    let ask = [
        ("inputs", obj(&[("input_1", s("root:in/next.csv"))])),
        ("program", s(&program)),
        ("program_digest", s(&draft)),
        ("trial", CValue::Bool(true)),
    ];
    let ran = p.done(true, "program.run@1", &ask);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    // What each branch has attached: the value and the digest of the statement as it was calculated.
    let store = fid_store::Store::open(&p.0.join("p"), OpenMode::Read).unwrap();
    let mut attached = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        let command = matches!(&e.header().body, fid_journal::HeaderBody::Command(c) if c.id == "unc.propagate_commit");
        if command {
            let events = e.payload().values.get(&fid_journal::Field::Events);
            attached.push((e.header().branch.clone(), format!("{events:?}")));
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    let [(main, first), (run, next)] = &attached[..] else { panic!("{attached:?}") };
    assert_eq!((main.as_str(), run), ("main", &text(&ran, "branch")));
    assert!(first.contains(&digest) && !next.contains(&digest));
    let stored = |value: f64| format!("{:016x}", value.to_bits());
    assert!(next.contains(&stored(0.010007)) && !next.contains(&stored(0.010003)), "{next}");
}
