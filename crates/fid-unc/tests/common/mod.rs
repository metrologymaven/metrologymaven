//! A project in memory with one bound model, for the propagation commands.
#![allow(dead_code)]

use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, Principal, PrincipalId, SessionId, SessionKey, SessionTable, UpgradeGrant,
};
use fid_canon::CValue;
use fid_kci::kci::json::Json;
use fid_kci::kci::sha256_digest;
use fid_kci::manifest::{AlgorithmEntry, ManifestCore};
use fid_kci::{
    parse_card, AlgorithmId, AlgorithmTable, CardRegistry, InputArity, KernelAlgorithm, KernelCall, KernelError,
    KernelManifest, KernelResult,
};
use fid_kunc::contrib::linear::{LinearParams, Term};
use fid_kunc::contrib::operators::{Operator, OperatorAlgorithm};
use fid_kunc::contrib::thermal;
use fid_kunc::dist::{Distribution, Quantity as Q, UnitCode};
use fid_kunc::model::{
    Edge, Endpoint, InPort, InputNode, InputSourceKind, ModelParts, OperatorNode, OutPort, OutputNode, SourceRef,
    UncertaintyModel, ValidModel,
};
use fid_kunc::prop::estimates::Estimates;
use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_num::kdec::Decimal;
use fid_types::Digest;
use fid_unc::model_bind::{BindingEvent, ModelBindings, Path};
use fid_unc::model_store::{
    bind_release_manifest, resolve, AuthorKind, BlobKey, CreateModelEvent, ModelBlobs, ModelStore, ReleaseManifest,
    ReleaseManifestSource, RunningKernel,
};
use fid_unc::propagate::{dispatch, CommitEvent, CommitJournal, PropagateCtx, PropagateError};
use fid_unc::results::{Basis, Characteristic, Quantity, ResultFacts, Results, ResultsError, Si};
use fid_unc::uec::{Declarations, DeclareEvent, DeclareJournal, UecCtx, DECLARE_UNCERTAINTY};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub const M: UnitCode = UnitCode::Metre;
pub const K: UnitCode = UnitCode::Kelvin;
pub const PER_K: UnitCode = UnitCode::PerKelvin;
const VALUE: &str = "0.010004";

pub type Input<'a> = (&'a str, &'a str, Distribution);

pub fn normal(mean: f64, u: f64, unit: UnitCode) -> Distribution {
    let q = |value| Q { value, unit };
    Distribution::normal(q(mean), q(u)).unwrap()
}

pub fn at(node: &str, port: &str) -> Endpoint {
    Endpoint { node: node.into(), port: port.into() }
}

fn node((id, kind, distribution): &Input<'_>) -> InputNode {
    let digest = sha256_digest(b"test");
    let source = Some(SourceRef { kind: InputSourceKind::Declared, digest, author: "test".into() });
    InputNode {
        id: (*id).into(),
        quantity_kind: (*kind).into(),
        unit: distribution.unit(),
        distribution: *distribution,
        source,
    }
}

fn operator(id: &str, algorithm: &str, params: Json, ins: Vec<InPort>, out: &str) -> OperatorNode {
    let (algorithm_id, version) = algorithm.split_once('@').unwrap();
    OperatorNode {
        id: id.into(),
        algorithm_id: algorithm_id.into(),
        algorithm_version: version.into(),
        params,
        ports_in: ins,
        ports_out: vec![OutPort { name: out.into(), quantity_kind: "length".into(), unit: M }],
    }
}

/// `y` is the sum of the inputs, reported for C-1.
pub fn budget(inputs: &[Input<'_>]) -> ModelParts {
    let term = |(id, _, d): &Input<'_>| Term { port: (*id).into(), unit: d.unit(), factor: 1.0 };
    let params = LinearParams::new(inputs.iter().map(term).collect(), M).unwrap().to_json();
    let port = |(id, kind, d): &Input<'_>| InPort {
        name: (*id).into(),
        quantity_kind: (*kind).into(),
        unit: d.unit(),
        arity: 1,
    };
    let mut edges: Vec<Edge> =
        inputs.iter().map(|(id, ..)| Edge { from: at(id, "value"), to: at("sum", id) }).collect();
    edges.push(Edge { from: at("sum", "y"), to: at("out", "value") });
    ModelParts {
        name: "test".into(),
        semver: "1.0.0".into(),
        inputs: inputs.iter().map(node).collect(),
        operators: vec![operator("sum", "unc.op.linear@1.0.0", params, inputs.iter().map(port).collect(), "y")],
        outputs: vec![OutputNode {
            id: "out".into(),
            quantity_kind: "length".into(),
            unit: M,
            characteristic: Some("C-1".into()),
        }],
        edges,
        correlations: vec![],
    }
}

/// [`budget`] with [`KINKED`] in the place of the sum, for a quantity `kind`.
pub fn kinked(inputs: &[Input<'_>], kind: &str) -> ModelParts {
    let mut parts = of_kind(budget(inputs), kind);
    let (id, version) = KINKED.split_once('@').unwrap();
    let op = &mut parts.operators[0];
    (op.algorithm_id, op.algorithm_version, op.params) = (id.into(), version.into(), Json::Obj(vec![]));
    parts
}

/// `parts` with this kind of quantity as its output.
pub fn of_kind(mut parts: ModelParts, kind: &str) -> ModelParts {
    parts.operators[0].ports_out[0].quantity_kind = kind.into();
    parts.outputs[0].quantity_kind = kind.into();
    parts
}

/// [`budget`] with the expansion of 10 mm added, from its coefficient and temperature.
pub fn with_thermal(inputs: &[Input<'_>], thermal: &[Input<'_>; 2]) -> ModelParts {
    let placeholder = ("expansion", "length", normal(0.0, 1.0, M));
    let mut parts = budget(&inputs.iter().cloned().chain([placeholder]).collect::<Vec<_>>());
    parts.inputs.retain(|i| i.id != "expansion");
    parts.inputs.extend(thermal.iter().map(node));
    let length = Json::Str(format!("{:016x}", 0.01_f64.to_bits()));
    let ports = thermal.iter().zip(thermal::INPUT_PORTS).map(|((_, kind, _), (name, unit))| InPort {
        name: name.into(),
        quantity_kind: (*kind).into(),
        unit,
        arity: 1,
    });
    let params = Json::Obj(vec![("length".into(), length)]);
    parts.operators.push(operator("heat", thermal::ALGORITHM_ID, params, ports.collect(), thermal::OUTPUT_PORT));
    parts.edges.iter_mut().filter(|e| e.from.node == "expansion").for_each(|e| {
        e.from = at("heat", thermal::OUTPUT_PORT);
    });
    let own = thermal.iter().zip(thermal::INPUT_PORTS);
    parts.edges.extend(own.map(|((id, ..), (port, _))| Edge { from: at(id, "value"), to: at("heat", port) }));
    parts
}

/// TEST ONLY: the operators of `fid-kunc` with a manifest that lists them.
struct Released(KernelManifest);

/// TEST ONLY: the size of the sum of its inputs, under the ID of an algorithm with kinks. No derivative is known.
pub const KINKED: &str = "fit.circle2.mz@1.0.0";

struct Kinked;

impl KernelAlgorithm for Kinked {
    fn id(&self) -> AlgorithmId {
        AlgorithmId::parse(KINKED).unwrap()
    }
    fn input_arity(&self) -> InputArity {
        InputArity::between(1, 64).unwrap()
    }
    fn validate(&self, _: &[u8]) -> Result<(), KernelError> {
        Ok(())
    }
    fn run(&self, _: &[u8], _: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        let sum: f64 = inputs.iter().map(|x| f64::from_le_bytes((*x).try_into().unwrap())).sum();
        Ok(sum.abs().to_le_bytes().to_vec())
    }
}

fn algorithms() -> AlgorithmTable {
    let all = Operator::ALL.iter().map(|o| Box::new(OperatorAlgorithm::new(*o).unwrap()) as Box<dyn KernelAlgorithm>);
    AlgorithmTable::new(all.chain([Box::new(Kinked) as Box<dyn KernelAlgorithm>]).collect(), cards()).unwrap()
}

fn cards() -> CardRegistry {
    let ids: Vec<&str> = Operator::ALL.iter().map(|o| o.id()).collect();
    let cards = fid_kunc::cards::CARDS.iter().map(|c| parse_card(c).unwrap());
    let linear = fid_kunc::cards::CARDS.iter().find(|c| c.contains("id = \"unc.op.linear@1.0.0\"")).unwrap();
    let kinked = parse_card(&linear.replace("unc.op.linear@1.0.0", KINKED)).unwrap();
    let cards = cards.filter(|c| ids.contains(&c.id.to_string().as_str()));
    CardRegistry::new(cards.chain([kinked]).collect()).unwrap()
}

impl Released {
    fn new() -> Released {
        let toy = include_bytes!("../../../../fixtures/unc/model/graph/store/toy_release_manifest.json");
        let toy = KernelManifest::parse_canonical(toy).unwrap();
        let cards = cards();
        let ids = Operator::ALL.iter().map(|o| o.id()).chain([KINKED]);
        let mut algorithms: Vec<_> = ids
            .map(|id| {
                let id = AlgorithmId::parse(id).unwrap();
                AlgorithmEntry { card_digest: *cards.digest(&id).unwrap(), impl_digest: sha256_digest(b"test"), id }
            })
            .collect();
        algorithms.sort_by(|a, b| a.id.cmp(&b.id));
        Released(KernelManifest::new(ManifestCore { algorithms, ..toy.core().clone() }, vec![]).unwrap())
    }
}

pub fn table(released: &ReleaseManifest) -> AlgorithmTable {
    algorithms().with_manifest_core_digest(released.core_digest())
}

impl RunningKernel for Released {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        fid_kci::evaluate(&algorithms().with_manifest_core_digest(*self.0.core_digest()), call)
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        run(&algorithms().with_manifest_core_digest(*self.0.core_digest()));
        Ok(())
    }
}

impl ReleaseManifestSource for Released {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.canonical_json().to_vec())
    }
}

/// The released kernel, which can fail or panic when it is lent.
struct Lending {
    lent: Option<fn(usize) -> Result<(), KernelError>>,
    count: AtomicUsize,
    breaks_at: Option<usize>,
    calls: Arc<AtomicUsize>,
}

/// The linear operator, which panics once.
struct Breaking {
    inner: OperatorAlgorithm,
    at: usize,
    calls: Arc<AtomicUsize>,
}

impl KernelAlgorithm for Breaking {
    fn id(&self) -> AlgorithmId {
        self.inner.id()
    }
    fn input_arity(&self) -> InputArity {
        self.inner.input_arity()
    }
    fn validate(&self, params: &[u8]) -> Result<(), KernelError> {
        self.inner.validate(params)
    }
    fn run(&self, params: &[u8], seed: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        assert!(self.calls.fetch_add(1, Ordering::Relaxed) != self.at, "a test");
        self.inner.run(params, seed, inputs)
    }
}

impl RunningKernel for Lending {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        Released::new().evaluate(call)
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        if let Some(lent) = self.lent {
            lent(self.count.fetch_add(1, Ordering::Relaxed))?;
        }
        if let Some(at) = self.breaks_at {
            let algorithm = |o: &Operator| -> Box<dyn KernelAlgorithm> {
                let inner = OperatorAlgorithm::new(*o).unwrap();
                match o {
                    Operator::Linear => Box::new(Breaking { inner, at, calls: Arc::clone(&self.calls) }),
                    _ => Box::new(inner),
                }
            };
            let all = Operator::ALL.iter().map(algorithm).chain([Box::new(Kinked) as Box<dyn KernelAlgorithm>]);
            let table = AlgorithmTable::new(all.collect(), cards()).unwrap();
            run(&table.with_manifest_core_digest(*Released::new().0.core_digest()));
            return Ok(());
        }
        Released::new().with_table(run)
    }
}

/// C-1 has the result R-1 of 10.004 mm, with this statement.
struct Project(Option<UncertaintyStatement>);

impl Results for Project {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        Ok(vec!["C-1".into()])
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        Ok(Characteristic {
            id: id.into(),
            quantity: Some(Quantity::Length),
            dialect: None,
            results: vec!["R-1".into()],
            part_unclear: false,
            limits_differ: false,
        })
    }

    fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        self.result(characteristic)
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        if id != "R-1" {
            return Err(ResultsError::ResultNotFound);
        }
        let decimal = Decimal::parse(VALUE).unwrap();
        Ok(ResultFacts {
            nominal: None,
            id: id.into(),
            digest: sha256_digest(b"R-1"),
            known_as: vec![],
            part: String::new(),
            measurement: String::new(),
            earlier: Vec::new(),
            uncertainty_reported: false,
            characteristic: self.characteristic("C-1")?,
            value: Ok(Si { nearest: decimal.to_f64().unwrap(), decimal }),
            quantity: Some(Quantity::Length),
            limits: Ok((None, None)),
            statement: self.0.clone(),
            missing: Uec0Reason::UMissing,
            basis: Basis::Evaluated { judged_on: Vec::new() },
        })
    }
}

#[derive(Default)]
struct Blobs(RefCell<BTreeMap<Digest, Vec<u8>>>);

impl ModelBlobs for Blobs {
    fn put(&self, bytes: &[u8]) -> Result<BlobKey, String> {
        let address = sha256_digest(bytes);
        self.0.borrow_mut().insert(address, bytes.to_vec());
        Ok(BlobKey { address, size: bytes.len() as u64 })
    }

    fn get(&self, key: &BlobKey) -> Result<Vec<u8>, String> {
        self.0.borrow().get(&key.address).cloned().ok_or_else(|| "not found".to_owned())
    }
}

pub struct World {
    models: ModelStore,
    blobs: Blobs,
    bindings: ModelBindings,
    mapped: Vec<String>,
    /// What happens when the kernel is lent for the n-th time in a call.
    pub lent: Option<fn(usize) -> Result<(), KernelError>>,
    /// The linear operator panics when it is called for the n-th time.
    pub breaks_at: Option<usize>,
    /// The statement that the result has already.
    pub statement: Option<UncertaintyStatement>,
    pub declarations: Declarations,
    /// The committed events.
    pub committed: RefCell<Committed>,
    pub cancelled: Box<dyn Fn() -> bool>,
}

#[derive(Default)]
pub struct Committed(pub Vec<CommitEvent>);

impl CommitJournal for Committed {
    fn commit(&mut self, event: &CommitEvent) -> Result<(), String> {
        self.0.push(event.clone());
        Ok(())
    }
}

struct NoJournal;

impl DeclareJournal for NoJournal {
    fn commit(&mut self, _: &DeclareEvent) -> Result<(), String> {
        Ok(())
    }
}

impl World {
    /// A person declares an uncertainty of `u` um for C-1.
    pub fn declare(&mut self, u: &str) {
        let mut ctx = UecCtx {
            principal: &by(ChannelKind::Gui, "alice"),
            branch: "main",
            results: &Project(None),
            catalogue: &fid_registry::Catalogue::geo_frame().unwrap(),
            declarations: &mut self.declarations,
            journal: &mut NoJournal,
        };
        let id = "C-1";
        let params = format!(r#"{{"char":"{id}","U":"{u}","unit":"um","source":"s"}}"#);
        fid_unc::uec::dispatch(&mut ctx, DECLARE_UNCERTAINTY, &fid_canon::parse(params.as_bytes()).unwrap()).unwrap();
    }

    /// The model, bound to C-1 by a person. The inputs in `mapped` get its value.
    pub fn new(parts: ModelParts, mapped: &[&str]) -> World {
        let model = UncertaintyModel::new(parts).unwrap();
        let (blobs, mut models, mut bindings) = (Blobs::default(), ModelStore::new(), ModelBindings::default());
        let stored = CreateModelEvent {
            name: "test".into(),
            semver: "1.0.0".into(),
            digest: model.digest(),
            blob: blobs.put(model.canonical_json()).unwrap(),
            author_kind: AuthorKind::Human,
            by: "alice".into(),
            branch: "main".into(),
            kernel_manifest_digest: Released::new().0.manifest_digest(),
            kernel_unreleased: false,
        };
        models.restore(&stored, 0, &blobs).unwrap();
        let path = |id: &String| if mapped.contains(&id.as_str()) { Path::Own } else { Path::Model };
        let bound = BindingEvent::Bind {
            bindings: vec![("C-1".into(), "binding-1".into())],
            model: model.model_ref(),
            map: model.inputs().iter().map(|i| (i.id.clone(), path(&i.id))).collect(),
            author_kind: AuthorKind::Human,
            by: "alice".into(),
            branch: "main".into(),
        };
        bindings.restore(&bound, &models, &blobs).unwrap();
        let mapped = mapped.iter().map(|m| (*m).to_owned()).collect();
        World {
            models,
            blobs,
            bindings,
            mapped,
            lent: None,
            breaks_at: None,
            statement: None,
            declarations: Declarations::default(),
            committed: RefCell::default(),
            cancelled: Box::new(|| false),
        }
    }

    /// Takes the binding away.
    pub fn unbind(&mut self) {
        self.bindings = ModelBindings::default();
    }

    pub fn call(&self, command: &str, params: &[(&str, CValue)]) -> Result<CValue, PropagateError> {
        let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
        self.with(|ctx| dispatch(ctx, command, &CValue::Obj(params)))
    }

    /// Runs `f` with what a command gets.
    pub fn with<T>(&self, f: impl FnOnce(&mut PropagateCtx<'_>) -> T) -> T {
        let released = Released::new();
        let mut ctx = PropagateCtx {
            principal: &script(),
            results: &Project(self.statement.clone()),
            declarations: &self.declarations,
            models: &self.models,
            blobs: &self.blobs,
            bindings: &self.bindings,
            kernel: &Lending {
                lent: self.lent,
                count: AtomicUsize::new(0),
                breaks_at: self.breaks_at,
                calls: Arc::default(),
            },
            release_manifest: &released,
            cancelled: &*self.cancelled,
            branch: "main",
            journal: &mut *self.committed.borrow_mut(),
        };
        f(&mut ctx)
    }

    /// The model, its estimates for R-1 and the released kernel, for calls of the kernel without the command.
    pub fn at_the_value(&self) -> (ValidModel, Estimates, ReleaseManifest) {
        let released = Released::new();
        let manifest = bind_release_manifest(&released, &released).unwrap();
        let bound = self.bindings.get("C-1").unwrap();
        let model = resolve(&self.models, &self.blobs, &bound.model, &manifest).unwrap();
        let value: f64 = VALUE.parse().unwrap();
        let measured: Vec<_> =
            model.model().inputs().iter().map(|i| self.mapped.contains(&i.id).then_some(value)).collect();
        let estimates = Estimates::new(&model, &measured).unwrap();
        (model, estimates, manifest)
    }
}

struct Port(ChannelKind, Identity, SessionKey);

impl Channel for Port {
    fn kind(&self) -> ChannelKind {
        self.0
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.1.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.2
    }
    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        None
    }
}

fn script() -> Principal {
    by(ChannelKind::Cli, "nightly")
}

pub fn agent() -> Principal {
    by(ChannelKind::Mcp, "assistant")
}

fn by(channel: ChannelKind, name: &str) -> Principal {
    let mut table = SessionTable::new();
    let mut identity = Identity::new(PrincipalId::new(name).unwrap());
    identity.os_user = Some(OsUser::new(name).unwrap());
    let session = table.open_session(SessionId::new(name).unwrap()).unwrap();
    table.derive_principal(&Port(channel, identity, session)).unwrap()
}

pub fn get<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key} in {v:?}"))
}

pub fn text(v: &CValue, key: &str) -> String {
    let CValue::Str(s) = get(v, key) else { panic!("{key}") };
    s.clone()
}

pub fn number(v: &CValue, key: &str) -> f64 {
    text(v, key).parse().unwrap()
}

pub fn texts(v: &CValue, key: &str) -> Vec<String> {
    let CValue::Arr(a) = get(v, key) else { panic!("{key}") };
    a.iter().map(|v| if let CValue::Str(s) = v { s.clone() } else { panic!("{v:?}") }).collect()
}

pub fn numbers(v: &CValue, key: &str) -> Vec<f64> {
    texts(v, key).iter().map(|s| s.parse().unwrap()).collect()
}
