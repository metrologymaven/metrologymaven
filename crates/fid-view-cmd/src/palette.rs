//! Live `CORE.REG.DEF.PRED` FPL precondition evaluator adapter for `VIZ.SHELL.PALETTE.SEARCH`.
//!
//! Lives in non-surface `viewer`-layer `fid-view-cmd` so `[surfaces]` `fid-shell` never links
//! `[core]` crate `fid-registry` (`lint-allowlist.toml`, `cargo xtask lint-crate-graph`), while
//! guaranteeing 100% single-source-of-truth FPL semantics via [`fid_registry::pred`].

use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, StateView};
use fid_bus::unit::{normalise_value, Normalised};
use fid_bus::validate::schema::{Compiled, Hooks, RefLookup};
use fid_bus::validate::{JsonPointer, Token};
use fid_canon::{parse_with_limits, CValue};
use fid_registry::manifest::check_manifest;
use fid_registry::pred::{
    compile_command, evaluate, ContextTypes, Expr, ExprKind, FieldPath, ParamSchema, PredContext, PredError, Predicate,
    Type, Value, Verdict,
};
use fid_registry::{Catalogue, CommandDef, QuantityCatalogue};
use fid_shell::palette::{
    FormPreconditionEvaluator, PaletteCommandDef, PreconditionError, PreconditionEvaluator, PreconditionFailure,
    QuantityCatalog, QuantityKindSpec, QuantityUnitSpec, UnitFactor, MAX_MANIFEST_BYTES, MAX_MANIFEST_COMMANDS,
    MAX_MANIFEST_DEPTH,
};
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Converts any live [`fid_registry::QuantityCatalogue`] (such as `Catalogue::geo_frame()` or
/// `fid_registry_build::workspace_catalogue()`) into a core-free [`fid_shell::palette::QuantityCatalog`],
/// verifying exact SHA-256 canonical digest parity.
pub fn quantity_catalog_from_registry(catalogue: &dyn QuantityCatalogue) -> Result<QuantityCatalog, String> {
    let mut out = QuantityCatalog::geo_frame();
    for kind_name in catalogue.kind_names() {
        let Some(info) = catalogue.kind(kind_name) else {
            return Err(format!("quantity catalogue missing declared kind {kind_name:?}"));
        };
        let mut units = Vec::with_capacity(info.units.len());
        for u in &info.units {
            let factor = UnitFactor::new(u.factor.ratio.num(), u.factor.ratio.den(), u.factor.times_pi)
                .map_err(|e| format!("invalid factor for unit {:?}: {e}", u.symbol))?;
            units.push(QuantityUnitSpec { symbol: u.symbol.clone(), factor });
        }
        let spec = QuantityKindSpec { name: info.name.clone(), canonical_unit: info.canonical.clone(), units };
        out = out.with_kind(spec).map_err(|e| format!("failed to add quantity kind {kind_name:?}: {e}"))?;
    }
    if out.digest() != catalogue.digest() {
        return Err(format!(
            "QuantityCatalog digest mismatch: shell {} != registry {}",
            out.digest(),
            catalogue.digest()
        ));
    }
    Ok(out)
}

/// Default UI context schema for GUI command palette precondition compilation (`CORE.REG.DEF.PRED`).
pub fn palette_default_context_types() -> ContextTypes {
    ContextTypes::new()
        .with("selection.count", Type::Int)
        .with("selection.ids", Type::List(Box::new(Type::String)))
        .with("selection.entities", Type::List(Box::new(Type::EntityRef)))
        .with("selection.kinds", Type::List(Box::new(Type::String)))
        .with("selection.has_mesh", Type::Bool)
        .with("selection.has_cad", Type::Bool)
        .with("selection.has_points", Type::Bool)
        .with("doc.open", Type::Bool)
        .with("doc.read_only", Type::Bool)
        .with("doc.has_alignment", Type::Bool)
        .with("doc.has_features", Type::Bool)
        .with("stage.current", Type::String)
}

/// Deterministic `BTreeMap`-backed [`PredContext`] for GUI palette context roots.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MapPredContext {
    values: BTreeMap<String, Value>,
}

impl MapPredContext {
    /// Creates an empty context (every field lookup returns [`PredError::MissingField`]).
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts an arbitrary [`Value`] at dotted `path` (e.g. `"selection.count"`).
    pub fn insert(&mut self, path: impl Into<String>, value: Value) -> &mut Self {
        self.values.insert(path.into(), value);
        self
    }

    /// Builder helper inserting a [`Value`].
    pub fn with_value(mut self, path: impl Into<String>, value: Value) -> Self {
        self.insert(path, value);
        self
    }

    /// Builder helper inserting an integer value.
    pub fn with_int(self, path: impl Into<String>, value: i64) -> Self {
        self.with_value(path, Value::Int(value))
    }

    /// Builder helper inserting a boolean value.
    pub fn with_bool(self, path: impl Into<String>, value: bool) -> Self {
        self.with_value(path, Value::Bool(value))
    }

    /// Builder helper inserting a floating-point value.
    pub fn with_float(self, path: impl Into<String>, value: f64) -> Self {
        self.with_value(path, Value::Float(value))
    }

    /// Builder helper inserting a string value.
    pub fn with_str(self, path: impl Into<String>, value: impl Into<String>) -> Self {
        self.with_value(path, Value::Str(value.into()))
    }

    /// Builder helper inserting an entity reference value.
    pub fn with_ref(self, path: impl Into<String>, value: impl Into<String>) -> Self {
        self.with_value(path, Value::Ref(value.into()))
    }

    /// Builder helper inserting a list value.
    pub fn with_list(self, path: impl Into<String>, value: Vec<Value>) -> Self {
        self.with_value(path, Value::List(value))
    }

    /// Returns a sensible empty-selection open-document default context matching
    /// [`palette_default_context_types`].
    pub fn open_doc_empty_selection() -> Self {
        Self::new()
            .with_int("selection.count", 0)
            .with_list("selection.ids", Vec::new())
            .with_list("selection.entities", Vec::new())
            .with_list("selection.kinds", Vec::new())
            .with_bool("selection.has_mesh", false)
            .with_bool("selection.has_cad", false)
            .with_bool("selection.has_points", false)
            .with_bool("doc.open", true)
            .with_bool("doc.read_only", false)
            .with_bool("doc.has_alignment", false)
            .with_bool("doc.has_features", false)
            .with_str("stage.current", "inspect")
    }
}

impl PredContext for MapPredContext {
    fn get(&self, path: &FieldPath) -> Result<Value, PredError> {
        let key = path.to_string();
        self.values.get(&key).cloned().ok_or(PredError::MissingField { path: key })
    }
}

/// Browse-time evaluation plan for a compiled predicate on a `requires_form` command.
#[derive(Debug, Clone)]
enum BrowseTimePredicate {
    /// Predicate does not reference `params.*`; evaluate `full` directly.
    Full,
    /// Top-level `&&` predicate combining context-only and `params.*` conjuncts; evaluate all
    /// non-`params` conjuncts now under the original bound and `message_key`, deferring only
    /// `params.*` conjuncts to form/bus submission.
    Partial(Predicate),
    /// Entire predicate depends on `params.*` (or is a non-`&&` expression referencing `params.*`);
    /// defer evaluation to form/bus submission on `requires_form` commands.
    DeferAll,
}

#[derive(Debug, Clone)]
struct CompiledPalettePredicate {
    full: Predicate,
    browse_time: BrowseTimePredicate,
}

#[derive(Debug, Clone)]
struct CompiledCommandEntry {
    definition_digest: Option<Digest>,
    expected_preconditions: Vec<(String, u32, String)>,
    params_schema: CValue,
    compiled_schema: Result<Arc<Compiled>, String>,
    /// Compiled shadow schema with `x-ref` lowered to `x-selector` (`Some` iff `params_schema`
    /// declares any `x-ref`), enabling exact `fid-bus::Compiled::evaluate` literal extraction
    /// without a live [`StateView`].
    stateless_schema: Option<Arc<Compiled>>,
    param_types: ParamSchema,
    compiled: Result<Vec<CompiledPalettePredicate>, PreconditionError>,
}

/// Returns `true` iff `expr` references any field path rooted at `"params"`.
///
/// Iterative explicit-stack walk (zero unbounded recursion) with exhaustive matching across every
/// [`ExprKind`] variant so newly added AST variants cannot be missed silently.
pub fn expr_references_params(expr: &Expr) -> bool {
    let mut stack: Vec<&Expr> = vec![expr];
    while let Some(node) = stack.pop() {
        match &node.kind {
            ExprKind::Bool(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Var(_) => {}
            ExprKind::Path(fp) => {
                if fp.0.first().map(String::as_str) == Some("params") {
                    return true;
                }
            }
            ExprKind::List(items) | ExprKind::And(items) | ExprKind::Or(items) => {
                for item in items {
                    stack.push(item);
                }
            }
            ExprKind::Field(inner, _) | ExprKind::Not(inner) | ExprKind::Size(inner) | ExprKind::Has(inner) => {
                stack.push(inner);
            }
            ExprKind::Cmp(_, a, b) | ExprKind::In(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            ExprKind::Cond(c, t, e) => {
                stack.push(c);
                stack.push(t);
                stack.push(e);
            }
            ExprKind::Quant { list, body, .. } => {
                stack.push(list);
                stack.push(body);
            }
        }
    }
    false
}

/// Flattens nested top-level [`ExprKind::And`] chains into left-to-right conjuncts without recursion.
fn flatten_top_level_and(expr: &Expr) -> Vec<Expr> {
    let mut conjuncts = Vec::new();
    let mut stack: Vec<&Expr> = vec![expr];
    while let Some(node) = stack.pop() {
        match &node.kind {
            ExprKind::And(items) => {
                for item in items.iter().rev() {
                    stack.push(item);
                }
            }
            _ => conjuncts.push(node.clone()),
        }
    }
    conjuncts
}

/// Builds the browse-time evaluation plan for `predicate` when invoked on a `requires_form` command.
fn build_browse_time_plan(predicate: &Predicate) -> BrowseTimePredicate {
    if !expr_references_params(&predicate.ast) {
        return BrowseTimePredicate::Full;
    }
    if !matches!(predicate.ast.kind, ExprKind::And(_)) {
        return BrowseTimePredicate::DeferAll;
    }
    let non_param: Vec<Expr> =
        flatten_top_level_and(&predicate.ast).into_iter().filter(|c| !expr_references_params(c)).collect();
    if non_param.is_empty() {
        return BrowseTimePredicate::DeferAll;
    }
    let partial_ast = if non_param.len() == 1 {
        match non_param.into_iter().next() {
            Some(single) => single,
            None => return BrowseTimePredicate::DeferAll,
        }
    } else {
        let max_depth = non_param.iter().map(|e| e.depth).max().unwrap_or(0);
        Expr { kind: ExprKind::And(non_param), pos: predicate.ast.pos, depth: max_depth.saturating_add(1) }
    };
    BrowseTimePredicate::Partial(Predicate {
        src: predicate.src.clone(),
        ast: partial_ast,
        bound: predicate.bound,
        message_key: predicate.message_key.clone(),
    })
}

/// Authoritative FPL precondition & parameter schema compiler backed 100% by [`fid_registry::pred`]
/// and [`fid_bus::validate`].
///
/// Compiles each command's preconditions and parameter schema once on load; any syntax, type, or
/// bound compile error is stored fail-closed as [`PreconditionError::CompileFailed`] so the command
/// always renders disabled with an error reason rather than panicking or silently enabling.
#[derive(Debug, Clone)]
pub struct RegistryPreconditionEvaluator {
    manifest_digest: Option<Digest>,
    catalogue: Catalogue,
    compiled: BTreeMap<CommandId, CompiledCommandEntry>,
    compile_errors: Vec<String>,
}

impl RegistryPreconditionEvaluator {
    /// Verifies canonical `CORE.REG.MAN` `manifest_bytes` against the built-in `GEO.FRAME.UNITS`
    /// quantity catalogue (RFC 8785 bytes, `format == 1`, `quantity_catalogue_digest`, every
    /// `definition_digest`, strict `(id, major)` sorting/uniqueness, and `CORE.REG.VAL`), then
    /// compiles every command's declared preconditions against `ctx_types`.
    pub fn from_manifest_bytes(manifest_bytes: &[u8], ctx_types: &ContextTypes) -> Result<Self, String> {
        let catalogue = Catalogue::geo_frame().map_err(|e| format!("failed to load quantity catalogue: {e}"))?;
        Self::from_manifest_bytes_with_catalogue(manifest_bytes, &catalogue, ctx_types)
    }

    /// Verifies canonical `CORE.REG.MAN` `manifest_bytes` against `catalogue` and compiles every
    /// command's declared preconditions against `ctx_types`.
    pub fn from_manifest_bytes_with_catalogue(
        manifest_bytes: &[u8],
        catalogue: &Catalogue,
        ctx_types: &ContextTypes,
    ) -> Result<Self, String> {
        if manifest_bytes.len() > MAX_MANIFEST_BYTES {
            return Err(format!("manifest {} bytes exceeds {} byte limit", manifest_bytes.len(), MAX_MANIFEST_BYTES));
        }
        // Bound JSON size and nesting depth before full CORE.REG.MAN canonical verification.
        let val = parse_with_limits(manifest_bytes, MAX_MANIFEST_BYTES, MAX_MANIFEST_DEPTH)
            .map_err(|e| format!("invalid manifest JSON: {e}"))?;
        let manifest_digest =
            check_manifest(manifest_bytes, catalogue).map_err(|e| format!("invalid registry manifest: {e}"))?;

        let CValue::Obj(top) = val else {
            return Err("manifest root must be a JSON object".to_string());
        };
        let Some(CValue::Arr(items)) = top.get("commands") else {
            return Err("manifest missing commands array".to_string());
        };
        if items.len() > MAX_MANIFEST_COMMANDS {
            return Err(format!("manifest has {} commands, exceeding limit {}", items.len(), MAX_MANIFEST_COMMANDS));
        }
        let mut entries: Vec<(CommandDef, Option<Digest>)> = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let CValue::Obj(mut obj) = item.clone() else {
                return Err(format!("commands[{idx}] is not a JSON object"));
            };
            let digest = match obj.remove("definition_digest") {
                Some(CValue::Str(s)) => {
                    Digest::parse(&s).map_err(|e| format!("commands[{idx}] invalid definition_digest: {e}"))?
                }
                _ => return Err(format!("commands[{idx}] missing definition_digest")),
            };
            let def = CommandDef::from_value(CValue::Obj(obj))
                .map_err(|e| format!("commands[{idx}] invalid CommandDef: {e}"))?;
            entries.push((def, Some(digest)));
        }
        Self::compile_entries(&entries, catalogue.clone(), ctx_types, Some(manifest_digest))
    }

    /// Compiles preconditions from pre-parsed [`CommandDef`] records against `ctx_types`,
    /// rejecting duplicate `(id, major)` pairs or invalid command IDs.
    pub fn from_command_defs(defs: &[CommandDef], ctx_types: &ContextTypes) -> Result<Self, String> {
        let catalogue = Catalogue::geo_frame().map_err(|e| format!("failed to load quantity catalogue: {e}"))?;
        let entries: Vec<(CommandDef, Option<Digest>)> = defs.iter().cloned().map(|def| (def, None)).collect();
        Self::compile_entries(&entries, catalogue, ctx_types, None)
    }

    /// Compiles preconditions from pre-parsed [`CommandDef`] records using an explicit [`Catalogue`].
    pub fn from_command_defs_with_catalogue(
        defs: &[CommandDef],
        catalogue: Catalogue,
        ctx_types: &ContextTypes,
    ) -> Result<Self, String> {
        let entries: Vec<(CommandDef, Option<Digest>)> = defs.iter().cloned().map(|def| (def, None)).collect();
        Self::compile_entries(&entries, catalogue, ctx_types, None)
    }

    fn compile_entries(
        defs: &[(CommandDef, Option<Digest>)],
        catalogue: Catalogue,
        ctx_types: &ContextTypes,
        manifest_digest: Option<Digest>,
    ) -> Result<Self, String> {
        let mut compiled = BTreeMap::new();
        let mut compile_errors = Vec::new();
        for (def, definition_digest) in defs {
            let cmd_id = CommandId::parse(&format!("{}@{}", def.id, def.major))
                .map_err(|e| format!("invalid command id {}@{}: {e}", def.id, def.major))?;
            if compiled.contains_key(&cmd_id) {
                return Err(format!("duplicate command id {cmd_id}"));
            }
            let expected_preconditions: Vec<(String, u32, String)> =
                def.preconditions.iter().map(|p| (p.expr.clone(), p.bound, p.message_key.clone())).collect();
            let compiled_schema_raw = Compiled::compile(&def.params_schema).map(Arc::new).map_err(|e| e.to_string());
            let (compiled_schema, stateless_schema) = match compiled_schema_raw {
                Ok(schema_arc) => {
                    let (stripped, had_x_ref) = strip_x_ref_for_stateless(&def.params_schema, 0);
                    if had_x_ref {
                        match Compiled::compile(&stripped) {
                            Ok(stateless) => (Ok(schema_arc), Some(Arc::new(stateless))),
                            Err(e) => (Err(format!("stateless schema compile failed: {e}")), None),
                        }
                    } else {
                        (Ok(schema_arc), None)
                    }
                }
                Err(e) => (Err(e), None),
            };
            let param_types = ParamSchema::from_json_schema(&def.params_schema);
            let compiled_result = match compile_command(def, ctx_types) {
                Ok(preds) => {
                    let built = preds
                        .into_iter()
                        .map(|full| {
                            let browse_time = build_browse_time_plan(&full);
                            CompiledPalettePredicate { full, browse_time }
                        })
                        .collect();
                    Ok(built)
                }
                Err(build_err) => {
                    compile_errors.push(build_err.to_string());
                    Err(PreconditionError::CompileFailed {
                        code: build_err.error.code.to_string(),
                        detail: build_err.to_string(),
                    })
                }
            };
            compiled.insert(
                cmd_id,
                CompiledCommandEntry {
                    definition_digest: *definition_digest,
                    expected_preconditions,
                    params_schema: def.params_schema.clone(),
                    compiled_schema,
                    stateless_schema,
                    param_types,
                    compiled: compiled_result,
                },
            );
        }
        Ok(Self { manifest_digest, catalogue, compiled, compile_errors })
    }

    /// Returns the verified canonical manifest digest when constructed from `from_manifest_bytes`.
    pub const fn manifest_digest(&self) -> Option<Digest> {
        self.manifest_digest
    }

    /// Returns the live registry [`Catalogue`] retained for SI unit normalization.
    pub fn catalogue(&self) -> &Catalogue {
        &self.catalogue
    }

    /// Builds a matching core-free [`QuantityCatalog`] for `fid-shell::palette::forms`.
    pub fn shell_quantity_catalog(&self) -> Result<QuantityCatalog, String> {
        quantity_catalog_from_registry(&self.catalogue)
    }

    /// Returns any FPL compile errors observed when building this evaluator (non-empty means
    /// affected commands are stored fail-closed as disabled).
    pub fn compile_errors(&self) -> &[String] {
        &self.compile_errors
    }

    /// Binds this compiled evaluator to a live [`PredContext`] for palette & form evaluation.
    pub fn with_context<'a>(&'a self, ctx: &'a dyn PredContext) -> BoundPreconditionEvaluator<'a> {
        BoundPreconditionEvaluator { evaluator: self, ctx, state_view: None }
    }
}

/// [`PreconditionEvaluator`] and [`FormPreconditionEvaluator`] pairing compiled
/// [`RegistryPreconditionEvaluator`] predicates and schemas with the current UI [`PredContext`].
///
/// - During palette browsing (`PreconditionEvaluator`), `params.*` conjuncts on `requires_form`
///   commands are deferred while context-only predicates evaluate immediately.
/// - During form validation (`FormPreconditionEvaluator`), full `fid-bus` schema validation (SI
///   normalization via [`fid_bus::unit::normalise_value`], SI bounds, ECMA-262 `pattern`, formats)
///   and EVERY full `params.*` FPL predicate run with 100% single-source-of-truth parity with
///   `CORE.BUS`.
pub struct BoundPreconditionEvaluator<'a> {
    evaluator: &'a RegistryPreconditionEvaluator,
    ctx: &'a dyn PredContext,
    state_view: Option<&'a dyn StateView>,
}

impl<'a> BoundPreconditionEvaluator<'a> {
    /// Optionally attaches a live [`StateView`] so form-time validation also checks `x-ref`
    /// entity existence and kinds identically to `CORE.BUS.PIPE.VALID`.
    pub fn with_state_view(mut self, view: &'a dyn StateView) -> Self {
        self.state_view = Some(view);
        self
    }

    fn resolve_verified_entry(
        &self,
        command: &PaletteCommandDef,
        require_entry: bool,
    ) -> Result<Option<&CompiledCommandEntry>, PreconditionFailure> {
        let Some(entry) = self.evaluator.compiled.get(&command.command) else {
            if !require_entry && command.preconditions.is_empty() && self.evaluator.manifest_digest.is_none() {
                return Ok(None);
            }
            if self.evaluator.manifest_digest.is_some() {
                return Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed {
                    code: "manifest_drift".to_string(),
                    detail: format!(
                        "command {} is absent from RegistryPreconditionEvaluator manifest",
                        command.command
                    ),
                }));
            }
            return Err(PreconditionFailure::Error(PreconditionError::CompileFailed {
                code: "unknown_command".to_string(),
                detail: format!("command {} was not compiled in RegistryPreconditionEvaluator", command.command),
            }));
        };

        if let Some(expected_digest) = entry.definition_digest {
            if expected_digest != command.definition_digest {
                return Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed {
                    code: "manifest_drift".to_string(),
                    detail: format!(
                        "command {} definition_digest mismatch between PaletteIndex and RegistryPreconditionEvaluator",
                        command.command
                    ),
                }));
            }
        }

        if entry.params_schema != command.params_schema {
            return Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed {
                code: "manifest_drift".to_string(),
                detail: format!(
                    "command {} params_schema drifted between PaletteIndex and RegistryPreconditionEvaluator",
                    command.command
                ),
            }));
        }

        let preconditions_match = entry.expected_preconditions.len() == command.preconditions.len()
            && entry.expected_preconditions.iter().zip(command.preconditions.iter()).all(
                |((e_expr, e_bound, e_key), decl)| {
                    e_expr == &decl.expr && *e_bound == decl.bound && e_key == &decl.message_key
                },
            );
        if !preconditions_match {
            return Err(PreconditionFailure::Error(PreconditionError::EvaluationFailed {
                code: "manifest_drift".to_string(),
                detail: format!(
                    "command {} preconditions drifted between PaletteIndex and RegistryPreconditionEvaluator",
                    command.command
                ),
            }));
        }

        Ok(Some(entry))
    }
}

impl PreconditionEvaluator for BoundPreconditionEvaluator<'_> {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        let Some(entry) = self.resolve_verified_entry(command, false)? else {
            return Ok(());
        };
        let preds = match &entry.compiled {
            Ok(p) => p,
            Err(compile_err) => return Err(PreconditionFailure::Error(compile_err.clone())),
        };

        for compiled_pred in preds {
            let pred_to_run = if command.requires_form {
                match &compiled_pred.browse_time {
                    BrowseTimePredicate::Full => &compiled_pred.full,
                    BrowseTimePredicate::Partial(partial) => partial,
                    BrowseTimePredicate::DeferAll => continue,
                }
            } else {
                &compiled_pred.full
            };
            eval_single_predicate(pred_to_run, self.ctx)?;
        }
        Ok(())
    }
}

impl FormPreconditionEvaluator for BoundPreconditionEvaluator<'_> {
    fn evaluate_with_params(&self, command: &PaletteCommandDef, params: &CValue) -> Result<(), PreconditionFailure> {
        // Form-time validation ALWAYS requires a verified compiled schema entry (fail closed even
        // on 0-precondition commands under `from_command_defs`, never bypassing schema validation!).
        let Some(entry) = self.resolve_verified_entry(command, true)? else {
            return Err(PreconditionFailure::Error(PreconditionError::CompileFailed {
                code: "unknown_command".to_string(),
                detail: format!("command {} was not compiled in RegistryPreconditionEvaluator", command.command),
            }));
        };

        // 1. Validate params against live compiled `fid-bus` schema (SI bounds, patterns, formats, units).
        let schema = entry.compiled_schema.as_ref().map_err(|detail| {
            PreconditionFailure::Error(PreconditionError::CompileFailed {
                code: "schema_compile_failed".to_string(),
                detail: detail.clone(),
            })
        })?;
        let map_fail = |f: fid_bus::validate::schema::Fail| {
            PreconditionFailure::Error(PreconditionError::EvaluationFailed {
                code: f.reason.as_str().to_string(),
                detail: format!("{} at {:?}: {}", f.keyword, f.pointer.to_string(), f.message),
            })
        };
        let normalised_params = if let Some(view) = self.state_view {
            let hooks = FormStateHooks { catalogue: &self.evaluator.catalogue, view };
            let lits = schema.evaluate(params, &hooks).map_err(map_fail)?;
            apply_normalised_literals(params, &lits)
        } else {
            evaluate_stateless_and_normalise(
                schema,
                entry.stateless_schema.as_deref(),
                params,
                &self.evaluator.catalogue,
            )
            .map_err(map_fail)?
        };

        // 2. Evaluate EVERY full FPL precondition (including `params.*`) against SI-normalised params!
        let preds = match &entry.compiled {
            Ok(p) => p,
            Err(compile_err) => return Err(PreconditionFailure::Error(compile_err.clone())),
        };
        let combined_ctx = FormParamsContext { params: &normalised_params, types: &entry.param_types, roots: self.ctx };
        for compiled_pred in preds {
            eval_single_predicate(&compiled_pred.full, &combined_ctx)?;
        }
        Ok(())
    }
}

fn eval_single_predicate(pred: &Predicate, ctx: &dyn PredContext) -> Result<(), PreconditionFailure> {
    let eval = evaluate(pred, ctx);
    match eval.result {
        Ok(Verdict::True) => Ok(()),
        Ok(Verdict::False { message_key }) => Err(PreconditionFailure::Unsatisfied { message_key }),
        Err(PredError::Budget { steps }) => {
            Err(PreconditionFailure::Error(PreconditionError::BudgetExceeded { steps, bound: pred.bound }))
        }
        Err(PredError::NanOperand { pos }) => Err(PreconditionFailure::Error(PreconditionError::NanOperand { pos })),
        Err(PredError::MissingField { path }) => {
            Err(PreconditionFailure::Error(PreconditionError::MissingField { path }))
        }
        Err(PredError::TypeError { pos, detail }) => {
            Err(PreconditionFailure::Error(PreconditionError::TypeError { pos, detail }))
        }
    }
}

struct FormStateHooks<'a> {
    catalogue: &'a Catalogue,
    view: &'a dyn StateView,
}

impl Hooks for FormStateHooks<'_> {
    fn literal(&self, kind: &str, value: &CValue) -> Result<Normalised, BusError> {
        normalise_value(value, kind, self.catalogue)
    }

    fn entity(&self, id: &str) -> RefLookup {
        let Ok(eid) = EntityId::new(id) else {
            return RefLookup::BadId;
        };
        match self.view.entity(&eid) {
            None => RefLookup::Missing,
            Some(e) => RefLookup::Kind(e.kind.to_string()),
        }
    }

    fn element(&self, id: &str) -> bool {
        EntityId::new(id).is_ok_and(|id| self.view.is_element(&id))
    }
}

struct FormNoStateHooks<'a> {
    catalogue: &'a Catalogue,
}

impl Hooks for FormNoStateHooks<'_> {
    fn literal(&self, kind: &str, value: &CValue) -> Result<Normalised, BusError> {
        normalise_value(value, kind, self.catalogue)
    }

    fn entity(&self, id: &str) -> RefLookup {
        if EntityId::new(id).is_ok() {
            RefLookup::Missing
        } else {
            RefLookup::BadId
        }
    }
}

/// Stateless [`Hooks`] adapter paired with `x-ref`-lowered schemas so `fid-bus` [`Compiled::evaluate`]
/// validates `EntityId` syntax and returns exact 2020-12 normalised literals without a [`StateView`].
struct StatelessRefKindHooks<'a> {
    catalogue: &'a Catalogue,
}

impl Hooks for StatelessRefKindHooks<'_> {
    fn literal(&self, kind: &str, value: &CValue) -> Result<Normalised, BusError> {
        normalise_value(value, kind, self.catalogue)
    }

    fn entity(&self, id: &str) -> RefLookup {
        if EntityId::new(id).is_ok() {
            RefLookup::Kind(String::new())
        } else {
            RefLookup::BadId
        }
    }
}

/// Walks all 19 JSON Schema 2020-12 schema positions (leaving non-schema data such as `const`,
/// `enum`, `default`, and property names untouched) and lowers `x-ref` to `x-selector: "single"`
/// (when `x-selector` is absent). Returns `(rewritten, had_x_ref)`.
///
/// Because `fid-bus::validate::schema::Compiled::evaluate_result` checks only `EntityId` syntax
/// (and shape `Single` vs `List`) when no [`StateView`] is attached, evaluating the lowered twin
/// with [`StatelessRefKindHooks`] is an exact isomorphism that returns authoritative `lits` across
/// every JSON Schema 2020-12 combinator (`$ref`, `allOf`, `anyOf`, `oneOf`, `if`/`then`/`else`,
/// `dependentSchemas`, `patternProperties`, `prefixItems`, `unevaluatedProperties`,
/// `unevaluatedItems`, and arbitrary non-`$defs` local `$ref` pointers).
fn strip_x_ref_for_stateless(schema: &CValue, depth: usize) -> (CValue, bool) {
    if depth > 64 {
        return (schema.clone(), false);
    }
    let CValue::Obj(map) = schema else {
        return (schema.clone(), false);
    };
    let mut out = BTreeMap::new();
    let mut changed = false;
    let has_x_ref = map.contains_key("x-ref");
    let has_x_selector = map.contains_key("x-selector");

    for (k, v) in map {
        match k.as_str() {
            "x-ref" => {
                changed = true;
            }
            "properties" | "patternProperties" | "dependentSchemas" | "$defs" => {
                if let CValue::Obj(submap) = v {
                    let mut rebuilt = BTreeMap::new();
                    for (sub_k, sub_v) in submap {
                        let (new_v, c) = strip_x_ref_for_stateless(sub_v, depth + 1);
                        changed |= c;
                        rebuilt.insert(sub_k.clone(), new_v);
                    }
                    out.insert(k.clone(), CValue::Obj(rebuilt));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                if let CValue::Arr(items) = v {
                    let mut rebuilt = Vec::with_capacity(items.len());
                    for item in items {
                        let (new_item, c) = strip_x_ref_for_stateless(item, depth + 1);
                        changed |= c;
                        rebuilt.push(new_item);
                    }
                    out.insert(k.clone(), CValue::Arr(rebuilt));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "items"
            | "contains"
            | "not"
            | "if"
            | "then"
            | "else"
            | "additionalProperties"
            | "propertyNames"
            | "unevaluatedItems"
            | "unevaluatedProperties"
            | "contentSchema" => {
                let (new_v, c) = strip_x_ref_for_stateless(v, depth + 1);
                changed |= c;
                out.insert(k.clone(), new_v);
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }

    if has_x_ref && !has_x_selector {
        out.insert("x-selector".to_string(), CValue::Str("single".to_string()));
    }
    (CValue::Obj(out), changed)
}

fn evaluate_stateless_and_normalise(
    schema: &Compiled,
    stateless_schema: Option<&Compiled>,
    params: &CValue,
    catalogue: &Catalogue,
) -> Result<CValue, fid_bus::validate::schema::Fail> {
    let ref_hooks = StatelessRefKindHooks { catalogue };
    let lits = match stateless_schema {
        Some(stateless) => {
            // Validate original schema first so `x-ref` errors preserve exact keyword diagnostics,
            // then extract exact 2020-12 normalised literals via `Compiled::evaluate` on the twin.
            let no_state_hooks = FormNoStateHooks { catalogue };
            schema.evaluate_result(params, &no_state_hooks)?;
            stateless.evaluate(params, &ref_hooks)?
        }
        None => schema.evaluate(params, &ref_hooks)?,
    };
    Ok(apply_normalised_literals(params, &lits))
}

fn apply_normalised_literals(params: &CValue, lits: &[(JsonPointer, Normalised)]) -> CValue {
    let mut out = params.clone();
    for (ptr, norm) in lits {
        if let Some(slot) = get_mut_by_pointer(&mut out, ptr) {
            *slot = norm.si_value();
        }
    }
    out
}

fn get_mut_by_pointer<'v>(root: &'v mut CValue, p: &JsonPointer) -> Option<&'v mut CValue> {
    let mut cur = root;
    for tok in p.tokens() {
        cur = match (cur, tok) {
            (CValue::Arr(a), Token::Index(i)) => a.get_mut(*i)?,
            (CValue::Obj(m), Token::Key(k)) => m.get_mut(k)?,
            _ => return None,
        };
    }
    Some(cur)
}

struct FormParamsContext<'a> {
    params: &'a CValue,
    types: &'a ParamSchema,
    roots: &'a dyn PredContext,
}

fn cvalue_to_untyped_pred(v: &CValue) -> Option<Value> {
    Some(match v {
        CValue::Bool(b) => Value::Bool(*b),
        CValue::Num(x) => Value::Float(*x),
        CValue::Str(s) => Value::Str(s.clone()),
        CValue::Arr(items) => Value::List(items.iter().filter_map(cvalue_to_untyped_pred).collect()),
        CValue::Obj(m) => {
            Value::Map(m.iter().filter_map(|(k, x)| Some((k.clone(), cvalue_to_untyped_pred(x)?))).collect())
        }
        _ => return None,
    })
}

fn cvalue_to_typed_pred(v: &CValue, t: &Type) -> Option<Value> {
    Some(match (t, v) {
        (Type::Bool, CValue::Bool(b)) => Value::Bool(*b),
        (Type::Int, CValue::Num(x)) if x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_992.0 => Value::Int(*x as i64),
        (Type::Float, CValue::Num(x)) => Value::Float(*x),
        (Type::String, CValue::Str(s)) => Value::Str(s.clone()),
        (Type::EntityRef, CValue::Str(s)) => Value::Ref(s.clone()),
        (Type::List(inner), CValue::Arr(items)) => {
            Value::List(items.iter().map(|i| cvalue_to_typed_pred(i, inner)).collect::<Option<Vec<_>>>()?)
        }
        (Type::Map, CValue::Obj(_)) => cvalue_to_untyped_pred(v)?,
        _ => return None,
    })
}

impl PredContext for FormParamsContext<'_> {
    fn get(&self, path: &FieldPath) -> Result<Value, PredError> {
        let missing = || PredError::MissingField { path: path.to_string() };
        if path.0.first().map(String::as_str) != Some("params") {
            return self.roots.get(path);
        }
        let mut cur = self.params;
        for seg in path.0.iter().skip(1) {
            cur = match cur {
                CValue::Obj(m) => m.get(seg).ok_or_else(missing)?,
                _ => return Err(missing()),
            };
        }
        let key = path.0.join(".");
        let t = self.types.0 .0.get(&key).ok_or_else(missing)?;
        cvalue_to_typed_pred(cur, t)
            .ok_or_else(|| PredError::TypeError { pos: 0, detail: format!("{key} is not a {t}") })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_canon::{parse, to_canonical_bytes};

    #[test]
    fn stateless_normalise_params_matches_fid_bus_across_all_2020_12_combinators() {
        let cat = Catalogue::geo_frame().expect("geo_frame");
        let schema = parse(
            br##"{
                "type": "object",
                "$defs": {
                    "base": {
                        "type": "object",
                        "properties": {
                            "ref_len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                        }
                    },
                    "len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                },
                "$ref": "#/$defs/base",
                "properties": {
                    "sibling_len": { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                    "opt_len": {
                        "anyOf": [
                            { "type": "null" },
                            { "$ref": "#/$defs/len" }
                        ]
                    },
                    "choice": {
                        "oneOf": [
                            { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                            { "type": "number", "x-quantity": "angle", "x-unit": "deg" }
                        ]
                    },
                    "dims": {
                        "type": "array",
                        "prefixItems": [
                            { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                            { "type": "number", "x-quantity": "angle", "x-unit": "deg" }
                        ],
                        "items": { "type": "number" }
                    },
                    "mode": { "type": "string" }
                },
                "allOf": [
                    {
                        "properties": {
                            "allof_len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                        }
                    }
                ],
                "if": { "properties": { "mode": { "const": "fine" } }, "required": ["mode"] },
                "then": {
                    "properties": {
                        "cond_len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                    }
                },
                "dependentSchemas": {
                    "mode": {
                        "properties": {
                            "dep_len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                        }
                    }
                },
                "patternProperties": {
                    "^p_": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                }
            }"##,
        )
        .unwrap();

        let params = parse(
            br#"{
                "ref_len": { "unit": "mm", "value": "10" },
                "sibling_len": { "unit": "mm", "value": "20" },
                "opt_len": { "unit": "mm", "value": "30" },
                "choice": { "unit": "deg", "value": "90" },
                "dims": [
                    { "unit": "mm", "value": "50" },
                    { "unit": "deg", "value": "180" },
                    3.5
                ],
                "allof_len": { "unit": "mm", "value": "40" },
                "mode": "fine",
                "cond_len": { "unit": "mm", "value": "60" },
                "dep_len": { "unit": "mm", "value": "70" },
                "p_extra": { "unit": "mm", "value": "80" }
            }"#,
        )
        .unwrap();

        // Authoritative oracle from `fid-bus::validate::schema::Compiled::evaluate`!
        let compiled = Compiled::compile(&schema).expect("compile schema");
        let hooks = FormNoStateHooks { catalogue: &cat };
        let lits = compiled.evaluate(&params, &hooks).expect("fid-bus evaluate");
        let expected = apply_normalised_literals(&params, &lits);

        let (stripped, had_x_ref) = strip_x_ref_for_stateless(&schema, 0);
        assert!(!had_x_ref);
        let stateless = if had_x_ref { Some(Compiled::compile(&stripped).unwrap()) } else { None };
        let actual = evaluate_stateless_and_normalise(&compiled, stateless.as_ref(), &params, &cat)
            .expect("stateless evaluate_stateless_and_normalise");
        assert_eq!(
            to_canonical_bytes(&actual).unwrap(),
            to_canonical_bytes(&expected).unwrap(),
            "stateless evaluate_stateless_and_normalise must match fid-bus Compiled::evaluate bit-for-bit"
        );
    }

    #[test]
    fn strip_x_ref_preserves_property_named_x_ref_and_error_keyword() {
        let cat = Catalogue::geo_frame().expect("geo_frame");
        let schema = parse(
            br#"{
                "type": "object",
                "properties": {
                    "target": { "type": "string", "x-ref": "feature" },
                    "targets": { "type": "array", "x-ref": "element", "x-selector": "list" },
                    "x-ref": { "type": "string" },
                    "len": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                }
            }"#,
        )
        .unwrap();
        let compiled = Compiled::compile(&schema).expect("compile original");
        let (stripped, had_x_ref) = strip_x_ref_for_stateless(&schema, 0);
        assert!(had_x_ref);
        let stateless = Compiled::compile(&stripped).expect("compile stateless twin");

        // Property literally named `"x-ref"` stays intact; valid entity IDs pass & `len` normalises.
        let ok_params = parse(
            br#"{
                "target": "feat_1",
                "targets": ["el_1", "el_2"],
                "x-ref": "literal_string",
                "len": { "unit": "mm", "value": "25" }
            }"#,
        )
        .unwrap();
        let norm = evaluate_stateless_and_normalise(&compiled, Some(&stateless), &ok_params, &cat)
            .expect("valid params with x-ref must succeed statelessly");
        let CValue::Obj(ref m) = norm else { panic!("obj") };
        assert_eq!(m.get("len"), Some(&CValue::Num(0.025)));
        assert_eq!(m.get("x-ref"), Some(&CValue::Str("literal_string".to_string())));

        // Invalid EntityId (control char) still fails with exact original `"x-ref"` keyword!
        let bad_params = parse(r#"{"target": "\u0000bad"}"#.as_bytes()).unwrap();
        let err = evaluate_stateless_and_normalise(&compiled, Some(&stateless), &bad_params, &cat)
            .expect_err("control char entity id must fail");
        assert_eq!(err.keyword, "x-ref");
    }
}
