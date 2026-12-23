//! The characteristics of a project and the two commands that change them.

use super::event::CharEvent;
use super::patch::FieldPatch;
use super::CharError;
use crate::chars::dprof::{Branch, CharId, DprofState};
use crate::chars::model::{Characteristic, CharacteristicInput, Wire};
use crate::chars::qpid::{check_edit, CharIdentity, IdentError, Qpid, QpidAssigner};
use crate::chars::spec::{types::opt_cvalue, GoverningSpec, PlanId, SpecState};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_project::IdError;
use std::collections::{BTreeMap, BTreeSet};

/// The plans of the project (`CORE.PRJ`).
pub trait PlanIndex {
    /// Whether the project has this plan.
    fn has_plan(&self, plan: &PlanId) -> bool;
}

impl PlanIndex for BTreeSet<PlanId> {
    fn has_plan(&self, plan: &PlanId) -> bool {
        self.contains(plan)
    }
}

/// What the create command needs from the project.
pub struct CreateEnv<'a, 'b> {
    /// Gives identities and knows the IDs that are taken.
    pub ids: &'a mut QpidAssigner<'b>,
    /// Knows the plans.
    pub plans: &'a dyn PlanIndex,
}

/// The parameters of `gdt.create_characteristic@1`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateRequest {
    pub plan: String,
    pub characteristic: CharacteristicInput,
    /// An imported QPId to keep; without one a new identity is drawn.
    pub qpid: Option<String>,
}

/// A characteristic in its plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    plan: PlanId,
    identity: CharIdentity,
    characteristic: Characteristic,
}

impl Stored {
    /// The plan it was created in.
    pub fn plan(&self) -> &PlanId {
        &self.plan
    }
    /// Its identity, with the QPId text as imported.
    pub fn identity(&self) -> &CharIdentity {
        &self.identity
    }
    /// The characteristic.
    pub fn characteristic(&self) -> &Characteristic {
        &self.characteristic
    }
}

/// The result of either command.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    event: CharEvent,
    dry_run: bool,
}

impl Done {
    /// The characteristic after the change.
    pub fn characteristic(&self) -> &Characteristic {
        self.event.characteristic()
    }
    /// The event, also of a dry run: what the command would journal.
    pub fn planned(&self) -> &CharEvent {
        &self.event
    }
    /// The event to journal; `None` for a dry run.
    pub fn event(&self) -> Option<&CharEvent> {
        (!self.dry_run).then_some(&self.event)
    }
    /// The `--json` / MCP result: `{branch, characteristic, dry_run}`, and for the create command
    /// also `governing_spec` (null when nothing was inherited) and `plan`.
    pub fn to_value(&self) -> CValue {
        let text = |t: &str| CValue::Str(t.to_owned());
        let mut m: BTreeMap<String, CValue> = [
            ("branch".to_owned(), text(self.event.branch().as_str())),
            ("characteristic".to_owned(), self.characteristic().to_value()),
            ("dry_run".to_owned(), CValue::Bool(self.dry_run)),
        ]
        .into();
        if let CharEvent::Create { plan, governing_spec, .. } = &self.event {
            m.insert("governing_spec".to_owned(), opt_cvalue(governing_spec.as_deref()));
            m.insert("plan".to_owned(), text(plan.as_str()));
        }
        CValue::Obj(m)
    }
}

/// Characteristics, governing specs and defaults profiles, kept in step by the commands.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GdtState {
    working: BTreeMap<CharId, Stored>,
    agent: BTreeMap<CharId, Stored>,
    /// The governing specs. Their own commands work on these directly.
    pub specs: SpecState,
    /// The defaults profiles.
    pub dprof: DprofState,
}

fn bad(reason: &'static str) -> CharError {
    CharError::BadRequest { reason }
}

/// The ID every created characteristic has: the lowercase UUID of any spelling.
fn char_id(text: &str) -> Result<CharId, CharError> {
    let qpid = Qpid::parse(text).ok().filter(|q| q.as_str() == text).ok_or_else(|| bad("bad_char_id"))?;
    CharId::parse(&qpid.uuid().to_string()).ok_or_else(|| bad("bad_char_id"))
}

impl GdtState {
    /// No characteristics yet, with the governing specs and profiles of the project. An ID that
    /// already has a governing spec counts as taken.
    pub fn new(specs: SpecState, dprof: DprofState) -> GdtState {
        GdtState { specs, dprof, ..GdtState::default() }
    }

    /// A characteristic as seen from `branch`: the agent overlay first, then the working branch.
    pub fn get(&self, branch: Branch, id: &CharId) -> Option<&Stored> {
        let overlay = if branch == Branch::Agent { self.agent.get(id) } else { None };
        overlay.or_else(|| self.working.get(id))
    }

    /// Every characteristic seen from `branch`, by ID.
    pub fn characteristics(&self, branch: Branch) -> impl Iterator<Item = (&CharId, &Stored)> {
        let mut seen: BTreeMap<&CharId, &Stored> = self.working.iter().collect();
        if branch == Branch::Agent {
            seen.extend(&self.agent);
        }
        seen.into_iter()
    }

    fn put(&mut self, branch: Branch, id: CharId, stored: Stored) {
        match branch {
            Branch::Working => self.working.insert(id, stored),
            Branch::Agent => self.agent.insert(id, stored),
        };
    }

    /// `gdt.create_characteristic@1`: adds a characteristic to a plan on the caller's branch,
    /// with a new or imported identity and the governing spec its plan or tenant hands down.
    ///
    /// Checks, in this order: the plan ID (`bad_request`), the plan (`plan_not_found`), the
    /// characteristic, the governing spec, the size of the event, the imported QPId and the
    /// identity (`id_collision`). So an identity is only drawn for a call that is right in
    /// everything else. A dry run draws one too, to show the result; the next call gets another.
    pub fn create(
        &mut self,
        env: &mut CreateEnv<'_, '_>,
        principal: Principal,
        req: CreateRequest,
        dry_run: bool,
    ) -> Result<Done, CharError> {
        let plan = PlanId::parse(&req.plan).ok_or_else(|| bad("bad_plan_id"))?;
        if !env.plans.has_plan(&plan) {
            return Err(CharError::PlanNotFound);
        }
        let tried = self.add(principal, plan.clone(), CharIdentity::placeholder(), req.characteristic.clone(), true)?;
        check_tolerances(tried.characteristic())?;
        let imported = req.qpid.as_deref().map(Qpid::parse).transpose()?;
        let identity = env.ids.assign(imported)?;
        self.add(principal, plan, identity, req.characteristic, dry_run)
    }

    /// Runs a command again from its event, with the recorded identity: for replay, and for a
    /// command of another domain that holds this event in its own. That the plan exists is not
    /// checked. Compare [`Done::planned`] with `event` to see whether the result is the same.
    pub fn apply(&mut self, event: &CharEvent, dry_run: bool) -> Result<Done, CharError> {
        match event {
            CharEvent::Create { principal, plan, identity, characteristic, .. } => {
                let input = CharacteristicInput::from(characteristic.parts().clone());
                self.add(*principal, plan.clone(), identity.clone(), input, dry_run)
            }
            CharEvent::Edit { principal, characteristic } => self.replace(*principal, characteristic.clone(), dry_run),
        }
    }

    /// The part of [`GdtState::create`] that replay runs too.
    fn add(
        &mut self,
        principal: Principal,
        plan: PlanId,
        identity: CharIdentity,
        input: CharacteristicInput,
        dry_run: bool,
    ) -> Result<Done, CharError> {
        let branch = Branch::for_principal(principal);
        let id = identity.to_char_id().ok_or_else(|| bad("bad_char_id"))?;
        if self.get(branch, &id).is_some() || self.specs.governing_spec(branch, &id).is_some() {
            return Err(IdentError::Id(IdError::IdCollision(identity.uuid())).into());
        }
        let characteristic = Characteristic::new(input.with_id(id.clone()))?;
        characteristic.check_limit_order()?;
        // Everything that can fail is tried before the first change.
        let governing_spec = self.inherit(principal, &plan, &id, true)?.map(Box::new);
        let stored = Stored { plan: plan.clone(), identity: identity.clone(), characteristic: characteristic.clone() };
        let event = CharEvent::Create { principal, plan: plan.clone(), identity, characteristic, governing_spec };
        event.canonical_bytes()?;
        if !dry_run {
            self.inherit(principal, &plan, &id, false)?;
            self.put(branch, id, stored);
        }
        Ok(Done { event, dry_run })
    }

    fn inherit(
        &mut self,
        principal: Principal,
        plan: &PlanId,
        id: &CharId,
        dry_run: bool,
    ) -> Result<Option<GoverningSpec>, CharError> {
        let made = self.specs.create_characteristic(&mut self.dprof, principal, plan.as_str(), id.as_str(), dry_run)?;
        Ok(made.spec().cloned())
    }

    /// `gdt.edit_characteristic@1`: sets fields of a characteristic for everybody who reads
    /// the state. The identity stays: a path
    /// `id` with another value is `identity_immutable`, with the same value it has no effect.
    pub fn edit(
        &mut self,
        principal: Principal,
        char: &str,
        patch: &FieldPatch,
        dry_run: bool,
    ) -> Result<Done, CharError> {
        let id = char_id(char)?;
        let old = self.get(Branch::for_principal(principal), &id).ok_or(CharError::NotFound)?;
        for f in patch.fields().iter().filter(|f| f.path == "id") {
            let CValue::Str(text) = &f.value else {
                return Err(IdentError::MalformedQpid { reason: "not_uuid" }.into());
            };
            check_edit(&old.identity, Some(text))?;
        }
        let new = Characteristic::from_value(&patch.apply(old.characteristic.to_value())?)?;
        check_tolerances(&new)?;
        self.replace(principal, new, dry_run)
    }

    /// The part of [`GdtState::edit`] that replay runs too.
    fn replace(
        &mut self,
        principal: Principal,
        characteristic: Characteristic,
        dry_run: bool,
    ) -> Result<Done, CharError> {
        characteristic.check_limit_order()?;
        let branch = Branch::for_principal(principal);
        let id = characteristic.parts().id.clone();
        let old = self.get(branch, &id).ok_or(CharError::NotFound)?;
        let stored = Stored { characteristic: characteristic.clone(), ..old.clone() };
        let event = CharEvent::Edit { principal, characteristic };
        event.canonical_bytes()?;
        if !dry_run {
            self.put(branch, id, stored);
        }
        Ok(Done { event, dry_run })
    }

    /// The wire form of [`GdtState::create`]: `{plan, characteristic, qpid?}`.
    pub fn execute_create(
        &mut self,
        env: &mut CreateEnv<'_, '_>,
        principal: Principal,
        params: &CValue,
        dry_run: bool,
    ) -> Result<Done, CharError> {
        let m = object(params, &["characteristic", "plan", "qpid"])?;
        let input = m.get("characteristic").ok_or_else(|| bad("missing_characteristic"))?;
        let qpid = match m.get("qpid") {
            None => None,
            // White space around an ID is for the reader of an XML file to take off.
            Some(CValue::Str(t)) if t.trim() == t => Some(t.clone()),
            Some(_) => return Err(bad("bad_qpid")),
        };
        let plan = text(m, "plan").ok_or_else(|| bad("bad_plan_id"))?.to_owned();
        let req = CreateRequest { plan, characteristic: CharacteristicInput::from_value(input)?, qpid };
        self.create(env, principal, req, dry_run)
    }

    /// The wire form of [`GdtState::edit`]: `{char, set: [{path, value}, ..]}`.
    pub fn execute_edit(&mut self, principal: Principal, params: &CValue, dry_run: bool) -> Result<Done, CharError> {
        let m = object(params, &["char", "set"])?;
        let char = text(m, "char").ok_or_else(|| bad("bad_char_id"))?;
        let patch = FieldPatch::from_value(m.get("set").ok_or_else(|| bad("set_not_a_list"))?)?;
        self.edit(principal, char, &patch, dry_run)
    }
}

/// Not asked in replay: a journal can hold what an earlier version took.
fn check_tolerances(characteristic: &Characteristic) -> Result<(), CharError> {
    characteristic.parts().fcf.as_ref().map_or(Ok(()), |fcf| Ok(fcf.check_tolerances()?))
}

fn object<'a>(v: &'a CValue, known: &[&str]) -> Result<&'a BTreeMap<String, CValue>, CharError> {
    let CValue::Obj(m) = v else { return Err(bad("params_not_an_object")) };
    if m.keys().any(|k| !known.contains(&k.as_str())) {
        return Err(bad("unknown_parameter"));
    }
    Ok(m)
}

fn text<'a>(m: &'a BTreeMap<String, CValue>, key: &str) -> Option<&'a str> {
    match m.get(key) {
        Some(CValue::Str(t)) => Some(t),
        _ => None,
    }
}
