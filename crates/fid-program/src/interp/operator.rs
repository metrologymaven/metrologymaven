//! Operator steps (spec node `AUTO.PROG.INTERP.OPIN`).
//!
//! At an `operator` step the engine emits one `waiting_operator` event with the step's
//! descriptor and executes nothing else. [`RunHandle::submit_operator_input`] accepts exactly
//! one answer for exactly the step waited at: it takes the handle by `&mut`, so the match, the
//! journal append and the binding are one operation. The answer is validated again with
//! [`validate`], whatever the caller checked. An accepted answer is appended through the host's
//! [`RunJournal`] as one [`RunInput`] before anything is bound; if the append fails, nothing is
//! bound and the run keeps waiting.
//!
//! **Binding.** A field binds to the variable of the same name in scope at the step (the format
//! declares no other link). A field with no such variable is only journaled. A variable whose
//! type cannot hold the field's response stops the run with `operator_variable_type` before
//! anyone is asked. Text and element answers mark the variable `untrusted`
//! ([`super::engine::Variable`], CONSTITUTION C6). An optional field left unanswered binds
//! nothing.
//!
//! **Replay.** A run started with recorded inputs takes each answer from its record: it emits no
//! `waiting_operator` event, appends nothing and binds the same values. A step with no record,
//! or a record its descriptor refuses, stops the run with `replay_input_missing` or
//! `answer_invalid`.

use super::call::{obj, Stop};
use super::engine::{Phase, RunEvent, RunEventKind, RunHandle, StepKey};
use crate::expr::eval::Value;
use crate::expr::types::Type;
use crate::fmt::Uuid7;
use crate::oper::{validate, AnswerValue, Field, FieldError, OperatorDescriptor, ResponseType, ValidAnswer};
use fid_bus::principal::PrincipalRef;
use fid_canon::CValue;
use std::fmt;

/// The stop code of a step whose variable cannot hold its answer.
pub const OPERATOR_VARIABLE_TYPE: &str = "operator_variable_type";
/// The stop code of a replayed step without a recorded answer.
pub const REPLAY_INPUT_MISSING: &str = "replay_input_missing";
/// The code of a refused answer.
pub const ANSWER_INVALID: &str = "answer_invalid";

/// The run-input record of one accepted answer.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInput {
    pub run_id: Uuid7,
    pub step: StepKey,
    /// Field name to value, decimals and quantities as the operator wrote them.
    pub answer: CValue,
    /// Who answered.
    pub principal: PrincipalRef,
}

impl RunInput {
    /// `{"answer", "iteration_path", "principal", "run_id", "step_id"}`.
    pub fn to_value(&self) -> CValue {
        let mut o = match self.step.to_value() {
            CValue::Obj(m) => m,
            _ => Default::default(),
        };
        o.insert("answer".into(), self.answer.clone());
        o.insert("principal".into(), self.principal.to_value());
        o.insert("run_id".into(), CValue::Str(self.run_id.to_string()));
        CValue::Obj(o)
    }
}

/// Where a run's operator answers are journaled: the run's own branch.
pub trait RunJournal {
    /// Appends one record and returns its entry hash; `Err` (display-safe) means nothing was
    /// appended.
    fn append_run_input(&mut self, input: &RunInput) -> Result<String, String>;
}

/// Why an answer was not accepted. The run keeps waiting, if it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorInputError {
    /// The run does not wait at this step, or its answer was accepted already.
    NotWaiting,
    /// The descriptor refuses the answer.
    AnswerInvalid(Vec<FieldError>),
    /// The record could not be appended.
    JournalFailed(String),
}

impl OperatorInputError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            OperatorInputError::NotWaiting => "not_waiting",
            OperatorInputError::AnswerInvalid(_) => ANSWER_INVALID,
            OperatorInputError::JournalFailed(_) => "journal_failed",
        }
    }
}

impl fmt::Display for OperatorInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OperatorInputError::NotWaiting => f.write_str("not_waiting"),
            OperatorInputError::AnswerInvalid(e) => write!(f, "answer_invalid: {} field error(s)", e.len()),
            OperatorInputError::JournalFailed(e) => write!(f, "journal_failed: {e}"),
        }
    }
}

impl std::error::Error for OperatorInputError {}

/// The answer document of a validated answer.
pub fn answer_document(a: &ValidAnswer) -> CValue {
    CValue::Obj(a.fields.iter().map(|(k, v)| (k.clone(), v.to_value())).collect())
}

/// Whether a variable of `ty` can hold every answer of `f`.
fn holds(ty: &Type, f: &Field) -> bool {
    match f.response {
        ResponseType::Ack | ResponseType::Bool => *ty == Type::Bool,
        ResponseType::Integer => matches!(ty, Type::Int | Type::Decimal),
        ResponseType::Decimal => *ty == Type::Decimal,
        ResponseType::Quantity => match (ty, &f.quantity) {
            (Type::Quantity(crate::expr::types::Kind::Named(k)), Some((kind, _))) => k == kind,
            _ => false,
        },
        ResponseType::Text => *ty == Type::Str,
        ResponseType::Choice => match ty {
            Type::Str => true,
            Type::Enum(set) => f.rules.choices.iter().all(|c| set.contains(c)),
            _ => false,
        },
        ResponseType::Element => matches!(ty, Type::Element(_)),
    }
}

/// The typed value of an answer for a variable of `ty`, and whether it is untrusted.
fn typed(a: &AnswerValue, ty: &Type) -> Option<(Value, bool)> {
    let plain = |t: &str| t.strip_prefix('+').unwrap_or(t).to_string();
    let trusted = |v: Value| Some((v, false));
    match a {
        AnswerValue::Ack => trusted(Value::bool(true)),
        AnswerValue::Bool(b) => trusted(Value::bool(*b)),
        AnswerValue::Integer(d) if *ty == Type::Int => trusted(Value::int(plain(d.authored()).parse().ok()?)),
        AnswerValue::Integer(d) | AnswerValue::Decimal(d) => trusted(Value::dec(&plain(d.authored()), None).ok()?),
        AnswerValue::Quantity { value, unit } => trusted(Value::dec(&plain(value.authored()), Some(unit)).ok()?),
        AnswerValue::Text(t) => Some((Value::str(t.as_untrusted_str()), true)),
        AnswerValue::Choice(c) => trusted(if *ty == Type::Str { Value::str(c) } else { Value::enum_member(c) }),
        AnswerValue::Element(t) => Some((Value::element(t.as_untrusted_str()), true)),
    }
}

impl RunHandle {
    /// Begins the operator step `key` (after its hooks allowed it): waits, or takes the recorded
    /// answer in replay.
    pub(super) fn begin_operator(
        &mut self,
        key: &StepKey,
        descriptor: OperatorDescriptor,
        emit: &mut dyn FnMut(&RunEvent),
    ) -> Result<bool, Stop> {
        for f in &descriptor.fields {
            if let Some(v) = self.variable(&f.name) {
                if !holds(v.ty(), f) {
                    let detail = obj([
                        ("field", CValue::Str(f.name.clone())),
                        ("response", CValue::Str(f.response.as_str().into())),
                        ("type", CValue::Str(v.ty().to_string())),
                    ]);
                    return Err(Stop { code: OPERATOR_VARIABLE_TYPE.into(), detail });
                }
            }
        }
        if let Some(recorded) = &self.recorded {
            let doc = recorded.get(key).cloned().ok_or_else(|| {
                Stop::new(REPLAY_INPUT_MISSING, "the journal holds no run-input record for this step")
            })?;
            let answer = validate(&descriptor, &doc)
                .map_err(|e| Stop::new(ANSWER_INVALID, &format!("the recorded answer has {} error(s)", e.len())))?;
            self.bind_answer(&answer)?;
            return Ok(true);
        }
        let kind = RunEventKind::WaitingOperator { descriptor: self.descriptor_document() };
        self.emit(kind, Some(key.clone()), emit);
        self.phase = Phase::Waiting { key: key.clone(), descriptor: Box::new(descriptor) };
        Ok(false)
    }

    /// The operator step the run waits at, and what it asks.
    pub fn waiting(&self) -> Option<(&StepKey, &OperatorDescriptor)> {
        match &self.phase {
            Phase::Waiting { key, descriptor } => Some((key, descriptor)),
            _ => None,
        }
    }

    fn bind_answer(&mut self, answer: &ValidAnswer) -> Result<(), Stop> {
        for (name, a) in &answer.fields {
            let Some(ty) = self.variable(name).map(|v| v.ty().clone()) else { continue };
            let (value, untrusted) = typed(a, &ty)
                .ok_or_else(|| Stop::new(ANSWER_INVALID, &format!("the answer of {name} does not fit its variable")))?;
            self.set_variable(name, value, untrusted)?;
        }
        Ok(())
    }

    /// Accepts `answer` by `principal` for the step the run waits at (module docs) and returns
    /// the entry hash of its run-input record. Drive the run on with [`RunHandle::run`].
    pub fn submit_operator_input(
        &mut self,
        key: &StepKey,
        answer: &ValidAnswer,
        principal: &PrincipalRef,
        journal: &mut dyn RunJournal,
    ) -> Result<String, OperatorInputError> {
        let descriptor = match &self.phase {
            Phase::Waiting { key: at, descriptor } if at == key && !self.cancelled() => descriptor.clone(),
            _ => return Err(OperatorInputError::NotWaiting),
        };
        let valid = validate(&descriptor, &answer_document(answer)).map_err(OperatorInputError::AnswerInvalid)?;
        // Bind on a copy of the variables first, so that nothing can fail after the append.
        let before = self.frames.clone();
        let globals = self.globals.clone();
        if let Err(s) = self.bind_answer(&valid) {
            (self.frames, self.globals) = (before, globals);
            let _ = s;
            return Err(OperatorInputError::AnswerInvalid(Vec::new()));
        }
        let input = RunInput {
            run_id: self.scope.run_id,
            step: key.clone(),
            answer: answer_document(&valid),
            principal: principal.clone(),
        };
        match journal.append_run_input(&input) {
            Ok(entry) => {
                self.phase = Phase::Answered { key: key.clone() };
                Ok(entry)
            }
            Err(e) => {
                (self.frames, self.globals) = (before, globals);
                Err(OperatorInputError::JournalFailed(e))
            }
        }
    }
}
