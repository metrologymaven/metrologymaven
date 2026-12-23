//! The events, and the bindings and adoptions of a branch.

use super::{BindError, ADOPT_MODEL, BIND_MODEL, MAX_CHARS};
use crate::inputs::POSE_KINDS;
use crate::model_store::command::branch_allowed;
use crate::model_store::{read_back, AuthorKind, ModelBlobs, ModelStore, RecordedEntry};
use crate::results::{local_id, plan_of, MAX_ID_BYTES};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kunc::model::UncertaintyModel;
use fid_kunc::ModelRef;
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

/// Largest event, in bytes.
pub const MAX_EVENT_BYTES: usize = 12 * 1024 * 1024;
const MAX_EVENT_DEPTH: usize = 4;

/// Where an input of a model gets its value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Path {
    /// `value`: the result that is evaluated.
    Own,
    /// `<characteristic>.value`: the result of that characteristic.
    Of(String),
    /// `model`: as the model has it.
    Model,
}

impl Path {
    /// Reads the text form.
    pub fn parse(s: &str) -> Option<Path> {
        match s {
            "value" => Some(Path::Own),
            "model" => Some(Path::Model),
            s => {
                let id = s.strip_suffix(".value").filter(|id| !id.is_empty() && id.len() <= MAX_ID_BYTES)?;
                Some(Path::Of(id.to_owned()))
            }
        }
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Path::Own => f.write_str("value"),
            Path::Of(id) => write!(f, "{id}.value"),
            Path::Model => f.write_str("model"),
        }
    }
}

/// A committed event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingEvent {
    /// `unc.bind_model@1`.
    Bind {
        /// The characteristics with the ID of the binding of each.
        bindings: Vec<(String, String)>,
        /// The model.
        model: ModelRef,
        /// Input to path, for every input.
        map: BTreeMap<String, Path>,
        /// The author principal kind.
        author_kind: AuthorKind,
        /// The bus-derived principal identity.
        by: String,
        /// The branch.
        branch: String,
    },
    /// `unc.adopt_model@1`.
    Adopt { model: ModelRef, author_kind: AuthorKind, by: String, branch: String },
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

type Fields = BTreeMap<String, CValue>;

fn string(o: &Fields, k: &str) -> Result<String, BindError> {
    match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(BindError::BadEvent("missing or mistyped key")),
    }
}

/// `um:<name>@<semver>`.
pub(super) fn name_of(m: &ModelRef) -> String {
    format!("{}@{}", m.id, m.semver)
}

impl BindingEvent {
    /// The command ID with major, which is the event type.
    pub fn command(&self) -> &'static str {
        match self {
            BindingEvent::Bind { .. } => BIND_MODEL,
            BindingEvent::Adopt { .. } => ADOPT_MODEL,
        }
    }

    /// The JSON value.
    pub fn to_value(&self) -> CValue {
        let (BindingEvent::Bind { model, by, branch, .. } | BindingEvent::Adopt { model, by, branch, .. }) = self;
        let mut o = BTreeMap::from([
            ("branch".to_owned(), text(branch)),
            ("by".to_owned(), text(by)),
            ("command".to_owned(), text(self.command())),
            ("model".to_owned(), text(&name_of(model))),
            ("model_digest".to_owned(), text(model.digest.as_str())),
        ]);
        if let BindingEvent::Bind { bindings, map, author_kind, .. } = self {
            let rows = bindings.iter().map(|(c, id)| {
                CValue::Obj([("binding".to_owned(), text(id)), ("characteristic".to_owned(), text(c))].into())
            });
            o.insert("author_kind".to_owned(), text(author_kind.as_str()));
            o.insert("bindings".to_owned(), CValue::Arr(rows.collect()));
            let map = map.iter().map(|(i, p)| (i.clone(), text(&p.to_string())));
            o.insert("map".to_owned(), CValue::Obj(map.collect()));
        }
        if let BindingEvent::Adopt { author_kind: kind @ (AuthorKind::Agent | AuthorKind::Script), .. } = self {
            o.insert("author_kind".to_owned(), text(kind.as_str()));
        }
        CValue::Obj(o)
    }

    /// Canonical JSON bytes, no trailing newline.
    pub fn to_canonical_bytes(&self) -> Result<Vec<u8>, BindError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| BindError::Internal("no canonical form"))
    }

    /// Reads recorded bytes; they must be the canonical form of a valid event.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<BindingEvent, BindError> {
        let v =
            parse_with_limits(bytes, MAX_EVENT_BYTES, MAX_EVENT_DEPTH).map_err(|_| BindError::BadEvent("not JSON"))?;
        let CValue::Obj(o) = v else { return Err(BindError::BadEvent("not an object")) };
        let name = string(&o, "model")?;
        let (id, semver) = name.split_once('@').ok_or(BindError::BadEvent("bad model"))?;
        let digest = Digest::parse(&string(&o, "model_digest")?).map_err(|_| BindError::BadEvent("bad digest"))?;
        let model = ModelRef { id: id.to_owned(), semver: semver.to_owned(), digest };
        let (by, branch) = (string(&o, "by")?, string(&o, "branch")?);
        let event = match string(&o, "command")?.as_str() {
            BIND_MODEL => {
                let (Some(CValue::Arr(rows)), Some(CValue::Obj(paths))) = (o.get("bindings"), o.get("map")) else {
                    return Err(BindError::BadEvent("no bindings or no map"));
                };
                let mut bindings = Vec::with_capacity(rows.len());
                for row in rows {
                    let CValue::Obj(row) = row else { return Err(BindError::BadEvent("bad binding")) };
                    bindings.push((string(row, "characteristic")?, string(row, "binding")?));
                }
                let mut map = BTreeMap::new();
                for input in paths.keys() {
                    let path = Path::parse(&string(paths, input)?).ok_or(BindError::BadEvent("bad path"))?;
                    map.insert(input.clone(), path);
                }
                BindingEvent::Bind {
                    bindings,
                    model,
                    map,
                    author_kind: AuthorKind::parse(&string(&o, "author_kind")?)
                        .ok_or(BindError::BadEvent("bad author_kind"))?,
                    by,
                    branch,
                }
            }
            ADOPT_MODEL => {
                // Before D-072 only a person could adopt one, and the event did not say it.
                let author_kind = match o.get("author_kind") {
                    None => AuthorKind::Human,
                    Some(_) => AuthorKind::parse(&string(&o, "author_kind")?)
                        .filter(|k| *k != AuthorKind::Human)
                        .ok_or(BindError::BadEvent("bad author_kind"))?,
                };
                BindingEvent::Adopt { model, author_kind, by, branch }
            }
            _ => return Err(BindError::BadEvent("unknown command")),
        };
        if event.to_canonical_bytes()? != bytes {
            return Err(BindError::BadEvent("not the canonical form of an event"));
        }
        Ok(event)
    }
}

/// A binding of a characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound {
    /// Its ID.
    pub id: String,
    /// The model, with its digest.
    pub model: ModelRef,
    /// Input to path, for every input. The bindings of one call share it.
    pub map: Arc<BTreeMap<String, Path>>,
    /// Who made it.
    pub author_kind: AuthorKind,
}

/// Whether a model is made for one place of a scan.
pub(super) fn of_place(model: &UncertaintyModel) -> bool {
    model.inputs().iter().any(|i| POSE_KINDS.contains(&i.quantity_kind.as_str()))
}

/// What a binding has to fit, from the verified bytes of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    inputs: BTreeSet<String>,
    /// The characteristic each output names.
    outputs: Vec<Option<String>>,
    /// It is made for one place of a scan ([`crate::inputs::POSE_KINDS`]).
    of_place: bool,
}

/// The bindings and adoptions of one branch, rebuilt from its committed events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelBindings {
    by_characteristic: BTreeMap<String, Vec<Bound>>,
    ids: BTreeSet<String>,
    adopted: BTreeMap<Digest, String>,
    /// The bound models, so that each is read and hashed once and not once for each event.
    shapes: BTreeMap<Digest, Arc<Shape>>,
    /// The characteristics that a model for one place of a scan was ever bound to, or took the value of.
    places: BTreeSet<String>,
}

impl ModelBindings {
    /// The binding in force for a characteristic.
    pub fn get(&self, characteristic: &str) -> Option<&Bound> {
        self.by_characteristic.get(characteristic).and_then(|b| b.last())
    }

    /// Every binding a characteristic had, oldest first.
    pub fn history(&self, characteristic: &str) -> &[Bound] {
        self.by_characteristic.get(characteristic).map_or(&[], Vec::as_slice)
    }

    /// Whether a model for one place of a scan was ever bound to a characteristic, or took its value. Then a result of it
    /// that no other evaluation speaks for can be of a scan, and nothing is decided about it (D-130). The last binding
    /// says nothing about the results before it.
    pub fn was_place(&self, characteristic: &str) -> bool {
        self.places.contains(characteristic)
    }

    /// A characteristic other than `own` that this model was ever bound to.
    pub fn other_of(&self, model: &Digest, own: &str) -> Option<&str> {
        let mut all = self.by_characteristic.iter().filter(|(id, _)| *id != own);
        all.find(|(_, bound)| bound.iter().any(|b| b.model.digest == *model)).map(|(id, _)| id.as_str())
    }

    /// Who adopted the model with this digest.
    pub fn adopted_by(&self, digest: &Digest) -> Option<&str> {
        self.adopted.get(digest).map(String::as_str)
    }

    /// Whether an evaluated uncertainty of `characteristic` under the model with this digest comes from this project:
    /// the model is stored, and the `binding` that the statement names, or any if it names none, connected it to the
    /// characteristic. Who made the model and the binding does not matter (D-072).
    pub fn connects(&self, models: &ModelStore, characteristic: &str, model: &Digest, binding: Option<&str>) -> bool {
        let mut of_model = self.history(characteristic).iter().filter(|b| b.model.digest == *model);
        models.by_digest(model).is_some() && of_model.any(|b| binding.is_none_or(|id| b.id == id))
    }

    /// Takes over a committed event, whole or not at all. `models` are those stored before it; the
    /// bytes of the model are read back, because only they say whether the map leaves an input out.
    pub fn restore(
        &mut self,
        event: &BindingEvent,
        models: &ModelStore,
        blobs: &dyn ModelBlobs,
    ) -> Result<(), BindError> {
        let (BindingEvent::Bind { model, .. } | BindingEvent::Adopt { model, .. }) = event;
        let stored = models.by_digest(&model.digest).filter(|m| m.model_ref == *model);
        let stored = stored.ok_or(BindError::BadEvent("the model is not stored"))?;
        match event {
            BindingEvent::Bind { bindings, map, author_kind, .. } => {
                let characteristics: BTreeSet<&String> = bindings.iter().map(|(c, _)| c).collect();
                let ids: BTreeSet<&String> = bindings.iter().map(|(_, id)| id).collect();
                if bindings.is_empty()
                    || bindings.len() > MAX_CHARS
                    || characteristics.len() != bindings.len()
                    || ids.len() != bindings.len()
                    || ids.iter().any(|id| self.ids.contains(*id))
                {
                    return Err(BindError::BadEvent("characteristics and binding IDs must be distinct"));
                }
                if mixes(map, &characteristics) || foreign(map, &characteristics) {
                    return Err(BindError::BadEvent("bad map"));
                }
                let shape = match self.shapes.get(&model.digest) {
                    Some(shape) => Arc::clone(shape),
                    None => {
                        let read = read_back(stored, blobs)?;
                        Arc::new(Shape {
                            inputs: read.inputs().iter().map(|i| i.id.clone()).collect(),
                            of_place: of_place(&read),
                            outputs: read.outputs().iter().map(|o| o.characteristic.clone()).collect(),
                        })
                    }
                };
                check_map(&shape.inputs, map)?;
                for characteristic in &characteristics {
                    output_for(shape.outputs.iter().map(|o| o.as_deref()), local_id(characteristic))?;
                }
                if shape.of_place {
                    let taken = map.values().filter_map(|p| if let Path::Of(id) = p { Some(id) } else { None });
                    self.places.extend(bindings.iter().map(|(id, _)| id).chain(taken).cloned());
                }
                self.shapes.insert(model.digest, shape);
                let map = Arc::new(map.clone());
                for (characteristic, id) in bindings {
                    self.ids.insert(id.clone());
                    self.by_characteristic.entry(characteristic.clone()).or_default().push(Bound {
                        id: id.clone(),
                        model: model.clone(),
                        map: Arc::clone(&map),
                        author_kind: *author_kind,
                    });
                }
            }
            BindingEvent::Adopt { by, .. } => {
                if stored.author_kind == AuthorKind::Human || self.adopted.contains_key(&model.digest) {
                    return Err(BindError::NotAProposal);
                }
                self.adopted.insert(model.digest, by.clone());
            }
        }
        Ok(())
    }
}

/// Whether the map would evaluate a characteristic with the value of one in another plan.
pub(super) fn foreign(map: &BTreeMap<String, Path>, characteristics: &BTreeSet<&String>) -> bool {
    let plans: BTreeSet<&str> = characteristics.iter().map(|c| plan_of(c)).collect();
    map.values().any(|p| matches!(p, Path::Of(c) if plans.iter().any(|plan| *plan != plan_of(c))))
}

/// Whether the map would evaluate several characteristics with the value of one of them.
pub(super) fn mixes(map: &BTreeMap<String, Path>, characteristics: &BTreeSet<&String>) -> bool {
    characteristics.len() > 1 && map.values().any(|p| matches!(p, Path::Of(c) if characteristics.contains(c)))
}

/// An input that would get the value of the same characteristic as another one. They would count as two
/// measurements, and are one (D-089). Restoring does not check it, so that a project with an earlier binding
/// stays readable; whoever evaluates a binding has to.
pub(super) fn used_twice(map: &BTreeMap<String, Path>, characteristics: &BTreeSet<&String>) -> Option<String> {
    let mut seen = BTreeSet::new();
    let source = |path: &Path| match path {
        Path::Model => None,
        // With several characteristics nothing else can be one of them (`mixes`).
        Path::Own => Some(characteristics.first().map(|c| (*c).clone()).unwrap_or_default()),
        Path::Of(c) => Some(c.clone()),
    };
    map.iter().find(|(_, path)| source(path).is_some_and(|s| !seen.insert(s))).map(|(input, _)| input.clone())
}

/// Which output of a model is for `characteristic` (its ID within the plan, which is all a model can
/// know): the one that names it, or the only one if that
/// names none.
pub(super) fn output_for<'a>(
    outputs: impl Iterator<Item = Option<&'a str>>,
    characteristic: &str,
) -> Result<usize, BindError> {
    let outputs: Vec<Option<&str>> = outputs.collect();
    let mut named = outputs.iter().enumerate().filter(|(_, o)| **o == Some(characteristic)).map(|(i, _)| i);
    match (named.next(), named.next(), outputs.as_slice()) {
        (Some(i), None, _) => Ok(i),
        (None, _, [None]) => Ok(0),
        _ => Err(BindError::OutputUnclear { characteristic: characteristic.to_owned() }),
    }
}

/// The ordinal of the output of `model` that is for `characteristic`, or `output_unclear`.
pub fn output_index(model: &fid_kunc::model::UncertaintyModel, characteristic: &str) -> Result<usize, BindError> {
    output_for(model.outputs().iter().map(|o| o.characteristic.as_deref()), local_id(characteristic))
}

/// Whether `map` names every input and nothing else (REQ-UNC.MODEL.BIND-002).
pub(super) fn check_map(inputs: &BTreeSet<String>, map: &BTreeMap<String, Path>) -> Result<(), BindError> {
    if let Some(i) = inputs.iter().find(|i| !map.contains_key(*i)) {
        return Err(BindError::InputUnmapped { input: i.clone() });
    }
    match map.keys().find(|k| !inputs.contains(*k)) {
        Some(k) => Err(BindError::InputUnknown { input: k.clone() }),
        None => Ok(()),
    }
}

/// Exact replay of recorded entries from `start`: each must hold the canonical form of an event that
/// fits the state before it, written by the kind of principal of its entry where that kind may write.
/// `models` are the models of the branch, `blobs` their bytes. The entries do not say which
/// characteristics the project had or their quantities, so neither is checked.
pub fn replay(
    start: &ModelBindings,
    models: &ModelStore,
    blobs: &dyn ModelBlobs,
    entries: &[RecordedEntry],
) -> (ReplayOutcome, ModelBindings) {
    let mut state = start.clone();
    for entry in entries {
        let Ok(event) = BindingEvent::from_canonical_bytes(&entry.event) else {
            return (ReplayOutcome::NotReplayable, state);
        };
        let (says, branch) = match &event {
            BindingEvent::Bind { author_kind, branch, .. } => (*author_kind, branch),
            BindingEvent::Adopt { author_kind, branch, .. } => (*author_kind, branch),
        };
        let allowed = AuthorKind::of(entry.principal_kind) == Some(says) && branch_allowed(says, branch).is_ok();
        if !allowed || state.restore(&event, models, blobs).is_err() {
            return (ReplayOutcome::Divergent, state);
        }
    }
    (ReplayOutcome::Identical, state)
}
