//! What the inputs of a bound model are for one result, before anything is propagated: which measured
//! value each input gets, from which result, and what is known about it (`UNC.PROP.LPU.CMD`,
//! `UNC.PROP.MCM.CMD`, `UNC.PROP.SELECT`; D-089).
//!
//! Nothing is propagated here. [`Inputs::measured`] is what `fid_kunc::prop::estimates` takes.
//!
//! **Refused**, because every number made from it would be wrong: a value that has an uncertainty of its
//! own, which a model cannot take over yet (rule 3), one value for two inputs (rule 4), a distribution with
//! an end at exactly zero that would be moved (rule 5), a characteristic with several results, and a value in
//! another unit than the input.
//!
//! **Marked** ([`Inputs::marks`]), because a number can be made and has to say so:
//!
//! - a value without a known uncertainty (rule 3);
//! - values of different characteristics whose correlation the model does not state (rule 7);
//! - values that may have been measured on different parts: in the implicit stage of a project nobody has said
//!   for which part a file is, and a file can name several parts;
//! - an input from repeated readings (a type A dataset) that is not a scaled t distribution: the model then does
//!   not say how many readings there were, and with few of them the uncertainty is too small;
//! - correlated inputs that are not normal: the Monte Carlo engine cannot draw them, so nothing can check the normal
//!   distribution that the limits of linear propagation rest on (D-118);
//! - an operator that corrects the value, because no result says which corrections it has already (rule 1),
//!   or that is made for one size (rule 6), also as a product with a length that the model has. One that this program
//!   does not know counts as both;
//! - a moved distribution that reaches below zero (rule 5). Only this mark lets a result be released.

use crate::model_bind::{Bound, Path};
use crate::results::{Results, ResultsError};
use crate::uec::{Declarations, UecError};
use fid_kci::kci::json::Json;
use fid_kunc::contrib::operators::{traits, Operator};
use fid_kunc::contrib::product::ProductParams;
use fid_kunc::dist::{Params, UnitCode};
use fid_kunc::model::{Edge, InPort, InputNode, InputSourceKind, OperatorNode, UncertaintyModel};
use fid_kunc::prop::estimates::{reaches_below_zero, ONE_SIDED};
use fid_kunc::{EvidenceClass, Mark};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A measured value that an input gets.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    /// The value is a deviation from a nominal one ([`crate::results::ResultFacts::is_deviation`]).
    pub deviation: bool,
    /// The characteristic, by its project-wide ID.
    pub characteristic: String,
    /// The result that the value comes from.
    pub result: String,
    /// Digest of what is stored of that result.
    pub result_digest: Digest,
    /// The value, in the unit of the input: the binary64 nearest to the stored decimal.
    pub value: f64,
    /// Whether it is the value of the result that is evaluated.
    pub own: bool,
    /// The statement of that result. For the result that is evaluated, it is the one that a new statement
    /// replaces.
    pub statement: Digest,
    /// Nobody knows the uncertainty of the value, and it is not that of the result that is evaluated.
    pub uncertainty_unknown: bool,
    /// The distribution of the input has values below zero at this value, and its quantity cannot.
    pub reaches_below_zero: bool,
}

/// An operator that holds back a release.
#[derive(Debug, Clone, PartialEq)]
pub struct OperatorNote {
    /// Its ID in the model.
    pub id: String,
    /// Its algorithm.
    pub algorithm: String,
    /// It is made for one size.
    pub holds_size: bool,
    /// That size as the model has it: name and value of the parameter, if this program knows the operator.
    pub size: Option<(String, f64)>,
    /// It corrects the value.
    pub corrects_value: bool,
}

/// An input for one result.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// Its ID in the model.
    pub id: String,
    /// The mean that the model declares.
    pub mean: f64,
    /// The standard uncertainty that the model declares.
    pub u: f64,
    /// The measured value, or `None` if the input stays as the model has it.
    pub measured: Option<Measured>,
}

/// The inputs of a model for one result.
#[derive(Debug, Clone, PartialEq)]
pub struct Inputs {
    /// The result that is evaluated.
    pub result: String,
    /// Its characteristic.
    pub characteristic: String,
    /// The binding that connected the inputs. A statement has to name it (D-089).
    pub binding: String,
    /// The model.
    pub model: Digest,
    /// Its ID with its version.
    pub model_id: String,
    /// In the order of the model.
    pub inputs: Vec<Input>,
    /// Pairs of inputs that get the values of different characteristics and are in no correlation group
    /// together.
    pub correlation_not_declared: Vec<(String, String)>,
    /// Whether the values may have been measured on different parts.
    pub part_unclear: bool,
    /// The inputs from repeated readings without degrees of freedom.
    pub dof_unknown: Vec<String>,
    /// The inputs that are not normal and in a correlation group.
    pub correlated_shapes: Vec<String>,
    /// The operators that hold a size or correct the value, in the order of the model.
    pub operators: Vec<OperatorNote>,
    /// Where a factor of a sum turns another unit into metres: the operator and the port.
    pub into_metres: Vec<String>,
    /// The same for an angle, whose factor is the length of an arm.
    pub arms: Vec<String>,
    /// The products that take a deviation for a length, with the characteristic that it is the value of.
    pub deviations_as_lengths: Vec<(String, String)>,
    /// The model has the uncertainty of an alignment in it, which is that of one scan and one alignment.
    pub has_pose: bool,
    /// The inputs whose value the model takes for the whole length, with the characteristic.
    pub whole_lengths: Vec<(String, String)>,
    /// The operators whose result depends on the form of the part, which is not in the model.
    pub form_missing: Vec<String>,
}

impl Inputs {
    /// What is doubtful, each once, in the order of a statement.
    pub fn marks(&self) -> Vec<Mark> {
        let any = |is: fn(&Measured) -> bool| self.inputs.iter().any(|i| i.measured.as_ref().is_some_and(is));
        let on = |mark: &Mark| match mark {
            Mark::CorrelationNotDeclared => !self.correlation_not_declared.is_empty(),
            Mark::CorrectionsUnknown => self.operators.iter().any(|o| o.corrects_value),
            Mark::DofUnknown => !self.dof_unknown.is_empty(),
            Mark::FormNotInModel => !self.form_missing.is_empty(),
            Mark::ShapeNotChecked => !self.correlated_shapes.is_empty(),
            Mark::OperatorSizeFixed => self.operators.iter().any(|o| o.holds_size),
            Mark::PartUnclear => self.part_unclear,
            Mark::ReachesBelowZero => any(|m| m.reaches_below_zero),
            Mark::SampledOnly => self.has_pose,
            // Known only once the model is evaluated (`propagate`).
            Mark::ValueDiffers | Mark::KernelUnreleased => false,
            Mark::ValueUncertaintyUnknown => any(|m| m.uncertainty_unknown),
        };
        Mark::ALL.iter().copied().filter(on).collect()
    }

    /// What a person has to know about a mark that comes from the model itself.
    pub fn advice(&self) -> Vec<String> {
        let say = |id: &String| {
            format!(
                "{id} comes from repeated readings, and the model does not say how many, so with few readings the uncertainty is too small: give it a scaled t distribution with its degrees of freedom (readings - 1), which takes at least 4 readings"
            )
        };
        let mut out: Vec<String> = self.dof_unknown.iter().map(say).collect();
        if !self.correlated_shapes.is_empty() {
            out.push(format!(
                "{}: correlated and not normal, which the Monte Carlo method cannot draw yet; so linear propagation is the only method, and its limits rest on a normal distribution that nothing has checked",
                self.correlated_shapes.join(", ")
            ));
        }
        out.extend(self.form_missing.iter().map(|id| {
            format!(
                "{id}: which points carry a minimum-zone, circumscribed or inscribed circle depends on the form of the part, and so does a roundness. The model starts from a perfect circle, so for a real part the uncertainty can be too small and the interval in the wrong place. Use the diameter of a least-squares circle (unc.derive_circle_model@1), or declare the uncertainty from another source"
            )
        }));
        out.extend(self.deviations_as_lengths.iter().map(|(op, characteristic)| {
            format!(
                "{op}: the length in this product is the value of {characteristic}, which is a deviation from the nominal value and not the whole length. What grows with the length is then far too small: use the whole measured length"
            )
        }));
        if self.has_pose {
            out.push(format!(
                "The model {} has the uncertainty of one alignment of one scan at one place in it. The project does not know whether this result is of that place, that scan and that alignment: for another one make a new model (unc.derive_place_model@1)",
                self.model_id
            ));
        }
        out.extend(self.whole_lengths.iter().map(|(id, characteristic)| {
            format!(
                "{id}: the value of {characteristic} is taken for the whole length, because the error of the instrument grows with it. If it is only the deviation from the nominal length, this uncertainty is too small"
            )
        }));
        if !self.arms.is_empty() {
            out.push(format!(
                "{}: the factor of an angle is an arm, such as how far from the centre something was measured. The uncertainty holds for this arm only: with another one make a new model",
                self.arms.join(", ")
            ));
        }
        if !self.into_metres.is_empty() {
            let some: Vec<&str> = self.into_metres.iter().take(3).map(String::as_str).collect();
            let more = if self.into_metres.len() > some.len() { " and others" } else { "" };
            out.push(format!(
                "{}{more}: the factor turns another unit into a length. If the size of the part is in this number, it does not follow the part, and the uncertainty holds for that one size only: use a product (unc.op.product@1.0.0) with the whole measured length, not its deviation from the nominal one. Without the whole length keep the factor, and use the model only for parts of this size. A sensitivity or an error limit of the instrument has no size in it",
                some.join(", ")
            ));
        }
        out
    }

    /// The measured value of each input, for `fid_kunc::prop::estimates::Estimates::new`.
    pub fn measured(&self) -> Vec<Option<f64>> {
        self.inputs.iter().map(|i| i.measured.as_ref().map(|m| m.value)).collect()
    }
}

/// The quantity kind of an input that is the size of a length and never negative.
pub const UNSIGNED_LENGTH: &str = "unsigned_length";

/// The quantity kinds of the inputs for how a scan was placed.
pub const POSE_KINDS: [&str; 2] = ["pose_shift", "pose_turn"];

/// The quantity kind of an error as a part of its limit. The factor of one is the limit of an instrument.
pub const IN_LIMIT: &str = "part_of_limit";

/// Why there are no inputs.
#[derive(Debug, Clone, PartialEq)]
pub enum InputsError {
    /// The model is not the one that was bound.
    OtherModel,
    /// The map does not say what an input gets.
    NotMapped { input: String },
    /// Two inputs would get the same value.
    ValueUsedTwice { input: String },
    /// The input gets a value, and its distribution has an end at exactly zero.
    OneSidedMapped { input: String },
    /// The value has an uncertainty of its own, and the model does not say what to do with it.
    ValueUncertaintyUnresolved { input: String, characteristic: String },
    /// The value or its lower limit is negative, and the input is a length without a sign ([`UNSIGNED_LENGTH`]).
    ValueNegative { input: String },
    /// The value is in another unit than the input.
    UnitDiffers { input: String, characteristic: String },
    /// A result cannot be read, or there is none, or there are several.
    Result { characteristic: String, error: ResultsError },
    /// The uncertainty of a result cannot be read.
    Uncertainty(UecError),
    /// A distribution of the model has no mean or standard uncertainty.
    Distribution { input: String },
}

impl InputsError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            InputsError::OtherModel => "model_differs",
            InputsError::NotMapped { .. } => "input_not_mapped",
            InputsError::ValueUsedTwice { .. } => "value_used_twice",
            InputsError::OneSidedMapped { .. } => ONE_SIDED,
            InputsError::ValueUncertaintyUnresolved { .. } => "value_uncertainty_unresolved",
            InputsError::ValueNegative { .. } => "value_negative",
            InputsError::UnitDiffers { .. } => "unit_differs",
            InputsError::Result { error, .. } => error.code(),
            InputsError::Uncertainty(e) => e.code(),
            InputsError::Distribution { .. } => "invalid_distribution",
        }
    }
}

impl fmt::Display for InputsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            InputsError::OtherModel => f.write_str(code),
            InputsError::NotMapped { input }
            | InputsError::ValueUsedTwice { input }
            | InputsError::OneSidedMapped { input }
            | InputsError::Distribution { input } => write!(f, "{code}: {input}"),
            InputsError::ValueUncertaintyUnresolved { input, characteristic } => {
                write!(f, "{code}: {input} gets the value of {characteristic}, which has an uncertainty that the model does not take over")
            }
            InputsError::ValueNegative { input } => write!(
                f,
                "{code}: {input} is a length without a sign, because the error of the instrument grows with it; this value is negative, has a negative limit or is far below the nominal one, so it is a coordinate or the deviation from a nominal length and not the length itself; import or measure the whole length, or declare the uncertainty with unc.declare_uncertainty@1"
            ),
            InputsError::UnitDiffers { input, characteristic } => write!(f, "{code}: {input} and {characteristic}"),
            InputsError::Result { characteristic, error: ResultsError::ResultNotFound } => write!(
                f,
                "{characteristic}: {}: the measurement that the evaluated result is of has none of it",
                ResultsError::ResultNotFound.code()
            ),
            InputsError::Result { characteristic, error: ResultsError::ResultAmbiguous } => write!(
                f,
                "{characteristic}: {}: the measurement that the evaluated result is of has several of it, and a model \
                 cannot say which; import the repeated measurement into a stage of its own",
                ResultsError::ResultAmbiguous.code()
            ),
            InputsError::Result { characteristic, error } => write!(f, "{characteristic}: {error}"),
            InputsError::Uncertainty(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for InputsError {}

impl From<UecError> for InputsError {
    fn from(e: UecError) -> InputsError {
        InputsError::Uncertainty(e)
    }
}

/// The inputs of `model` for the result `result`, connected by `bound`.
pub fn inputs_for(
    model: &UncertaintyModel,
    bound: &Bound,
    result: &str,
    results: &dyn Results,
    declarations: &Declarations,
) -> Result<Inputs, InputsError> {
    if model.digest() != bound.model.digest {
        return Err(InputsError::OtherModel);
    }
    let own =
        results.result(result).map_err(|error| InputsError::Result { characteristic: result.to_owned(), error })?;
    let evaluated = own.characteristic.id.clone();
    let mut used = BTreeSet::new();
    let (mut parts, mut part_unclear) = (BTreeSet::from([own.part.clone()]), false);
    let mut inputs = Vec::with_capacity(model.inputs().len());
    for input in model.inputs() {
        let path = bound.map.get(&input.id).ok_or_else(|| InputsError::NotMapped { input: input.id.clone() })?;
        // The evaluated characteristic can be named as well. Then too it is the result of this call, and not
        // whichever result the characteristic has.
        let facts = match path {
            Path::Model => None,
            Path::Own => Some(own.clone()),
            Path::Of(id) if *id == evaluated => Some(own.clone()),
            Path::Of(id) => {
                // A stage is one measured part, so the value has to be of the same one, whichever is active.
                let found = results.result_beside(id, &own);
                Some(found.map_err(|error| InputsError::Result { characteristic: id.clone(), error })?)
            }
        };
        let measured = match facts {
            None => None,
            Some(facts) => {
                let characteristic = facts.characteristic.id.clone();
                if !used.insert(characteristic.clone()) {
                    return Err(InputsError::ValueUsedTwice { input: input.id.clone() });
                }
                if input.distribution.ends_at_zero() {
                    return Err(InputsError::OneSidedMapped { input: input.id.clone() });
                }
                parts.insert(facts.part.clone());
                part_unclear |= facts.characteristic.part_unclear;
                if facts.quantity.map(|q| q.si()) != Some(input.unit.as_str()) {
                    return Err(InputsError::UnitDiffers { input: input.id.clone(), characteristic });
                }
                let value = facts.value.clone();
                let value =
                    value.map_err(|error| InputsError::Result { characteristic: characteristic.clone(), error })?;
                let deviation = facts.is_deviation();
                if input.quantity_kind == UNSIGNED_LENGTH && (value.nearest < 0.0 || deviation) {
                    return Err(InputsError::ValueNegative { input: input.id.clone() });
                }
                let statement = declarations.statement_of(&facts).map_err(InputsError::Uncertainty)?;
                let is_own = characteristic == evaluated;
                // What a file reports of an uncertainty counts, though nothing reads its number.
                let unknown = statement.class() == EvidenceClass::Uec0 && !facts.uncertainty_reported;
                if !is_own && !unknown {
                    return Err(InputsError::ValueUncertaintyUnresolved { input: input.id.clone(), characteristic });
                }
                Some(Measured {
                    characteristic,
                    result: facts.id,
                    result_digest: facts.digest,
                    value: value.nearest,
                    deviation,
                    own: is_own,
                    statement: statement.digest(),
                    uncertainty_unknown: !is_own,
                    reaches_below_zero: reaches_below_zero(input, value.nearest)
                        .map_err(|_| InputsError::Distribution { input: input.id.clone() })?,
                })
            }
        };
        let (mean, u) = declared(input)?;
        inputs.push(Input { id: input.id.clone(), mean, u, measured });
    }
    let mapped: Vec<&Input> = inputs.iter().filter(|i| i.measured.is_some()).collect();
    let mut correlation_not_declared = Vec::new();
    for (i, a) in mapped.iter().enumerate() {
        for b in mapped.iter().skip(i + 1) {
            let joined = |g: &fid_kunc::model::CorrelationGroup| g.inputs.contains(&a.id) && g.inputs.contains(&b.id);
            if !model.correlations().iter().any(joined) {
                correlation_not_declared.push((a.id.clone(), b.id.clone()));
            }
        }
    }
    let fixed = fixed_lengths(model, &inputs);
    // How a scan was placed has an advice of its own.
    let turned = |angle: bool| -> Vec<String> {
        let of = |op: &'_ OperatorNode| -> Vec<String> {
            let own = |kind: &str| kind == IN_LIMIT || POSE_KINDS.contains(&kind);
            let ports = into_metres(op).filter(|p| (p.unit == UnitCode::Radian) == angle && !own(&p.quantity_kind));
            ports.map(|p| format!("{}.{}", op.id, p.name)).collect()
        };
        model.operators().iter().flat_map(of).collect()
    };
    Ok(Inputs {
        result: own.id,
        characteristic: evaluated,
        binding: bound.id.clone(),
        model: model.digest(),
        model_id: model.id(),
        correlation_not_declared,
        part_unclear: part_unclear || parts.len() > 1,
        dof_unknown: model.inputs().iter().filter(|i| without_dof(i)).map(|i| i.id.clone()).collect(),
        correlated_shapes: correlated_shapes(model),
        operators: model
            .operators()
            .iter()
            .filter_map(|op| note(op).or_else(|| length_inside(op, model, &fixed, &inputs)))
            .collect(),
        into_metres: turned(false),
        arms: turned(true),
        deviations_as_lengths: deviations_as_lengths(model, &fixed, &inputs),
        has_pose: model.inputs().iter().any(|i| POSE_KINDS.contains(&i.quantity_kind.as_str())),
        whole_lengths: model
            .inputs()
            .iter()
            .zip(&inputs)
            .filter(|(node, _)| node.quantity_kind == UNSIGNED_LENGTH)
            .filter_map(|(node, i)| Some((node.id.clone(), i.measured.as_ref()?.characteristic.clone())))
            .collect(),
        form_missing: model.operators().iter().filter(|op| needs_form(op)).map(|op| op.id.clone()).collect(),
        inputs,
    })
}

/// Whether the input is from repeated readings and does not say how many. Only a scaled t distribution does.
fn without_dof(input: &InputNode) -> bool {
    let repeated = input.source.as_ref().is_some_and(|s| s.kind == InputSourceKind::TypeADataset);
    repeated && !matches!(input.distribution.params(), Params::ScaledT { .. })
}

fn correlated_shapes(model: &UncertaintyModel) -> Vec<String> {
    let grouped: BTreeSet<&String> = model.correlations().iter().flat_map(|g| &g.inputs).collect();
    let shaped = |i: &&InputNode| grouped.contains(&i.id) && !matches!(i.distribution.params(), Params::Normal { .. });
    model.inputs().iter().filter(shaped).map(|i| i.id.clone()).collect()
}

fn note(op: &OperatorNode) -> Option<OperatorNote> {
    let algorithm = format!("{}@{}", op.algorithm_id, op.algorithm_version);
    let known = traits(&algorithm);
    let parameter = Operator::find(&algorithm).and_then(Operator::size_parameter);
    let size = parameter.and_then(|name| match &op.params {
        Json::Obj(members) => members.iter().find(|(k, _)| k == name).and_then(|(_, v)| match v {
            Json::Str(v) => Some((name.to_owned(), f64::from_bits(u64::from_str_radix(v, 16).ok()?))),
            _ => None,
        }),
        _ => None,
    });
    (known.holds_size || known.corrects_value).then(|| OperatorNote {
        id: op.id.clone(),
        algorithm,
        holds_size: known.holds_size,
        size,
        corrects_value: known.corrects_value,
    })
}

/// Whether the result of the operator depends on the form of the part, which the model does not have.
fn needs_form(op: &OperatorNode) -> bool {
    is(op, Operator::FitCircle) && fid_kunc::contrib::circle::needs_form(&op.params)
}

/// Whether the operator is this one.
fn is(op: &OperatorNode, which: Operator) -> bool {
    Operator::find(&format!("{}@{}", op.algorithm_id, op.algorithm_version)) == Some(which)
}

/// The ports where a sum turns a value in another unit into metres, by its factor.
fn into_metres(op: &OperatorNode) -> impl Iterator<Item = &InPort> {
    let turns = is(op, Operator::Linear) && op.ports_out.iter().all(|p| p.unit == UnitCode::Metre);
    op.ports_in.iter().filter(move |p| turns && p.unit != UnitCode::Metre)
}

/// The nodes that a length of the model reaches which stays as the model has it, with that input, whatever operators it
/// goes through. One with the mean zero is a deviation and no length. A length can also be a number in another unit
/// that a sum turns into metres, such as 25 with the factor 0.001.
fn fixed_lengths<'a>(model: &'a UncertaintyModel, inputs: &[Input]) -> BTreeMap<&'a str, usize> {
    lengths_from(model, inputs, &|_, input| input.measured.is_none() && input.mean != 0.0)
}

/// The nodes that a length reaches which comes from one of these inputs, with the input.
fn lengths_from<'a>(
    model: &'a UncertaintyModel,
    inputs: &[Input],
    from: &dyn Fn(&InputNode, &Input) -> bool,
) -> BTreeMap<&'a str, usize> {
    let mut after: BTreeMap<&str, Vec<&Edge>> = BTreeMap::new();
    let mut before: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in model.edges() {
        after.entry(&e.from.node).or_default().push(e);
        before.entry(&e.to.node).or_default().push(&e.from.node);
    }
    let operators: BTreeMap<&str, &OperatorNode> = model.operators().iter().map(|op| (op.id.as_str(), op)).collect();
    // The lengths, and the other fixed values. What was reached before was followed before.
    let (mut lengths, mut others) = (BTreeMap::new(), BTreeMap::new());
    for (i, (node, input)) in model.inputs().iter().zip(inputs).enumerate() {
        if !from(node, input) {
            continue;
        }
        let mut open = vec![(node.id.as_str(), node.unit == UnitCode::Metre)];
        while let Some((node, length)) = open.pop() {
            if (if length { &mut lengths } else { &mut others }).insert(node, i).is_some() {
                continue;
            }
            for e in after.get(node).into_iter().flatten() {
                let to = e.to.node.as_str();
                let mut next = |length: bool| {
                    if !(if length { &lengths } else { &others }).contains_key(to) {
                        open.push((to, length));
                    }
                };
                let Some(op) = operators.get(to).filter(|_| !length) else {
                    if length {
                        next(true);
                    }
                    continue;
                };
                if is(op, Operator::Linear) {
                    next(into_metres(op).any(|p| p.name == e.to.port));
                } else if is(op, Operator::Product) {
                    // Fixed only if everything in it is.
                    if before.get(to).into_iter().flatten().all(|n| others.contains_key(n)) {
                        next(false);
                    }
                }
            }
        }
    }
    lengths
}

/// A product with a length of the model in it, such as `L alpha dT` with L as an input that stays as the model has it:
/// made for one size like an operator that holds it as a parameter. It does not matter how the model is written:
///
/// - through which operators L goes into the product,
/// - whether a measured length goes in with it: in `(L + d) alpha dT` with a measured deviation d it is still L that
///   makes the size, however small or large L is. A small one gets no exception: a length that is added to the measured
///   value as well makes the value of the model another one, which is held back anyway.
///
/// A product of one length alone is a factor and no size.
fn length_inside(
    op: &OperatorNode,
    model: &UncertaintyModel,
    fixed: &BTreeMap<&str, usize>,
    inputs: &[Input],
) -> Option<OperatorNote> {
    if !is(op, Operator::Product) {
        return None;
    }
    if ProductParams::from_json(&op.params).is_ok_and(|p| matches!(p.terms(), [only] if only.power == 1)) {
        return None;
    }
    let mut sources = model.edges().iter().filter(|e| e.to.node == op.id).map(|e| e.from.node.as_str());
    let input = sources.find_map(|node| inputs.get(*fixed.get(node)?))?;
    Some(OperatorNote {
        id: op.id.clone(),
        algorithm: format!("{}@{}", op.algorithm_id, op.algorithm_version),
        holds_size: true,
        size: Some((input.id.clone(), input.mean)),
        corrects_value: false,
    })
}

/// The products that a length reaches which is measured as a deviation, such as `d alpha dT` with 4 um of 500 mm. Where
/// a fixed length goes in with it, as in `(L + d) alpha dT`, the size is there and has a mark.
fn deviations_as_lengths(
    model: &UncertaintyModel,
    fixed: &BTreeMap<&str, usize>,
    inputs: &[Input],
) -> Vec<(String, String)> {
    let is_deviation =
        |node: &InputNode, i: &Input| node.unit == UnitCode::Metre && i.measured.as_ref().is_some_and(|m| m.deviation);
    let deviations = lengths_from(model, inputs, &is_deviation);
    let of = |op: &OperatorNode| {
        if length_inside(op, model, fixed, inputs).is_some() {
            return None;
        }
        let (id, _) = length_inside(op, model, &deviations, inputs)?.size?;
        let input = inputs.iter().find(|i| i.id == id)?;
        Some((op.id.clone(), input.measured.as_ref()?.characteristic.clone()))
    };
    model.operators().iter().filter_map(of).collect()
}

fn declared(input: &InputNode) -> Result<(f64, f64), InputsError> {
    let wrong = |_| InputsError::Distribution { input: input.id.clone() };
    Ok((input.distribution.expectation().map_err(wrong)?, input.distribution.std_uncertainty().map_err(wrong)?))
}
