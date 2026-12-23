//! The two commands, their parameters and the one entry that runs a call.

use super::event::check_map;
use super::event::{
    foreign, mixes, name_of, output_index, used_twice, BindingEvent, Bound, ModelBindings, Path, MAX_EVENT_BYTES,
};
use super::BindError;
use crate::model_store::command::branch_allowed;
use crate::model_store::{read_back, AuthorKind, ModelBlobs, ModelSelector, ModelStore, StoredModel};
use crate::results::{Characteristic, Quantity, Results, MAX_ID_BYTES};
use fid_bus::principal::Principal;
use fid_canon::CValue;
use fid_kunc::dist::UnitCode;
use fid_kunc::model::UncertaintyModel;
use fid_registry::{fid_command, fid_commands, CommandDef, FidSchema};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// `unc.bind_model@1`.
pub const BIND_MODEL: &str = "unc.bind_model@1";
/// `unc.adopt_model@1`.
pub const ADOPT_MODEL: &str = "unc.adopt_model@1";
/// Most characteristics one call binds.
pub const MAX_CHARS: usize = 10_000;
/// Most entries of a map.
pub const MAX_MAP: usize = 10_000;
const MAX_REF_BYTES: usize = 256;

/// Where an event is committed. `Err` means that nothing was.
pub trait ModelBindJournal {
    /// Commits one event on the branch it names.
    fn commit(&mut self, event: &BindingEvent) -> Result<(), String>;
}

/// What the commands get.
pub struct BindCtx<'a> {
    /// The bus-derived principal of the call.
    pub principal: &'a Principal,
    /// The branch the bus routed the call to.
    pub branch: &'a str,
    /// The characteristics of the project.
    pub results: &'a dyn Results,
    /// The models of that branch, each validated when it was stored.
    pub models: &'a ModelStore,
    /// Their bytes.
    pub blobs: &'a dyn ModelBlobs,
    /// The bindings and adoptions of that branch.
    pub bindings: &'a mut ModelBindings,
    /// Draws a binding ID.
    pub new_id: &'a mut dyn FnMut() -> Result<String, String>,
    /// The journal seam.
    pub journal: &'a mut dyn ModelBindJournal,
}

/// Parameters of `unc.bind_model@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct BindParams {
    #[fid(description = "The stored model: um:<name>@<semver>, optionally followed by #sha256:<hex> (the expected digest).", min_length = 1, max_length = MAX_REF_BYTES)]
    pub model: String,
    #[fid(description = "The characteristics.", min_items = 1, max_items = MAX_CHARS)]
    pub chars: Vec<String>,
    #[fid(
        description = "One <input>:<path> for each input of the model. The path is value (the value of the result that is evaluated), <characteristic>.value (that of another characteristic) or model (the input stays as the model has it).",
        min_items = 1,
        max_items = MAX_MAP
    )]
    pub map: Vec<String>,
    #[fid(
        description = "For an agent or a script: true answers for it at once, so that results under it can be released. Without it, it is a proposal. Anybody may answer, and the record names who did. A person always does."
    )]
    pub adopt: Option<bool>,
}

/// Parameters of `unc.adopt_model@1`.
#[derive(FidSchema, Debug, Clone, Default, PartialEq, Eq)]
pub struct AdoptParams {
    #[fid(description = "Exactly the model to adopt: um:<name>@<semver>#sha256:<hex>.", min_length = 1, max_length = MAX_REF_BYTES)]
    pub model: String,
}

/// One binding of a result.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct BindRow {
    #[fid(description = "The ID of the binding.")]
    pub binding: String,
    #[fid(description = "The characteristic.")]
    pub characteristic: String,
    #[fid(description = "The ID of the binding it takes the place of.")]
    pub replaces: Option<String>,
}

/// Result of `unc.bind_model@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct BindResult {
    #[fid(description = "The new bindings.")]
    pub bindings: Vec<BindRow>,
    #[fid(description = "The model, um:<name>@<semver>.")]
    pub model: String,
    #[fid(description = "SHA-256 of the model.", pattern = Digest::PATTERN)]
    pub model_digest: String,
    #[fid(
        description = "False while nobody has adopted a model that an agent or a script made (unc.adopt_model@1): results under it cannot be released."
    )]
    pub model_releasable: bool,
    #[fid(
        description = "True when an agent or a script made the binding without adopt: nobody has answered for how the inputs are connected, and results under it cannot be released. Bind the same with adopt to answer for it."
    )]
    pub proposal: bool,
    #[fid(description = "The kernel manifest the model was validated against when it was stored. A newer kernel may refuse the model.", pattern = Digest::PATTERN)]
    pub kernel_manifest_digest: String,
    #[fid(
        description = "True, and otherwise missing, when the model was validated by a version that has not been released. A released version checks it again before it uses it."
    )]
    pub kernel_unreleased: Option<bool>,
    #[fid(
        description = "The characteristics whose quantity the project does not say, or says in two ways. Nobody has checked that the units of the model fit them."
    )]
    pub units_unchecked: Vec<String>,
}

/// Result of `unc.adopt_model@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct AdoptResult {
    #[fid(description = "The adopted model, um:<name>@<semver>.")]
    pub model: String,
    #[fid(description = "SHA-256 of the model.", pattern = Digest::PATTERN)]
    pub model_digest: String,
    #[fid(description = "Who adopted it.")]
    pub adopted_by: String,
    #[fid(description = "What they are: human, agent or script.")]
    pub adopted_by_kind: String,
}

fn authorise(principal: &Principal, def: &CommandDef) -> Result<(), BindError> {
    fid_bus::policy::class::authorise_class(principal, def).map_err(|e| BindError::PolicyRefused { reason: e.reason() })
}

fn author(ctx: &BindCtx<'_>) -> Result<AuthorKind, BindError> {
    let kind = AuthorKind::of(ctx.principal.kind()).ok_or(BindError::PolicyRefused { reason: "author_kind" })?;
    branch_allowed(kind, ctx.branch)?;
    Ok(kind)
}

fn commit(ctx: &mut BindCtx<'_>, event: &BindingEvent) -> Result<(), BindError> {
    // An event over the limit of the reader could never be read again.
    let bytes = event.to_canonical_bytes()?;
    if bytes.len() > MAX_EVENT_BYTES {
        return Err(BindError::BadParams { detail: "the binding is too large for one event" });
    }
    // Nor could one with an ID that is too long once its plan is in front of it.
    if BindingEvent::from_canonical_bytes(&bytes).as_ref() != Ok(event) {
        return Err(BindError::BadParams { detail: "the binding cannot be read back: an ID is too long" });
    }
    let mut after = ctx.bindings.clone();
    after.restore(event, ctx.models, ctx.blobs)?;
    ctx.journal.commit(event).map_err(BindError::Journal)?;
    *ctx.bindings = after;
    Ok(())
}

fn lookup<'a>(ctx: &BindCtx<'a>, reference: &str) -> Result<&'a StoredModel, BindError> {
    if reference.is_empty() || reference.len() > MAX_REF_BYTES {
        return Err(BindError::BadParams { detail: "model must be 1 to 256 bytes" });
    }
    Ok(ctx.models.lookup(&ModelSelector::parse(reference)?)?)
}

fn read_map(entries: &[String]) -> Result<BTreeMap<String, Path>, BindError> {
    if entries.is_empty() || entries.len() > MAX_MAP {
        return Err(BindError::BadParams { detail: "map must have 1 to 10000 entries" });
    }
    let mut map = BTreeMap::new();
    for entry in entries {
        // A characteristic may have a colon in its ID, an input of a model does not.
        let parts = entry.split_once(':').and_then(|(input, path)| Some((input, Path::parse(path)?)));
        let (input, path) = parts.ok_or(BindError::BadParams {
            detail: "a map entry is <input>:value, <input>:<characteristic>.value or <input>:model",
        })?;
        if map.insert(input.to_owned(), path).is_some() {
            return Err(BindError::BadParams { detail: "an input is mapped twice" });
        }
    }
    Ok(map)
}

fn unit_of(q: Quantity) -> UnitCode {
    match q {
        Quantity::Length => UnitCode::Metre,
        Quantity::Angle => UnitCode::Radian,
        Quantity::Ratio => UnitCode::One,
    }
}

/// Whether the units of model and project agree, where the project says one.
fn check_units(
    model: &UncertaintyModel,
    map: &BTreeMap<String, Path>,
    own: &[Characteristic],
    others: &BTreeMap<String, Characteristic>,
) -> Result<(), BindError> {
    let differs = |c: &Characteristic, unit: UnitCode| c.quantity.is_some_and(|q| unit_of(q) != unit);
    for input in model.inputs() {
        // No result of a characteristic is a temperature or an expansion coefficient.
        let possible = matches!(input.unit, UnitCode::Metre | UnitCode::Radian | UnitCode::One);
        if !possible && !matches!(map.get(&input.id), Some(Path::Model)) {
            return Err(BindError::QuantityMismatch { node: input.id.clone() });
        }
        let wrong = match map.get(&input.id) {
            Some(Path::Own) => own.iter().any(|c| differs(c, input.unit)),
            Some(Path::Of(id)) => others.get(id).is_some_and(|c| differs(c, input.unit)),
            Some(Path::Model) | None => false,
        };
        if wrong {
            return Err(BindError::QuantityMismatch { node: input.id.clone() });
        }
    }
    for c in own {
        let at = output_index(model, &c.id)?;
        let output = model.outputs().get(at).ok_or(BindError::Internal("output"))?;
        if differs(c, output.unit) {
            return Err(BindError::QuantityMismatch { node: output.id.clone() });
        }
    }
    Ok(())
}

#[fid_command(
    id = "unc.bind_model",
    major = 1,
    title = "Bind uncertainty model",
    description = "Says which stored Uncertainty Model evaluates the uncertainty of characteristics, and where each of its inputs gets its value. Every input has to be mapped, also one that stays as the model has it. A later binding holds for results computed after it; existing results keep the model they name. Under a model that an agent or a script made, results cannot be released until unc.adopt_model@1 adopts it.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [BIND_MODEL],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn bind_model(ctx: &mut BindCtx<'_>, params: BindParams) -> Result<BindResult, BindError> {
    authorise(ctx.principal, &__fid_command_bind_model().def)?;
    let author_kind = author(ctx)?;
    let stored = lookup(ctx, &params.model)?;
    let model = read_back(stored, ctx.blobs)?;
    if params.chars.is_empty() || params.chars.len() > MAX_CHARS {
        return Err(BindError::BadParams { detail: "chars must have 1 to 10000 entries" });
    }
    let mut map = read_map(&params.map)?;
    check_map(&model.inputs().iter().map(|i| i.id.clone()).collect(), &map)?;
    // In the order of the project-wide IDs, so the event does not depend on that of the call.
    let mut own = params.chars.iter().map(|id| ctx.results.characteristic(id)).collect::<Result<Vec<_>, _>>()?;
    own.sort_by(|a, b| a.id.cmp(&b.id));
    let chars: BTreeSet<&String> = own.iter().map(|c| &c.id).collect();
    if chars.len() != own.len() {
        return Err(BindError::BadParams { detail: "a characteristic is named twice" });
    }
    let mut others = BTreeMap::new();
    for path in map.values_mut() {
        if let Path::Of(id) = path {
            let of = ctx.results.characteristic(id)?;
            id.clone_from(&of.id);
            others.insert(of.id.clone(), of);
        }
    }
    if foreign(&map, &chars) {
        return Err(BindError::BadParams { detail: "an input would take its value from another plan" });
    }
    if mixes(&map, &chars) {
        return Err(BindError::BadParams { detail: "with several characteristics, value means that of each" });
    }
    check_units(&model, &map, &own, &others)?;
    if let Some(input) = used_twice(&map, &chars) {
        return Err(BindError::ValueUsedTwice { input });
    }
    let moved = |i: &&fid_kunc::model::InputNode| map.get(&i.id).is_some_and(|p| *p != Path::Model);
    if let Some(input) = model.inputs().iter().filter(moved).find(|i| i.distribution.ends_at_zero()) {
        return Err(BindError::OneSidedMapped { input: input.id.clone() });
    }
    let unknown = own.iter().chain(others.values()).filter(|c| c.quantity.is_none()).map(|c| c.id.clone());
    let units_unchecked: BTreeSet<String> = unknown.collect();
    let adopted = params.adopt.unwrap_or(false) && author_kind != AuthorKind::Human;
    let answers = adopted || author_kind == AuthorKind::Human;
    // The same again is a change when somebody answers for it now and nobody did before.
    let same = |b: &Bound| b.model == stored.model_ref && *b.map == map && !(answers && b.is_proposal());
    if own.iter().all(|c| ctx.bindings.get(&c.id).is_some_and(same)) {
        return Err(BindError::BindingUnchanged);
    }
    let before: BTreeMap<String, String> =
        own.iter().filter_map(|c| Some((c.id.clone(), ctx.bindings.get(&c.id)?.id.clone()))).collect();
    let mut bindings = Vec::with_capacity(own.len());
    for c in own {
        bindings.push((c.id, (ctx.new_id)().map_err(BindError::Journal)?));
    }
    let event = BindingEvent::Bind {
        bindings,
        model: stored.model_ref.clone(),
        map,
        author_kind,
        adopted,
        by: ctx.principal.id().as_str().to_owned(),
        branch: ctx.branch.to_owned(),
    };
    commit(ctx, &event)?;
    let BindingEvent::Bind { bindings, model, .. } = event else { return Err(BindError::Internal("not a binding")) };
    Ok(BindResult {
        bindings: bindings
            .into_iter()
            .map(|(c, binding)| BindRow { binding, replaces: before.get(&c).cloned(), characteristic: c })
            .collect(),
        model: name_of(&model),
        model_digest: model.digest.as_str().to_owned(),
        model_releasable: ctx.bindings.releasable(ctx.models, &model.digest),
        proposal: !answers,
        kernel_manifest_digest: stored.kernel_manifest_digest.as_str().to_owned(),
        kernel_unreleased: stored.kernel_unreleased.then_some(true),
        units_unchecked: units_unchecked.into_iter().collect(),
    })
}

#[fid_command(
    id = "unc.adopt_model",
    major = 1,
    title = "Adopt uncertainty model",
    description = "Answers for exactly one version of an Uncertainty Model that an agent or a script made, named with its digest. Results under it can be released from then on. A person, an agent or a script may adopt, and the record names who did.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [ADOPT_MODEL],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-22"),
    web = Available,
)]
pub fn adopt_model(ctx: &mut BindCtx<'_>, params: AdoptParams) -> Result<AdoptResult, BindError> {
    authorise(ctx.principal, &__fid_command_adopt_model().def)?;
    let author_kind = author(ctx)?;
    // Whoever adopts has read it, so the reference has to say which bytes those were.
    if !params.model.contains('#') {
        return Err(BindError::BadParams { detail: "adoption needs the digest: um:<name>@<semver>#sha256:<hex>" });
    }
    let stored = lookup(ctx, &params.model)?;
    read_back(stored, ctx.blobs)?;
    let event = BindingEvent::Adopt {
        model: stored.model_ref.clone(),
        author_kind,
        by: ctx.principal.id().as_str().to_owned(),
        branch: ctx.branch.to_owned(),
    };
    commit(ctx, &event)?;
    let BindingEvent::Adopt { model, author_kind, by, .. } = event else {
        return Err(BindError::Internal("not an adoption"));
    };
    Ok(AdoptResult {
        model: name_of(&model),
        model_digest: model.digest.as_str().to_owned(),
        adopted_by: by,
        adopted_by_kind: author_kind.as_str().to_owned(),
    })
}

fid_commands![bind_model, adopt_model];

/// The command definitions, for the registry build.
pub fn command_defs() -> Vec<CommandDef> {
    declarations().into_iter().map(|d| d.def).collect()
}

/// Runs `command` with the parameter object the bus validated. Keys the schema does not declare
/// are `bad_params`.
pub fn dispatch(ctx: &mut BindCtx<'_>, command: &str, params: &CValue) -> Result<CValue, BindError> {
    let CValue::Obj(o) = params else { return Err(BindError::BadParams { detail: "params is not an object" }) };
    let known = |keys: &[&str]| match o.keys().all(|k| keys.contains(&k.as_str())) {
        true => Ok(()),
        false => Err(BindError::BadParams { detail: "unknown parameter" }),
    };
    let string = |k: &str| match o.get(k) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(BindError::BadParams { detail: "missing or mistyped parameter" }),
    };
    let list = |k: &str| {
        let bad = BindError::BadParams { detail: "missing or mistyped list" };
        let Some(CValue::Arr(items)) = o.get(k) else { return Err(bad) };
        let one = |v: &CValue| match v {
            CValue::Str(s) if s.len() <= 2 * MAX_ID_BYTES => Ok(s.clone()),
            _ => Err(bad.clone()),
        };
        items.iter().map(one).collect::<Result<Vec<_>, _>>()
    };
    let text = |s: &str| CValue::Str(s.to_owned());
    match command {
        BIND_MODEL => {
            known(&["adopt", "chars", "map", "model"])?;
            let adopt = match o.get("adopt") {
                None => None,
                Some(CValue::Bool(b)) => Some(*b),
                Some(_) => return Err(BindError::BadParams { detail: "adopt is true or false" }),
            };
            let r = bind_model(
                ctx,
                BindParams { model: string("model")?, chars: list("chars")?, map: list("map")?, adopt },
            )?;
            let rows = r.bindings.iter().map(|b| {
                let row = [("binding", &b.binding), ("characteristic", &b.characteristic)];
                let row = row.into_iter().chain(b.replaces.iter().map(|r| ("replaces", r)));
                CValue::Obj(row.map(|(k, v)| (k.to_owned(), text(v))).collect())
            });
            let mut out = BTreeMap::from([
                ("bindings".to_owned(), CValue::Arr(rows.collect())),
                ("kernel_manifest_digest".to_owned(), text(&r.kernel_manifest_digest)),
                ("proposal".to_owned(), CValue::Bool(r.proposal)),
                ("units_unchecked".to_owned(), CValue::Arr(r.units_unchecked.iter().map(|c| text(c)).collect())),
                ("model".to_owned(), text(&r.model)),
                ("model_digest".to_owned(), text(&r.model_digest)),
                ("model_releasable".to_owned(), CValue::Bool(r.model_releasable)),
            ]);
            out.extend(r.kernel_unreleased.map(|u| ("kernel_unreleased".to_owned(), CValue::Bool(u))));
            Ok(CValue::Obj(out))
        }
        ADOPT_MODEL => {
            known(&["model"])?;
            let r = adopt_model(ctx, AdoptParams { model: string("model")? })?;
            let row = [
                ("adopted_by", &r.adopted_by),
                ("adopted_by_kind", &r.adopted_by_kind),
                ("model", &r.model),
                ("model_digest", &r.model_digest),
            ];
            Ok(CValue::Obj(row.map(|(k, v)| (k.to_owned(), text(v))).into()))
        }
        _ => Err(BindError::BadParams { detail: "unknown command" }),
    }
}
