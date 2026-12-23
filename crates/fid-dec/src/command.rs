//! The seven commands, their parameters and the one entry that runs a call.

use crate::bind::{self, Author, Named, MAX_REASON_CHARS};
use crate::evaluate::{
    evaluate, explain, terms, DecisionExplanation, DecisionView, Inputs, ModelAnswered, PROVISIONAL,
};
use crate::resolve::RuleBook;
use crate::store::{DecEvent, Rules, Target, MAX_EVENT_BYTES, MAX_TARGETS};
use crate::DecError;
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_kdec::RuleKind;
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_store::settings::is_agent_branch;
use fid_unc::model_store::AuthorKind;
use fid_unc::results::{Results, MAX_ID_BYTES};
use fid_unc::uec::Declarations;
use std::collections::BTreeMap;

/// `decide.adopt_rule@1`.
pub const ADOPT_RULE: &str = "decide.adopt_rule@1";
/// `decide.bind_rule@1`.
pub const BIND_RULE: &str = "decide.bind_rule@1";
/// `decide.change_rule@1`.
pub const CHANGE_RULE: &str = "decide.change_rule@1";
/// `decide.evaluate_rule@1`.
pub const EVALUATE_RULE: &str = "decide.evaluate_rule@1";
/// `decide.explain_decision@1`.
pub const EXPLAIN_DECISION: &str = "decide.explain_decision@1";
/// `decide.list_rule@1`.
pub const LIST_RULE: &str = "decide.list_rule@1";
/// `decide.set_default_rule@1`.
pub const SET_DEFAULT_RULE: &str = "decide.set_default_rule@1";

const MAX_RULE_BYTES: usize = 256;
const KINDS: [RuleKind; 4] =
    [RuleKind::ConformanceProbability, RuleKind::SimpleAcceptance, RuleKind::GuardBand, RuleKind::LabelOnly];

/// Where an event is committed. `Err` means that nothing was.
pub trait DecJournal {
    /// Commits one event on the branch it names.
    fn commit(&mut self, event: &DecEvent) -> Result<(), String>;
}

/// What the commands get.
pub struct DecCtx<'a> {
    /// The bus-derived principal of the call.
    pub principal: &'a Principal,
    /// The branch the bus routed the call to.
    pub branch: &'a str,
    /// The characteristics and results of the project.
    pub results: &'a dyn Results,
    /// The declared uncertainties of that branch.
    pub declarations: &'a Declarations,
    /// Whether people answer for a model and for what connected it to a characteristic (`fid_unc::model_bind::ModelBindings::answers_for`).
    pub model_answered: &'a ModelAnswered<'a>,
    /// The rules there are.
    pub book: &'a RuleBook,
    /// The rules chosen on that branch.
    pub rules: &'a mut Rules,
    /// Draws a binding ID.
    pub new_id: &'a mut dyn FnMut() -> Result<String, String>,
    /// The journal seam.
    pub journal: &'a mut dyn DecJournal,
}

impl DecCtx<'_> {
    fn inputs(&self) -> Inputs<'_> {
        Inputs {
            rules: self.rules,
            book: self.book,
            declarations: self.declarations,
            model_answered: self.model_answered,
        }
    }

    fn author(&self) -> Result<Author, DecError> {
        let kind = AuthorKind::of(self.principal.kind()).ok_or(DecError::PolicyRefused { reason: "author_kind" })?;
        // The rule of the bus router, checked again here.
        match (kind == AuthorKind::Agent, is_agent_branch(self.branch)) {
            (false, true) => return Err(DecError::PolicyRefused { reason: "agent_branch" }),
            (true, false) => return Err(DecError::PolicyRefused { reason: "not_agent_branch" }),
            (true, true) | (false, false) => {}
        }
        Ok(Author { kind, by: self.principal.id().as_str().to_owned(), branch: self.branch.to_owned() })
    }

    fn commit(&mut self, event: &DecEvent) -> Result<(), DecError> {
        // An event over the limit of the reader would lock every later command out of its rules.
        if event.to_canonical_bytes()?.len() > MAX_EVENT_BYTES {
            return Err(DecError::TooManyResults);
        }
        // The rules take it first: an event they refuse is never journaled.
        let mut after = self.rules.clone();
        after.restore(event)?;
        self.journal.commit(event).map_err(DecError::Journal)?;
        *self.rules = after;
        Ok(())
    }
}

const RESULT_DOC: &str = "The ID of the result, or of a characteristic that has exactly one result. If several plans have the ID, it needs its plan: <plan>/<id>.";
const RULE_DOC: &str =
    "The rule, dr:<id>@<version>, for example dr:simple-acceptance@1 or dr:guard-band(r=1)@1 (decide.list_rule@1).";
const CHARS_DOC: &str = "The characteristics. If several plans have an ID, it needs its plan: <plan>/<id>. Give either chars or plan_default.";
const PLAN_DOC: &str = "true sets the default of a plan, for each of its characteristics without a rule of its own.";

/// Parameters of `decide.evaluate_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct EvaluateParams {
    #[fid(description = RESULT_DOC, min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(description = "A rule to try instead of the one that applies. The decision is marked what_if and never stored.", min_length = 1, max_length = MAX_RULE_BYTES)]
    pub rule: Option<String>,
    #[fid(description = "true adds the consumer and producer risk.")]
    pub risk: Option<bool>,
}

/// Parameters of `decide.explain_decision@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ExplainParams {
    #[fid(description = RESULT_DOC, min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
}

/// Parameters of `decide.list_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ListParams {
    #[fid(
        description = "Only rules of this kind: conformance_probability, simple_acceptance, guard_band or label_only.",
        min_length = 1,
        max_length = 32
    )]
    pub kind: Option<String>,
}

/// Parameters of `decide.bind_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct BindParams {
    #[fid(description = CHARS_DOC, min_items = 1, max_items = MAX_TARGETS)]
    pub chars: Option<Vec<String>>,
    #[fid(description = PLAN_DOC)]
    pub plan_default: Option<bool>,
    #[fid(description = "With plan_default: which plan, as the IDs of its characteristics begin. Needed if the project has several.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub plan: Option<String>,
    #[fid(description = RULE_DOC, min_length = 1, max_length = MAX_RULE_BYTES)]
    pub rule: String,
}

/// Parameters of `decide.change_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeParams {
    #[fid(description = CHARS_DOC, min_items = 1, max_items = MAX_TARGETS)]
    pub chars: Option<Vec<String>>,
    #[fid(description = PLAN_DOC)]
    pub plan_default: Option<bool>,
    #[fid(description = "With plan_default: which plan, as the IDs of its characteristics begin. Needed if the project has several.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub plan: Option<String>,
    #[fid(description = RULE_DOC, min_length = 1, max_length = MAX_RULE_BYTES)]
    pub rule: String,
    #[fid(description = "Why the rule changes. Needed; it is kept with every result the change concerns. Whoever reads the decision sees this text, agents included.", max_length = MAX_REASON_CHARS, untrusted = true)]
    pub reason: Option<String>,
}

/// Parameters of `decide.adopt_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct AdoptParams {
    #[fid(description = "The ID of the binding to adopt.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub binding: String,
}

/// Parameters of `decide.set_default_rule@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct SetDefaultParams {
    #[fid(description = RULE_DOC, min_length = 1, max_length = MAX_RULE_BYTES)]
    pub rule: String,
    #[fid(description = "Why the default changes. Needed as soon as results are decided otherwise because of it; it is kept with each. Whoever reads the decision sees this text, agents included.", max_length = MAX_REASON_CHARS, untrusted = true)]
    pub reason: Option<String>,
}

/// One rule of the list.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct RuleRow {
    #[fid(description = "The rule, dr:<id>@<version>.")]
    pub rule: String,
    #[fid(description = "Its kind and parameters. r=<factor>: the call gives the factor.")]
    pub terms: Vec<String>,
    #[fid(
        description = "The standard it follows, as designator, edition and clause. [unverified]: nobody has checked it against the text of the standard."
    )]
    pub standard: Option<String>,
    #[fid(description = "provisional: no metrologist has reviewed how the rule and its numbers read the standard.")]
    pub interpretation: String,
    #[fid(description = "True for a rule of the tenant, false for a built-in one.")]
    pub customer: bool,
}

/// Result of `decide.list_rule@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct RuleList {
    #[fid(description = "The built-in rules, then those of the tenant.")]
    pub rules: Vec<RuleRow>,
}

/// One binding of a result.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct BindingRow {
    #[fid(description = "The ID of the binding.")]
    pub binding: String,
    #[fid(description = "The characteristic, with its plan. Absent for the default of a plan.")]
    pub characteristic: Option<String>,
    #[fid(description = "The plan whose default it is.")]
    pub plan: Option<String>,
}

/// Result of `decide.bind_rule@1` and `decide.change_rule@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct BindResult {
    #[fid(description = "The new bindings.")]
    pub bindings: Vec<BindingRow>,
    #[fid(description = "The rule.")]
    pub rule: String,
    #[fid(
        description = "True when an agent or a script bound it: decisions under it are not releasable until decide.adopt_rule@1 adopts it."
    )]
    pub proposal: bool,
    #[fid(description = "The results marked rule_changed_after_measurement.")]
    pub marked_results: Vec<String>,
}

/// Result of `decide.adopt_rule@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct AdoptResult {
    #[fid(description = "The adopted binding.")]
    pub binding: String,
    #[fid(description = "The rule.")]
    pub rule: String,
    #[fid(description = "Who adopted it.")]
    pub adopted_by: String,
    #[fid(description = "What they are: human, agent or script.")]
    pub adopted_by_kind: String,
}

/// Result of `decide.set_default_rule@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct SetDefaultResult {
    #[fid(description = "The default before.")]
    pub previous: Option<String>,
    #[fid(description = "The default since.")]
    pub rule: String,
    #[fid(description = "The results marked rule_changed_after_measurement.")]
    pub marked_results: Vec<String>,
}

fn authorise(principal: &Principal, def: &CommandDef) -> Result<(), DecError> {
    fid_bus::policy::class::authorise_class(principal, def).map_err(|e| DecError::PolicyRefused { reason: e.reason() })
}

#[fid_command(
    id = "decide.evaluate_rule",
    major = 1,
    title = "Evaluate decision rule",
    description = "Decides whether a result conforms, under the decision rule that applies to its characteristic: the bound rule, the default of the plan, of the tenant or of the dialect. The answer names the rule and the level it comes from, the uncertainty used and what to know about it. A result without a rule or an uncertainty is NOT_DECIDABLE with the reason. Nothing is stored.",
    side_effect = R1,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["dec.rule.evaluate@1.0.0", "dec.risk.compute@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn evaluate_rule(ctx: &mut DecCtx<'_>, params: EvaluateParams) -> Result<DecisionView, DecError> {
    authorise(ctx.principal, &__fid_command_evaluate_rule().def)?;
    let result = ctx.results.result(&params.result)?;
    let what_if = params.rule.map(|r| ctx.book.named(&r)).transpose()?;
    Ok(evaluate(&ctx.inputs(), &result, what_if.as_ref(), params.risk.unwrap_or(false))?.0)
}

#[fid_command(
    id = "decide.explain_decision",
    major = 1,
    title = "Explain decision",
    description = "Says how a result is decided: the rule, the level it comes from, what it asks, the value, limits and uncertainty it reads, the outcome with its risk and every later change of the rule. For NOT_DECIDABLE it gives the reason and the commands that fix it.",
    side_effect = R0,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = ["dec.rule.evaluate@1.0.0", "dec.risk.compute@1.0.0"],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn explain_decision(ctx: &mut DecCtx<'_>, params: ExplainParams) -> Result<DecisionExplanation, DecError> {
    authorise(ctx.principal, &__fid_command_explain_decision().def)?;
    let result = ctx.results.result(&params.result)?;
    explain(&ctx.inputs(), &result)
}

#[fid_command(
    id = "decide.list_rule",
    major = 1,
    title = "List decision rules",
    description = "Lists the decision rules a characteristic can be bound to: the built-in ones and those of the tenant, with kind, parameters and the standard they follow.",
    side_effect = R0,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = Natural,
    fs_effect = None,
    undo = NotUndoable,
    preconditions = [],
    effects = [],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn list_rule(ctx: &mut DecCtx<'_>, params: ListParams) -> Result<RuleList, DecError> {
    authorise(ctx.principal, &__fid_command_list_rule().def)?;
    let kind = match params.kind {
        None => None,
        Some(k) => Some(
            KINDS.into_iter().find(|kind| kind.wire() == k).ok_or(DecError::BadParams { detail: "unknown kind" })?,
        ),
    };
    let rows = ctx.book.rules().filter(|r| kind.is_none_or(|k| r.kind() == k)).map(|r| RuleRow {
        rule: r.rule_ref().to_string(),
        terms: terms(r),
        standard: r.standards_ref().map(|s| format!("{}:{}, {} [unverified]", s.designator(), s.edition(), s.clause())),
        interpretation: PROVISIONAL.to_owned(),
        customer: r.id().is_customer(),
    });
    Ok(RuleList { rules: rows.collect() })
}

fn bound(event: &DecEvent) -> Result<BindResult, DecError> {
    let DecEvent::Bind { bindings, rule, change, author_kind, .. } = event else {
        return Err(DecError::Internal("not a binding"));
    };
    let rows = bindings.iter().map(|(target, id)| BindingRow {
        binding: id.clone(),
        characteristic: match target {
            Target::Plan(_) => None,
            Target::Characteristic(c) => Some(c.clone()),
        },
        plan: match target {
            Target::Plan(p) => Some(p.clone()),
            Target::Characteristic(_) => None,
        },
    });
    Ok(BindResult {
        bindings: rows.collect(),
        rule: rule.to_string(),
        proposal: *author_kind != AuthorKind::Human,
        marked_results: change.iter().flat_map(|(_, marks)| marks).map(|m| m.result.clone()).collect(),
    })
}

#[fid_command(
    id = "decide.bind_rule",
    major = 1,
    title = "Bind decision rule",
    description = "Binds a decision rule to characteristics, or as the default of the plan, before there is any result. Once a characteristic has a result, decide.change_rule@1 changes its rule. What an agent or a script binds is a proposal until decide.adopt_rule@1 adopts it.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [BIND_RULE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn bind_rule(ctx: &mut DecCtx<'_>, params: BindParams) -> Result<BindResult, DecError> {
    authorise(ctx.principal, &__fid_command_bind_rule().def)?;
    let author = ctx.author()?;
    let chars = params.chars.unwrap_or_default();
    let plan_default = params.plan_default.unwrap_or(false);
    let named = Named { chars: &chars, plan_default, plan: params.plan.as_deref() };
    let event = bind::bind(ctx.rules, ctx.book, ctx.results, named, &params.rule, author, &mut *ctx.new_id)?;
    ctx.commit(&event)?;
    bound(&event)
}

#[fid_command(
    id = "decide.change_rule",
    major = 1,
    title = "Change decision rule",
    description = "Gives characteristics another decision rule although they have results. Needs a reason. Every result is marked rule_changed_after_measurement with the old and the new rule, and each later decision shows the mark.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [CHANGE_RULE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn change_rule(ctx: &mut DecCtx<'_>, params: ChangeParams) -> Result<BindResult, DecError> {
    authorise(ctx.principal, &__fid_command_change_rule().def)?;
    let author = ctx.author()?;
    let chars = params.chars.unwrap_or_default();
    let plan_default = params.plan_default.unwrap_or(false);
    let named = Named { chars: &chars, plan_default, plan: params.plan.as_deref() };
    let reason = params.reason.as_deref();
    let event = bind::change(ctx.rules, ctx.book, ctx.results, named, &params.rule, reason, author, &mut *ctx.new_id)?;
    ctx.commit(&event)?;
    bound(&event)
}

#[fid_command(
    id = "decide.adopt_rule",
    major = 1,
    title = "Adopt decision rule",
    description = "Adopts the rule that an agent or a script bound. Decisions under it can be released from then on. A person, an agent or a script may adopt, and the record names who did.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [ADOPT_RULE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn adopt_rule(ctx: &mut DecCtx<'_>, params: AdoptParams) -> Result<AdoptResult, DecError> {
    authorise(ctx.principal, &__fid_command_adopt_rule().def)?;
    let event = bind::adopt(ctx.rules, &params.binding, ctx.author()?)?;
    ctx.commit(&event)?;
    let rule = ctx.rules.binding(&params.binding).ok_or(DecError::BindingNotFound)?.rule.to_string();
    let DecEvent::Adopt { author_kind, by, .. } = event else { return Err(DecError::Internal("not an adoption")) };
    let adopted_by_kind = author_kind.as_str().to_owned();
    Ok(AdoptResult { binding: params.binding, rule, adopted_by: by, adopted_by_kind })
}

#[fid_command(
    id = "decide.set_default_rule",
    major = 1,
    title = "Set default decision rule",
    description = "Sets the decision rule of the tenant for every characteristic without a rule of its own or of its plan. Results it decides otherwise are marked rule_changed_after_measurement, which needs a reason. The journal keeps the default before and since.",
    side_effect = A0,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [SET_DEFAULT_RULE],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn set_default_rule(ctx: &mut DecCtx<'_>, params: SetDefaultParams) -> Result<SetDefaultResult, DecError> {
    authorise(ctx.principal, &__fid_command_set_default_rule().def)?;
    let author = ctx.author()?;
    let event = bind::set_default(ctx.rules, ctx.book, ctx.results, &params.rule, params.reason.as_deref(), author)?;
    ctx.commit(&event)?;
    let DecEvent::Default { previous, rule, change, .. } = event else {
        return Err(DecError::Internal("not a default"));
    };
    Ok(SetDefaultResult {
        previous: previous.map(|r| r.to_string()),
        rule: rule.to_string(),
        marked_results: change.into_iter().flat_map(|(_, marks)| marks).map(|m| m.result).collect(),
    })
}

fid_commands![evaluate_rule, explain_decision, list_rule, bind_rule, change_rule, adopt_rule, set_default_rule];

/// The command definitions, for the registry build.
pub fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

// ------------------------------------------------------------------ the entry of the bus

struct Args<'a>(&'a BTreeMap<String, CValue>);

impl<'a> Args<'a> {
    /// The parameter object, whose keys must be among `keys`.
    fn of(params: &'a CValue, keys: &[&str]) -> Result<Args<'a>, DecError> {
        let CValue::Obj(o) = params else { return Err(DecError::BadParams { detail: "params is not an object" }) };
        if o.keys().any(|k| !keys.contains(&k.as_str())) {
            return Err(DecError::BadParams { detail: "unknown parameter" });
        }
        Ok(Args(o))
    }

    fn opt(&self, k: &str) -> Result<Option<String>, DecError> {
        match self.0.get(k) {
            None => Ok(None),
            Some(CValue::Str(s)) => Ok(Some(s.clone())),
            Some(_) => Err(DecError::BadParams { detail: "parameter is not a string" }),
        }
    }

    fn req(&self, k: &str) -> Result<String, DecError> {
        self.opt(k)?.ok_or(DecError::BadParams { detail: "missing parameter" })
    }

    fn flag(&self, k: &str) -> Result<Option<bool>, DecError> {
        match self.0.get(k) {
            None => Ok(None),
            Some(CValue::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(DecError::BadParams { detail: "parameter is not a boolean" }),
        }
    }

    fn chars(&self) -> Result<Option<Vec<String>>, DecError> {
        let bad = DecError::BadParams { detail: "chars is not a list of texts" };
        match self.0.get("chars") {
            None => Ok(None),
            Some(CValue::Arr(a)) => a
                .iter()
                .map(|v| match v {
                    CValue::Str(s) => Ok(s.clone()),
                    _ => Err(bad.clone()),
                })
                .collect::<Result<_, _>>()
                .map(Some),
            Some(_) => Err(bad),
        }
    }
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(pairs: [(&str, Option<CValue>); N]) -> CValue {
    CValue::Obj(pairs.into_iter().filter_map(|(k, v)| Some((k.to_owned(), v?))).collect())
}

fn texts(v: &[String]) -> CValue {
    CValue::Arr(v.iter().map(|s| text(s)).collect())
}

fn bound_value(r: &BindResult) -> CValue {
    let rows = r.bindings.iter().map(|b| {
        obj([
            ("binding", Some(text(&b.binding))),
            ("characteristic", b.characteristic.as_deref().map(text)),
            ("plan", b.plan.as_deref().map(text)),
        ])
    });
    obj([
        ("bindings", Some(CValue::Arr(rows.collect()))),
        ("marked_results", Some(texts(&r.marked_results))),
        ("proposal", Some(CValue::Bool(r.proposal))),
        ("rule", Some(text(&r.rule))),
    ])
}

/// Runs `command` with the parameter object the bus validated. Keys the schema does not declare
/// are `bad_params`.
pub fn dispatch(ctx: &mut DecCtx<'_>, command: &str, params: &CValue) -> Result<CValue, DecError> {
    match command {
        EVALUATE_RULE => {
            let a = Args::of(params, &["result", "risk", "rule"])?;
            let params = EvaluateParams { result: a.req("result")?, rule: a.opt("rule")?, risk: a.flag("risk")? };
            evaluate_rule(ctx, params).map(|d| d.to_value())
        }
        EXPLAIN_DECISION => {
            let a = Args::of(params, &["result"])?;
            explain_decision(ctx, ExplainParams { result: a.req("result")? }).map(|d| d.to_value())
        }
        LIST_RULE => {
            let a = Args::of(params, &["kind"])?;
            let list = list_rule(ctx, ListParams { kind: a.opt("kind")? })?;
            let rows = list.rules.iter().map(|r| {
                obj([
                    ("customer", Some(CValue::Bool(r.customer))),
                    ("interpretation", Some(text(&r.interpretation))),
                    ("rule", Some(text(&r.rule))),
                    ("standard", r.standard.as_deref().map(text)),
                    ("terms", Some(texts(&r.terms))),
                ])
            });
            Ok(obj([("rules", Some(CValue::Arr(rows.collect())))]))
        }
        BIND_RULE => {
            let a = Args::of(params, &["chars", "plan", "plan_default", "rule"])?;
            let params = BindParams {
                chars: a.chars()?,
                plan_default: a.flag("plan_default")?,
                plan: a.opt("plan")?,
                rule: a.req("rule")?,
            };
            bind_rule(ctx, params).map(|r| bound_value(&r))
        }
        CHANGE_RULE => {
            let a = Args::of(params, &["chars", "plan", "plan_default", "reason", "rule"])?;
            let params = ChangeParams {
                chars: a.chars()?,
                plan_default: a.flag("plan_default")?,
                plan: a.opt("plan")?,
                rule: a.req("rule")?,
                reason: a.opt("reason")?,
            };
            change_rule(ctx, params).map(|r| bound_value(&r))
        }
        ADOPT_RULE => {
            let a = Args::of(params, &["binding"])?;
            let r = adopt_rule(ctx, AdoptParams { binding: a.req("binding")? })?;
            Ok(obj([
                ("adopted_by", Some(text(&r.adopted_by))),
                ("adopted_by_kind", Some(text(&r.adopted_by_kind))),
                ("binding", Some(text(&r.binding))),
                ("rule", Some(text(&r.rule))),
            ]))
        }
        SET_DEFAULT_RULE => {
            let a = Args::of(params, &["reason", "rule"])?;
            let r = set_default_rule(ctx, SetDefaultParams { rule: a.req("rule")?, reason: a.opt("reason")? })?;
            Ok(obj([
                ("marked_results", Some(texts(&r.marked_results))),
                ("previous", r.previous.as_deref().map(text)),
                ("rule", Some(text(&r.rule))),
            ]))
        }
        _ => Err(DecError::BadParams { detail: "unknown command" }),
    }
}
