//! The three commands, their parameters and the one entry that runs a call.

use super::declare::{statement, Authored, Declarations, DeclareEvent};
use super::explain::{explain, Explanation, DEFAULT_TOP, MAX_TOP};
use super::UecError;
use crate::model_store::AuthorKind;
use crate::results::{Results, MAX_ID_BYTES};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_kunc::UncertaintyStatement;
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema, QuantityCatalogue};
use fid_types::Digest;
use std::collections::BTreeMap;

/// `unc.declare_uncertainty@1`.
pub const DECLARE_UNCERTAINTY: &str = "unc.declare_uncertainty@1";
/// `unc.show_statement@1`.
pub const SHOW_STATEMENT: &str = "unc.show_statement@1";
/// `unc.explain_result@1`.
pub const EXPLAIN_RESULT: &str = "unc.explain_result@1";

const MAX_NUMBER_BYTES: usize = 64;
const DEFAULT_K: &str = "2";

/// Where a declaration is committed. `Err` means that nothing was.
pub trait DeclareJournal {
    /// Commits one event on the branch it names.
    fn commit(&mut self, event: &DeclareEvent) -> Result<(), String>;
}

/// What the commands get.
pub struct UecCtx<'a> {
    /// The bus-derived principal of the call.
    pub principal: &'a Principal,
    /// The branch the bus routed the call to.
    pub branch: &'a str,
    /// The characteristics and results of the project.
    pub results: &'a dyn Results,
    /// The unit catalogue of the manifest in force.
    pub catalogue: &'a dyn QuantityCatalogue,
    /// The declarations of that branch.
    pub declarations: &'a mut Declarations,
    /// The journal seam.
    pub journal: &'a mut dyn DeclareJournal,
}

/// Parameters of `unc.declare_uncertainty@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclareParams {
    #[fid(description = "The characteristic.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub char: String,
    #[fid(rename = "U", description = "The expanded uncertainty, a decimal above zero.", min_length = 1, max_length = MAX_NUMBER_BYTES)]
    pub u: String,
    #[fid(description = "The coverage factor of U, a decimal above zero. Without it, 2, and the declaration says that nobody gave it.", min_length = 1, max_length = MAX_NUMBER_BYTES)]
    pub k: Option<String>,
    #[fid(description = "The unit of U, for example mm or um.", min_length = 1, max_length = 32)]
    pub unit: String,
    #[fid(
        description = "Where the value comes from, for example a certificate number. Kept as text and never interpreted; at most 2000 characters.",
        max_length = 8000,
        untrusted = true
    )]
    pub source: String,
    #[fid(description = "The coverage probability the source gives, between 0 and 1.", min_length = 1, max_length = MAX_NUMBER_BYTES)]
    pub coverage_p: Option<String>,
    #[fid(
        description = "For an agent or a script: true answers for it at once, so that results under it can be released. Without it, it is a proposal. Anybody may answer, and the record names who did. A person always does."
    )]
    pub adopt: Option<bool>,
}

/// Result of `unc.declare_uncertainty@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct DeclareResult {
    #[fid(description = "The characteristic.")]
    pub characteristic: String,
    #[fid(description = "The evidence class, UEC-1.")]
    pub class: String,
    #[fid(description = "SHA-256 of the statement.", pattern = Digest::PATTERN)]
    pub statement_digest: String,
    #[fid(description = "SHA-256 of the statement it replaces.", pattern = Digest::PATTERN)]
    pub supersedes: Option<String>,
    #[fid(description = "True when an agent or a script declared it.")]
    pub proposal: bool,
    #[fid(
        description = "Who answered for the proposal at once (adopt). While it is missing for a proposal, results under it cannot be released: declare the same with adopt."
    )]
    pub adopted_by: Option<String>,
    #[fid(
        description = "False for a proposal when somebody answers for another uncertainty of the characteristic. That one stays, and this one is shown beside it."
    )]
    pub in_force: bool,
}

const RESULT_DOC: &str = "The ID of the result, or of a characteristic that has exactly one result.";

/// Parameters of `unc.show_statement@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowParams {
    #[fid(description = "The ID of the result, or of a characteristic that has exactly one result. Either this or digest.", min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: Option<String>,
    #[fid(description = "The digest of a statement, as a decision names it. It is found also if a later one took its place.", pattern = Digest::PATTERN)]
    pub digest: Option<String>,
}

/// Parameters of `unc.explain_result@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct ExplainParams {
    #[fid(description = RESULT_DOC, min_length = 1, max_length = MAX_ID_BYTES)]
    pub result: String,
    #[fid(description = "How many contributors to show, 1 to 100. Without it, 5.")]
    pub top: Option<u32>,
}

/// The canonical JSON of a stored statement (`uncertainty_statement@1`).
#[derive(Debug, Clone, PartialEq)]
pub struct StatementDocument(pub UncertaintyStatement);

impl FidSchema for StatementDocument {
    fn schema() -> CValue {
        let text = |s: &str| CValue::Str(s.to_owned());
        CValue::Obj(BTreeMap::from([
            ("description".to_owned(), text("The stored statement, uncertainty_statement@1.")),
            ("type".to_owned(), text("object")),
        ]))
    }
}

fn authorise(principal: &Principal, def: &CommandDef) -> Result<(), UecError> {
    fid_bus::policy::class::authorise_class(principal, def).map_err(|e| UecError::PolicyRefused { reason: e.reason() })
}

#[fid_command(
    id = "unc.declare_uncertainty",
    major = 1,
    title = "Declare uncertainty",
    description = "States an expanded uncertainty for a characteristic, with its coverage factor and where it comes from. Its results without an evaluated uncertainty then carry a UEC-1 statement with method DECLARED, which stays marked as claimed. An earlier declaration is superseded, not removed. What an agent or a script declares is a proposal, unless it is declared with adopt.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [DECLARE_UNCERTAINTY],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn declare_uncertainty(ctx: &mut UecCtx<'_>, params: DeclareParams) -> Result<DeclareResult, UecError> {
    authorise(ctx.principal, &__fid_command_declare_uncertainty().def)?;
    let kind = AuthorKind::of(ctx.principal.kind()).ok_or(UecError::PolicyRefused { reason: "author_kind" })?;
    crate::model_store::command::branch_allowed(kind, ctx.branch).map_err(|e| match e {
        crate::model_store::StoreError::PolicyRefused { reason } => UecError::PolicyRefused { reason },
        _ => UecError::Internal("branch rule"),
    })?;
    let adopt = params.adopt.unwrap_or(false);
    let characteristic = ctx.results.characteristic(&params.char)?;
    let by = ctx.principal.id().as_str().to_owned();
    let authored = Authored {
        characteristic: characteristic.id,
        u: params.u,
        k_assumed: params.k.is_none(),
        k: params.k.unwrap_or_else(|| DEFAULT_K.to_owned()),
        unit: params.unit,
        coverage_p: params.coverage_p,
        source: params.source,
    };
    let in_force = ctx.declarations.replaces(&authored.characteristic, kind != AuthorKind::Human && !adopt);
    let before = ctx.declarations.get(&authored.characteristic).filter(|_| in_force);
    let supersedes = before.map(|d| d.statement.digest());
    let statement = statement(&authored, characteristic.quantity, ctx.catalogue, &by, (kind, adopt), supersedes)?;
    let event = DeclareEvent { authored, statement, author_kind: kind, by, branch: ctx.branch.to_owned() };
    event.to_canonical_bytes()?;
    ctx.journal.commit(&event).map_err(UecError::Journal)?;
    ctx.declarations.restore(&event)?;
    Ok(DeclareResult {
        characteristic: event.characteristic().to_owned(),
        class: event.statement.class().wire().to_owned(),
        statement_digest: event.statement.digest().as_str().to_owned(),
        supersedes: supersedes.map(|d| d.as_str().to_owned()),
        proposal: event.statement.provenance().proposal,
        adopted_by: event.statement.provenance().adopted_by.clone(),
        in_force,
    })
}

#[fid_command(
    id = "unc.show_statement",
    major = 1,
    title = "Show uncertainty statement",
    description = "Returns the uncertainty statement of a result, or the one with a digest, as it is stored: class, method, numbers, model, sources and who answers for it. A result without one gives a UEC-0 statement with the reason and no number.",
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
pub fn show_statement(ctx: &mut UecCtx<'_>, params: ShowParams) -> Result<StatementDocument, UecError> {
    authorise(ctx.principal, &__fid_command_show_statement().def)?;
    let statement = match (params.result, params.digest) {
        (Some(result), None) => ctx.declarations.statement_of(&ctx.results.result(&result)?)?,
        (None, Some(digest)) => {
            let digest = Digest::parse(&digest).map_err(|_| UecError::BadParams { detail: "digest" })?;
            let declared = ctx.declarations.by_digest(&digest)?;
            let found = declared.map_or_else(|| ctx.results.stored_statement(&digest), |s| Ok(Some(s)))?;
            found.ok_or(UecError::StatementNotFound)?
        }
        _ => return Err(UecError::BadParams { detail: "either result or digest" }),
    };
    Ok(StatementDocument(statement))
}

#[fid_command(
    id = "unc.explain_result",
    major = 1,
    title = "Explain uncertainty",
    description = "Says what the uncertainty of a result rests on: its evidence class, the method, the coverage, the model and the largest contributors. For a result that is not evaluated it gives the reason and the commands that fix it, and no number.",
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
pub fn explain_result(ctx: &mut UecCtx<'_>, params: ExplainParams) -> Result<Explanation, UecError> {
    authorise(ctx.principal, &__fid_command_explain_result().def)?;
    let result = ctx.results.result(&params.result)?;
    let in_force = ctx.declarations.in_force(&result)?;
    explain(&result.id, &in_force, params.top.unwrap_or(DEFAULT_TOP))
}

fid_commands![declare_uncertainty, show_statement, explain_result];

/// The command definitions, for the registry build.
pub fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

/// Runs `command` with the parameter object the bus validated. Keys the schema does not declare
/// are `bad_params`.
pub fn dispatch(ctx: &mut UecCtx<'_>, command: &str, params: &CValue) -> Result<CValue, UecError> {
    let CValue::Obj(o) = params else { return Err(UecError::BadParams { detail: "params is not an object" }) };
    let known = |keys: &[&str]| {
        let unknown = o.keys().any(|k| !keys.contains(&k.as_str()));
        if unknown {
            Err(UecError::BadParams { detail: "unknown parameter" })
        } else {
            Ok(())
        }
    };
    let opt = |k: &str| match o.get(k) {
        None => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(UecError::BadParams { detail: "parameter is not a string" }),
    };
    let req = |k: &str| opt(k)?.ok_or(UecError::BadParams { detail: "missing parameter" });
    match command {
        DECLARE_UNCERTAINTY => {
            known(&["U", "adopt", "char", "coverage_p", "k", "source", "unit"])?;
            let r = declare_uncertainty(
                ctx,
                DeclareParams {
                    char: req("char")?,
                    u: req("U")?,
                    k: opt("k")?,
                    unit: req("unit")?,
                    source: req("source")?,
                    coverage_p: opt("coverage_p")?,
                    adopt: match o.get("adopt") {
                        None => None,
                        Some(CValue::Bool(b)) => Some(*b),
                        Some(_) => return Err(UecError::BadParams { detail: "adopt is not true or false" }),
                    },
                },
            )?;
            let text = |s: String| CValue::Str(s);
            let mut out = BTreeMap::from([
                ("characteristic".to_owned(), text(r.characteristic)),
                ("class".to_owned(), text(r.class)),
                ("proposal".to_owned(), CValue::Bool(r.proposal)),
                ("in_force".to_owned(), CValue::Bool(r.in_force)),
                ("statement_digest".to_owned(), text(r.statement_digest)),
            ]);
            if let Some(s) = r.supersedes {
                out.insert("supersedes".to_owned(), text(s));
            }
            out.extend(r.adopted_by.map(|by| ("adopted_by".to_owned(), text(by))));
            Ok(CValue::Obj(out))
        }
        SHOW_STATEMENT => {
            known(&["digest", "result"])?;
            let doc = show_statement(ctx, ShowParams { result: opt("result")?, digest: opt("digest")? })?;
            fid_canon::parse(doc.0.canonical_json()).map_err(|_| UecError::Internal("statement JSON"))
        }
        EXPLAIN_RESULT => {
            known(&["result", "top"])?;
            let top = match o.get("top") {
                None => None,
                Some(CValue::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(MAX_TOP) + 1.0).contains(n) => {
                    Some(*n as u32)
                }
                Some(CValue::U64(n)) => Some(u32::try_from(*n).unwrap_or(u32::MAX)),
                Some(_) => return Err(UecError::TopOutOfRange),
            };
            explain_result(ctx, ExplainParams { result: req("result")?, top }).map(|e| e.to_value())
        }
        _ => Err(UecError::BadParams { detail: "unknown command" }),
    }
}
