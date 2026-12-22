//! What the inputs of a bound model are for one result, before anything is propagated: which measured
//! value each input gets, from which result, and what is known about it (`UNC.PROP.LPU.CMD`,
//! `UNC.PROP.MCM.CMD`, `UNC.PROP.SELECT`; D-089).
//!
//! **What this does not do.** No distribution is moved and no number is computed. How a measured value
//! enters the propagation is rule 1 of D-089, which is a proposal. No command uses this module yet.
//! Rules 5 and 6 (values below zero, sizes in operators) and unknown corrections are not here either.
//!
//! **Refused**, because every number made from it would be wrong: a value that has an uncertainty of its
//! own, which a model cannot take over yet (rule 3), one value for two inputs (rule 4), a characteristic
//! with several results, and a value in another unit than the input.
//!
//! **Marked**, because a number can be made and has to say so: a value without a known uncertainty
//! (rule 3), and values of different characteristics whose correlation the model does not state (rule 7).

use crate::model_bind::{Bound, Path};
use crate::results::{Results, ResultsError};
use crate::uec::{Declarations, UecError};
use fid_kunc::model::{InputNode, UncertaintyModel};
use fid_kunc::EvidenceClass;
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fmt;

/// A measured value that an input gets.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    /// The characteristic, by its project-wide ID.
    pub characteristic: String,
    /// The result that the value comes from.
    pub result: String,
    /// The value, in the unit of the input.
    pub value: f64,
    /// Whether it is the value of the result that is evaluated.
    pub own: bool,
    /// The statement of that result. For the result that is evaluated, it is the one that a new statement
    /// replaces.
    pub statement: Digest,
    /// Nobody knows the uncertainty of the value, and it is not that of the result that is evaluated.
    pub uncertainty_unknown: bool,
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
    /// In the order of the model.
    pub inputs: Vec<Input>,
    /// Pairs of inputs that get the values of different characteristics and are in no correlation group
    /// together.
    pub correlation_not_declared: Vec<(String, String)>,
}

impl Inputs {
    /// The marks that hold back a release, each once.
    pub fn marks(&self) -> Vec<&'static str> {
        let unknown = self.inputs.iter().any(|i| i.measured.as_ref().is_some_and(|m| m.uncertainty_unknown));
        let marks = [
            ("value_uncertainty_unknown", unknown),
            ("correlation_not_declared", !self.correlation_not_declared.is_empty()),
        ];
        marks.into_iter().filter(|(_, on)| *on).map(|(mark, _)| mark).collect()
    }
}

/// Why there are no inputs.
#[derive(Debug, Clone, PartialEq)]
pub enum InputsError {
    /// The model is not the one that was bound.
    OtherModel,
    /// The map does not say what an input gets.
    NotMapped { input: String },
    /// Two inputs would get the same value.
    ValueUsedTwice { input: String },
    /// The value has an uncertainty of its own, and the model does not say what to do with it.
    ValueUncertaintyUnresolved { input: String, characteristic: String },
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
            InputsError::ValueUncertaintyUnresolved { .. } => "value_uncertainty_unresolved",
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
            | InputsError::Distribution { input } => write!(f, "{code}: {input}"),
            InputsError::ValueUncertaintyUnresolved { input, characteristic } => {
                write!(f, "{code}: {input} gets the value of {characteristic}, which has an uncertainty that the model does not take over")
            }
            InputsError::UnitDiffers { input, characteristic } => write!(f, "{code}: {input} and {characteristic}"),
            InputsError::Result { characteristic, error } => write!(f, "{characteristic}: {error}"),
            InputsError::Uncertainty(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for InputsError {}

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
                let found = results.result(id);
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
                if facts.quantity.map(|q| q.si()) != Some(input.unit.as_str()) {
                    return Err(InputsError::UnitDiffers { input: input.id.clone(), characteristic });
                }
                let value = facts.value.clone();
                let value =
                    value.map_err(|error| InputsError::Result { characteristic: characteristic.clone(), error })?;
                let statement = declarations.statement_of(&facts).map_err(InputsError::Uncertainty)?;
                let is_own = characteristic == evaluated;
                let unknown = statement.class() == EvidenceClass::Uec0;
                if !is_own && !unknown {
                    return Err(InputsError::ValueUncertaintyUnresolved { input: input.id.clone(), characteristic });
                }
                Some(Measured {
                    characteristic,
                    result: facts.id,
                    value: value.nearest,
                    own: is_own,
                    statement: statement.digest(),
                    uncertainty_unknown: !is_own,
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
    Ok(Inputs {
        result: own.id,
        characteristic: evaluated,
        binding: bound.id.clone(),
        model: model.digest(),
        inputs,
        correlation_not_declared,
    })
}

fn declared(input: &InputNode) -> Result<(f64, f64), InputsError> {
    let wrong = |_| InputsError::Distribution { input: input.id.clone() };
    Ok((input.distribution.expectation().map_err(wrong)?, input.distribution.std_uncertainty().map_err(wrong)?))
}
