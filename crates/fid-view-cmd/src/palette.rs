//! Live `CORE.REG.DEF.PRED` FPL precondition evaluator adapter for `VIZ.SHELL.PALETTE.SEARCH`.
//!
//! Lives in non-surface `viewer`-layer `fid-view-cmd` so `[surfaces]` `fid-shell` never links
//! `[core]` crate `fid-registry` (`lint-allowlist.toml`, `cargo xtask lint-crate-graph`), while
//! guaranteeing 100% single-source-of-truth FPL semantics via [`fid_registry::pred`].

use fid_canon::{parse_with_limits, CValue};
use fid_registry::manifest::check_manifest;
use fid_registry::pred::{
    compile_command, evaluate, ContextTypes, Expr, ExprKind, FieldPath, PredContext, PredError, Predicate, Type, Value,
    Verdict,
};
use fid_registry::{Catalogue, CommandDef};
use fid_shell::palette::{
    PaletteCommandDef, PreconditionError, PreconditionEvaluator, PreconditionFailure, MAX_MANIFEST_BYTES,
    MAX_MANIFEST_COMMANDS, MAX_MANIFEST_DEPTH,
};
use fid_types::{CommandId, Digest};
use std::collections::BTreeMap;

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

/// Authoritative FPL precondition compiler and evaluator backed 100% by [`fid_registry::pred`].
///
/// Compiles each command's preconditions once on load; any syntax, type, or bound compile error
/// is stored fail-closed as [`PreconditionError::CompileFailed`] so the command always renders
/// disabled with an error reason rather than panicking or silently enabling.
#[derive(Debug, Clone)]
pub struct RegistryPreconditionEvaluator {
    manifest_digest: Option<Digest>,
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
        Self::compile_entries(&entries, ctx_types, Some(manifest_digest))
    }

    /// Compiles preconditions from pre-parsed [`CommandDef`] records against `ctx_types`,
    /// rejecting duplicate `(id, major)` pairs or invalid command IDs.
    pub fn from_command_defs(defs: &[CommandDef], ctx_types: &ContextTypes) -> Result<Self, String> {
        let entries: Vec<(CommandDef, Option<Digest>)> = defs.iter().cloned().map(|def| (def, None)).collect();
        Self::compile_entries(&entries, ctx_types, None)
    }

    fn compile_entries(
        defs: &[(CommandDef, Option<Digest>)],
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
                    compiled: compiled_result,
                },
            );
        }
        Ok(Self { manifest_digest, compiled, compile_errors })
    }

    /// Returns the verified canonical manifest digest when constructed from `from_manifest_bytes`.
    pub const fn manifest_digest(&self) -> Option<Digest> {
        self.manifest_digest
    }

    /// Returns any FPL compile errors observed when building this evaluator (non-empty means
    /// affected commands are stored fail-closed as disabled).
    pub fn compile_errors(&self) -> &[String] {
        &self.compile_errors
    }

    /// Binds this compiled evaluator to a live [`PredContext`] for palette evaluation.
    pub fn with_context<'a>(&'a self, ctx: &'a dyn PredContext) -> BoundPreconditionEvaluator<'a> {
        BoundPreconditionEvaluator { evaluator: self, ctx }
    }
}

/// [`PreconditionEvaluator`] pairing compiled [`RegistryPreconditionEvaluator`] predicates with
/// the current UI [`PredContext`].
///
/// For commands with required parameters (`command.requires_form == true`), only `params.*`
/// conjuncts (or non-`&&` predicates referencing `params.*`) are deferred to form/bus submission,
/// while all context-only predicates and all context-only conjuncts of top-level `&&` predicates
/// (such as `selection.count > 0` in `selection.count > 0 && params.tolerance > 0`) are evaluated
/// immediately. Any manifest/precondition drift, compile error, or runtime [`PredError`] fails
/// closed as disabled with [`PreconditionError`].
pub struct BoundPreconditionEvaluator<'a> {
    evaluator: &'a RegistryPreconditionEvaluator,
    ctx: &'a dyn PredContext,
}

impl PreconditionEvaluator for BoundPreconditionEvaluator<'_> {
    fn evaluate(&self, command: &PaletteCommandDef) -> Result<(), PreconditionFailure> {
        let Some(entry) = self.evaluator.compiled.get(&command.command) else {
            if command.preconditions.is_empty() && self.evaluator.manifest_digest.is_none() {
                return Ok(());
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
            let eval = evaluate(pred_to_run, self.ctx);
            match eval.result {
                Ok(Verdict::True) => {}
                Ok(Verdict::False { message_key }) => {
                    return Err(PreconditionFailure::Unsatisfied { message_key });
                }
                Err(PredError::Budget { steps }) => {
                    return Err(PreconditionFailure::Error(PreconditionError::BudgetExceeded {
                        steps,
                        bound: pred_to_run.bound,
                    }));
                }
                Err(PredError::NanOperand { pos }) => {
                    return Err(PreconditionFailure::Error(PreconditionError::NanOperand { pos }));
                }
                Err(PredError::MissingField { path }) => {
                    return Err(PreconditionFailure::Error(PreconditionError::MissingField { path }));
                }
                Err(PredError::TypeError { pos, detail }) => {
                    return Err(PreconditionFailure::Error(PreconditionError::TypeError { pos, detail }));
                }
            }
        }
        Ok(())
    }
}
