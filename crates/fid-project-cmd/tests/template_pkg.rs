//! End-to-end bus, file-policy (`D-058`), registry schema, security, and AC-1..AC-4 tests
//! for `CORE.PRJ.TPL.PKG` (`project.list_templates@1` and `ReadFolder`-backed `load_template`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Code, PolicyReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    effects_check, CancelSource, CancelToken, EntityId, EntityRef, HandlerCtx, HandlerError, HandlerSet, SettingKey,
    StateView,
};
use fid_bus::policy::fs::{resolve_read_folder, Roots, ROOTS_KEY};
use fid_bus::principal::{
    Channel, ChannelKind, Identity as BusIdentity, Principal, PrincipalId, SessionId, SessionKey, SessionTable,
};
use fid_bus::unit::Normalised;
use fid_bus::validate::{CommandTable, Compiled, Hooks, RefLookup};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest as CanonDigest};
use fid_project::template_pkg::{blob_filename, TemplateError, LIST_TEMPLATES, MANIFEST_FILE};
use fid_project_cmd::template_pkg::{
    command_defs, list_templates, list_templates_def, list_templates_with_limit, load_template, load_template_expected,
    open_and_load_template, register_template_pkg, to_bus_error, RootsSource, StaticRoots,
};
use fid_registry::schema::check_schema;
use fid_registry::validate::{validate, CommandDecl};
use fid_registry::{Catalogue, CommandDef, ContextTypes, FsEffect, Projection, Surface, Undo};
use fid_store::settings::{FileStore, Scope, Sources};
use fid_types::{Determinism, Digest, SideEffect};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fid-tplpkg-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/core/prj/tpl/pkg")
}

fn expected_fixture_id() -> Digest {
    let raw = fs::read_to_string(fixture_root().join("expected_id.txt")).unwrap();
    Digest::parse(raw.trim()).unwrap()
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_recursive(&sp, &dp);
        } else {
            fs::copy(&sp, &dp).unwrap();
        }
    }
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    let mut m = BTreeMap::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    CValue::Obj(m)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

struct EmptyView;

impl StateView for EmptyView {
    fn entity(&self, _id: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> CanonDigest {
        CanonDigest([0; 32])
    }
    fn setting(&self, _k: &SettingKey) -> Option<CValue> {
        None
    }
}

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _quantity: &str, _value: &CValue) -> Result<Normalised, BusError> {
        unreachable!("project.list_templates@1 has no x-quantity fields")
    }
    fn entity(&self, _id: &str) -> RefLookup {
        RefLookup::Missing
    }
}

struct TestChan {
    kind: ChannelKind,
    who: String,
    session: SessionKey,
}

impl Channel for TestChan {
    fn kind(&self) -> ChannelKind {
        self.kind
    }
    fn authenticated_identity(&self) -> Option<BusIdentity> {
        Some(BusIdentity::new(PrincipalId::new(&self.who).unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

fn make_ctx(kind: ChannelKind, who: &str, cancel: CancelToken) -> HandlerCtx {
    let mut table = SessionTable::new();
    let session = table.open_session(SessionId::new("sess-1").unwrap()).unwrap();
    let ch = TestChan { kind, who: who.to_string(), session };
    HandlerCtx::derive(&table, &ch, 0, cancel).unwrap()
}

fn human_principal() -> Principal {
    make_ctx(ChannelKind::Gui, "alice", CancelToken::never()).principal().clone()
}

fn agent_principal() -> Principal {
    make_ctx(ChannelKind::Mcp, "bot", CancelToken::never()).principal().clone()
}

/// Synthetic `read_root` command definition with a folder `x-path-like` parameter (matching
/// how callers like `CORE.PRJ.TPL.CREATE` resolve a template folder via `resolve_read_folder`).
fn read_template_folder_def() -> CommandDef {
    CommandDef::from_value(obj([
        ("id", text("project.inspect_template_test")),
        ("major", CValue::Num(1.0)),
        ("title", text("Inspect template test helper")),
        ("description", text("Test-only command definition exercising resolve_read_folder.")),
        (
            "params_schema",
            obj([
                ("type", text("object")),
                ("additionalProperties", CValue::Bool(false)),
                ("required", CValue::Arr(vec![text("source")])),
                (
                    "properties",
                    obj([(
                        "source",
                        obj([
                            ("type", text("string")),
                            ("path_like", CValue::Bool(true)),
                            ("description", text("Template package handle.")),
                        ]),
                    )]),
                ),
            ]),
        ),
        (
            "result_schema",
            obj([("type", text("object")), ("additionalProperties", CValue::Bool(false)), ("properties", obj([]))]),
        ),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("read_root")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", CValue::Arr(vec![text("cli"), text("mcp")])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-14"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
    .unwrap()
}

struct TestEnv {
    base: PathBuf,
    imports_dir: PathBuf,
    imports2_dir: PathBuf,
    exports_dir: PathBuf,
    missing_dir: PathBuf,
    roots: Roots,
}

impl TestEnv {
    fn build(tag: &str, include_missing_import: bool) -> Self {
        let base = temp_dir(tag);
        let imports_dir = base.join("imports");
        let imports2_dir = base.join("imports2");
        let exports_dir = base.join("exports");
        let missing_dir = base.join("does_not_exist");
        fs::create_dir_all(&imports_dir).unwrap();
        fs::create_dir_all(&imports2_dir).unwrap();
        fs::create_dir_all(&exports_dir).unwrap();

        let mut root_items = vec![
            obj([("id", text("imports")), ("kind", text("import")), ("path", text(imports_dir.to_str().unwrap()))]),
            obj([("id", text("imports2")), ("kind", text("import")), ("path", text(imports2_dir.to_str().unwrap()))]),
            obj([("id", text("exports")), ("kind", text("export")), ("path", text(exports_dir.to_str().unwrap()))]),
        ];
        if include_missing_import {
            root_items.push(obj([
                ("id", text("missing_import")),
                ("kind", text("import")),
                ("path", text(missing_dir.to_str().unwrap())),
            ]));
        }

        let mut values = BTreeMap::new();
        values.insert(ROOTS_KEY.to_string(), CValue::Arr(root_items));
        let doc = obj([("format", text("fid-settings/1")), ("values", CValue::Obj(values))]);
        let machine_path = base.join("cfg/machine/settings.json");
        let user_path = base.join("cfg/user/settings.json");
        fs::create_dir_all(machine_path.parent().unwrap()).unwrap();
        fs::write(&machine_path, to_canonical_bytes(&doc).unwrap()).unwrap();

        let machine = FileStore::new(Scope::Machine, machine_path).unwrap();
        let user = FileStore::new(Scope::User, user_path).unwrap();
        let sources = Sources { project: None, user: &user, machine: &machine };
        let (roots, warnings) = Roots::from_settings(&sources).unwrap();
        assert!(warnings.is_empty(), "unexpected root warnings: {warnings:?}");

        Self { base, imports_dir, imports2_dir, exports_dir, missing_dir, roots }
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn assert_no_os_path_leak(haystack: &str, env: &TestEnv) {
    for p in [&env.base, &env.imports_dir, &env.imports2_dir, &env.exports_dir, &env.missing_dir] {
        let s = p.to_str().unwrap();
        assert!(!haystack.contains(s), "leaked OS path {s:?} in output/error: {haystack}");
    }
}

// ------------------------------------------------------------------ Registry & Schema Validation

#[test]
fn command_def_passes_registry_validation_and_bus_schema_compilation() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 1);
    let def = &defs[0];
    assert_eq!(def.id, LIST_TEMPLATES);
    assert_eq!(def.major, 1);
    assert_eq!(def.side_effect, SideEffect::R0);
    assert_eq!(def.determinism, Determinism::D0);
    assert_eq!(def.fs_effect, FsEffect::ReadRoot);
    assert_eq!(def.mcp_projection, Projection::Exposed);
    assert_eq!(def.undo, Undo::NotUndoable);
    assert!(def.effects.is_empty());
    assert!(def.exposure.contains(&Surface::Cli));
    assert!(def.exposure.contains(&Surface::Mcp));

    // CLI & MCP surface projection naming check (`fid project list-templates`, `project_list_templates`).
    let cli_parts: Vec<String> = def.id.split('.').map(|seg| seg.replace('_', "-")).collect();
    assert_eq!(cli_parts, ["project", "list-templates"]);
    let mcp_name = def.id.replace('.', "_");
    assert_eq!(mcp_name, "project_list_templates");

    // Registry checks.
    let catalogue = Catalogue::geo_frame().unwrap();
    assert_eq!(check_schema(&def.params_schema, &catalogue), vec![]);
    assert_eq!(check_schema(&def.result_schema, &catalogue), vec![]);
    let decls: Vec<CommandDecl> = defs.iter().map(CommandDecl::from_def).collect();
    assert_eq!(validate(&decls), vec![]);

    // Bus schema compiler checks on both params_schema and result_schema.
    Compiled::compile(&def.params_schema).unwrap();
    Compiled::compile(&def.result_schema).unwrap();

    let table = CommandTable::build(digest_bytes(b"tpl-pkg-test"), defs, catalogue, &ContextTypes::default()).unwrap();
    assert_eq!(table.compile_errors(), vec![]);
}

// ------------------------------------------------------------------ AC-1 & AC-2 on real disk via ReadFolder

#[test]
fn ac1_and_ac2_load_template_through_read_folder_policy() {
    let env = TestEnv::build("ac1-ac2", false);
    for name in ["good", "bad_blob", "missing_blob", "extra_file"] {
        copy_dir_recursive(&fixture_root().join(name), &env.imports_dir.join(name));
    }

    let def = read_template_folder_def();
    let agent = agent_principal();
    let expected = expected_fixture_id();

    // AC-1: good fixture loads through resolve_read_folder + ReadFolder and matches expected_id.txt.
    let folder =
        resolve_read_folder(&agent, &def, "source", "root:imports/good", &env.roots).unwrap().open_read().unwrap();
    let tpl = load_template(&folder).unwrap();
    assert_eq!(tpl.id, expected);
    assert_eq!(tpl.manifest.blobs.len(), 3);
    assert_eq!(tpl.root_handle.as_untrusted_str(), "root:imports/good");

    let tpl_exp = load_template_expected(&folder, expected).unwrap();
    assert_eq!(tpl_exp.id, expected);

    let tpl_via_open = open_and_load_template(&agent, &def, "source", "root:imports/good", &env.roots).unwrap();
    assert_eq!(tpl_via_open.id, expected);

    let blob0 = blob_filename(&tpl.manifest.blobs[0]).to_string();
    let blob1 = blob_filename(&tpl.manifest.blobs[1]).to_string();

    // AC-2: bad_blob, missing_blob, extra_file each return `integrity` naming exact failing item.
    for (subdir, expected_item) in
        [("bad_blob", blob0.as_str()), ("missing_blob", blob1.as_str()), ("extra_file", "unlisted.txt")]
    {
        let handle = format!("root:imports/{subdir}");
        let f = resolve_read_folder(&agent, &def, "source", &handle, &env.roots).unwrap().open_read().unwrap();
        let err = load_template(&f).unwrap_err();
        assert_eq!(err.code(), "integrity", "subdir={subdir}");
        assert_eq!(err.failing_item(), Some(expected_item), "subdir={subdir}");
        assert_no_os_path_leak(&err.to_string(), &env);

        let bus_err = open_and_load_template(&agent, &def, "source", &handle, &env.roots).unwrap_err();
        assert_eq!(bus_err.code(), Code::Validation);
        assert_eq!(bus_err.reason(), ValidationReason::BadArtifact.as_str());
        assert!(
            bus_err.detail().as_untrusted_str().starts_with(&format!("integrity: {expected_item}:")),
            "unexpected detail for {subdir}: {}",
            bus_err.detail().as_untrusted_str()
        );
        assert_no_os_path_leak(bus_err.detail().as_untrusted_str(), &env);
    }

    // Raw OS path from agent principal is refused with policy/raw_path_refused.
    let raw_path = env.imports_dir.join("good").to_str().unwrap().to_string();
    let err_raw = open_and_load_template(&agent, &def, "source", &raw_path, &env.roots).unwrap_err();
    assert_eq!(err_raw.code(), Code::Policy);
    assert_eq!(err_raw.reason(), PolicyReason::RawPathRefused.as_str());

    // Export root is refused with policy/bad_root before any FS call.
    copy_dir_recursive(&fixture_root().join("good"), &env.exports_dir.join("good"));
    let err_exp = open_and_load_template(&agent, &def, "source", "root:exports/good", &env.roots).unwrap_err();
    assert_eq!(err_exp.code(), Code::Policy);
    assert_eq!(err_exp.reason(), PolicyReason::BadRoot.as_str());
}

// ------------------------------------------------------------------ AC-3 (`project.list_templates@1`)

#[test]
fn ac3_list_templates_through_bus_handler_lists_good_and_bad_blob_and_validates_schema() {
    let env = TestEnv::build("ac3", false);
    copy_dir_recursive(&fixture_root().join("good"), &env.imports_dir.join("good"));
    copy_dir_recursive(&fixture_root().join("bad_blob"), &env.imports_dir.join("bad_blob"));
    // Plain non-template folder (no template.json) must be ignored.
    fs::create_dir_all(env.imports_dir.join("plain_folder")).unwrap();
    fs::write(env.imports_dir.join("plain_folder/readme.txt"), b"hello").unwrap();

    // Register handler on HandlerSet and execute through real CommandTable validation.
    let roots_src: Arc<dyn RootsSource> = Arc::new(StaticRoots(env.roots.clone()));
    let mut set = HandlerSet::new();
    register_template_pkg(&mut set, &roots_src).unwrap();
    let registered = set.get(&format!("{LIST_TEMPLATES}@1")).unwrap();

    let def = list_templates_def().unwrap();
    let catalogue = Catalogue::geo_frame().unwrap();
    let table =
        CommandTable::build(digest_bytes(b"ac3-manifest"), vec![def.clone()], catalogue, &ContextTypes::default())
            .unwrap();

    let ctx = make_ctx(ChannelKind::Mcp, "agent-1", CancelToken::never());
    let resolved = table.resolve(LIST_TEMPLATES, 1, ctx.principal()).unwrap();
    let validated = resolved.validate_value(&obj([("root", text("imports"))]), &EmptyView).unwrap();

    let (events, result_opt) = registered.run_with_result(&EmptyView, validated.params(), &ctx).unwrap();
    assert!(events.is_empty(), "R0 command must emit zero events");
    effects_check(&def, &events).unwrap();

    let result = result_opt.expect("run_with_result must return Some(result)");
    // Validate actual runtime JSON result against compiled `result_schema`.
    let compiled_res = Compiled::compile(&def.result_schema).unwrap();
    compiled_res.evaluate_result(&result, &NoHooks).unwrap();

    // Also confirm `Handler::run` returns zero events.
    let run_events = registered.run(&EmptyView, validated.params(), &ctx).unwrap();
    assert!(run_events.is_empty());

    // Zero OS path leakage in serialized JSON output.
    let json_text = String::from_utf8(to_canonical_bytes(&result).unwrap()).unwrap();
    assert_no_os_path_leak(&json_text, &env);

    let CValue::Obj(res_obj) = &result else { panic!("result must be object") };
    assert_eq!(res_obj.get("unnamed_folders"), Some(&CValue::Num(0.0)));
    assert_eq!(res_obj.get("root_errors"), Some(&CValue::Arr(Vec::new())));
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("templates must be array") };
    assert_eq!(templates.len(), 2, "expected good and bad_blob only, got {templates:?}");

    let expected_id = expected_fixture_id().to_string();
    // Same label and same ID -> sorted by handle (`bad_blob` before `good`).
    let CValue::Obj(t0) = &templates[0] else { panic!("entry 0 must be object") };
    assert_eq!(t0.get("handle"), Some(&text("root:imports/bad_blob")));
    assert_eq!(t0.get("id"), Some(&text(&expected_id)));
    assert_eq!(t0.get("label"), Some(&text("Bracket Datum-A Inspection Template")));
    assert_eq!(t0.get("created"), Some(&text("2026-12-14T00:00:00Z")));
    assert_eq!(t0.get("status"), Some(&text("invalid")));
    let CValue::Str(err0) = t0.get("error").unwrap() else { panic!("bad_blob must carry error detail") };
    assert!(err0.starts_with("integrity:"), "expected integrity error detail, got {err0}");

    let CValue::Obj(t1) = &templates[1] else { panic!("entry 1 must be object") };
    assert_eq!(t1.get("handle"), Some(&text("root:imports/good")));
    assert_eq!(t1.get("id"), Some(&text(&expected_id)));
    assert_eq!(t1.get("label"), Some(&text("Bracket Datum-A Inspection Template")));
    assert_eq!(t1.get("created"), Some(&text("2026-12-14T00:00:00Z")));
    assert_eq!(t1.get("status"), Some(&text("valid")));
    assert_eq!(t1.get("error"), Some(&CValue::Null));
}

#[test]
fn list_templates_sorts_across_multiple_roots_and_isolates_root_errors() {
    let env = TestEnv::build("multi-root", true);

    // Put "good" (label "Bracket Datum-A Inspection Template") in `imports2`.
    copy_dir_recursive(&fixture_root().join("good"), &env.imports2_dir.join("bracket"));

    // Put a second valid template with label "Alpha Valve Template" in `imports`.
    let alpha_dir = env.imports_dir.join("alpha");
    fs::create_dir_all(&alpha_dir).unwrap();
    let alpha_manifest = obj([
        ("blobs", CValue::Arr(Vec::new())),
        ("created", text("2026-12-14T01:00:00Z")),
        ("elements", CValue::Arr(Vec::new())),
        ("groups", CValue::Arr(Vec::new())),
        ("label", text("Alpha Valve Template")),
        ("metadata", obj([])),
        ("plan", obj([])),
        ("schema_version", CValue::Num(1.0)),
        ("settings", obj([])),
        ("source_project_digest", CValue::Null),
        ("tags", obj([])),
    ]);
    fs::write(alpha_dir.join(MANIFEST_FILE), to_canonical_bytes(&alpha_manifest).unwrap()).unwrap();

    // Put a copy in `exports` to prove export roots are never enumerated.
    copy_dir_recursive(&fixture_root().join("good"), &env.exports_dir.join("should_not_appear"));

    let res = list_templates(&env.roots, &obj([]), &CancelToken::never()).unwrap();
    let compiled_res = Compiled::compile(&list_templates_def().unwrap().result_schema).unwrap();
    compiled_res.evaluate_result(&res, &NoHooks).unwrap();
    let json_text = String::from_utf8(to_canonical_bytes(&res).unwrap()).unwrap();
    assert_no_os_path_leak(&json_text, &env);

    let CValue::Obj(res_obj) = res else { panic!("result must be object") };
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("templates array") };
    assert_eq!(templates.len(), 2);
    let h0 = match &templates[0] {
        CValue::Obj(m) => m.get("handle").unwrap().clone(),
        _ => panic!("expected object"),
    };
    let h1 = match &templates[1] {
        CValue::Obj(m) => m.get("handle").unwrap().clone(),
        _ => panic!("expected object"),
    };
    assert_eq!(h0, text("root:imports/alpha"));
    assert_eq!(h1, text("root:imports2/bracket"));

    // Missing import root is isolated in `root_errors` without failing `imports` or `imports2`.
    let CValue::Arr(rerrs) = res_obj.get("root_errors").unwrap() else { panic!("root_errors array") };
    assert_eq!(rerrs.len(), 1);
    assert_eq!(
        rerrs[0],
        obj([("code", text("precondition")), ("reason", text("false")), ("root", text("missing_import"))])
    );

    // Explicit root errors fail directly before FS calls for export / unknown / malformed roots.
    for bad_root in ["exports", "unknown_root", "../escape", "BAD ROOT"] {
        let err = list_templates(&env.roots, &obj([("root", text(bad_root))]), &CancelToken::never()).unwrap_err();
        assert_eq!(err.code(), Code::Policy, "root={bad_root}: got {err:?}");
        assert_eq!(err.reason(), PolicyReason::BadRoot.as_str(), "root={bad_root}");
    }

    // Explicit missing import root returns precondition/false.
    let err_missing =
        list_templates(&env.roots, &obj([("root", text("missing_import"))]), &CancelToken::never()).unwrap_err();
    assert_eq!(err_missing.code(), Code::Precondition);
    assert_eq!(err_missing.reason(), PreconditionReason::False.as_str());

    // Cancelled token stops immediately.
    let cancel_src = CancelSource::new();
    cancel_src.cancel();
    let cancel = cancel_src.token();
    let err_cancel = list_templates(&env.roots, &obj([]), &cancel).unwrap_err();
    assert_eq!(err_cancel.code(), Code::Cancelled);

    // Handler maps cancelled token to HandlerError::Cancelled.
    let roots_src: Arc<dyn RootsSource> = Arc::new(StaticRoots(env.roots.clone()));
    let mut set = HandlerSet::new();
    register_template_pkg(&mut set, &roots_src).unwrap();
    let registered = set.get(&format!("{LIST_TEMPLATES}@1")).unwrap();
    let def = list_templates_def().unwrap();
    let table = CommandTable::build(
        digest_bytes(b"cancel-test"),
        vec![def],
        Catalogue::geo_frame().unwrap(),
        &ContextTypes::default(),
    )
    .unwrap();
    let ctx_cancel = make_ctx(ChannelKind::Cli, "alice", cancel);
    let resolved = table.resolve(LIST_TEMPLATES, 1, ctx_cancel.principal()).unwrap();
    let valid = resolved.validate_value(&obj([]), &EmptyView).unwrap();
    let herr = registered.run_with_result(&EmptyView, valid.params(), &ctx_cancel).unwrap_err();
    assert_eq!(herr, HandlerError::Cancelled);
}

// ------------------------------------------------------------------ AC-4 on disk (65 MiB manifest)

#[test]
fn ac4_65_mib_manifest_on_disk_fails_validation_and_is_marked_invalid_in_listing() {
    let env = TestEnv::build("ac4-disk", false);
    let huge_dir = env.imports_dir.join("huge_manifest");
    fs::create_dir_all(&huge_dir).unwrap();
    let f = File::create(huge_dir.join(MANIFEST_FILE)).unwrap();
    f.set_len(65 * 1024 * 1024).unwrap();
    drop(f);

    let def = read_template_folder_def();
    let human = human_principal();
    let rf = resolve_read_folder(&human, &def, "source", "root:imports/huge_manifest", &env.roots)
        .unwrap()
        .open_read()
        .unwrap();
    let err = load_template(&rf).unwrap_err();
    assert_eq!(err.code(), "validation");
    assert!(err.is_input_limit());
    let bus_err = to_bus_error(&err);
    assert_eq!(bus_err.code(), Code::Validation);
    assert_eq!(bus_err.reason(), ValidationReason::InputLimit.as_str());

    // Listing marks `huge_manifest` as invalid with null id/label/created and passes result_schema.
    let res = list_templates(&env.roots, &obj([("root", text("imports"))]), &CancelToken::never()).unwrap();
    let compiled_res = Compiled::compile(&list_templates_def().unwrap().result_schema).unwrap();
    compiled_res.evaluate_result(&res, &NoHooks).unwrap();
    let CValue::Obj(res_obj) = res else { panic!("object") };
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("array") };
    assert_eq!(templates.len(), 1);
    let CValue::Obj(t0) = &templates[0] else { panic!("object") };
    assert_eq!(t0.get("handle"), Some(&text("root:imports/huge_manifest")));
    assert_eq!(t0.get("status"), Some(&text("invalid")));
    assert_eq!(t0.get("id"), Some(&CValue::Null));
    assert_eq!(t0.get("label"), Some(&CValue::Null));
    assert_eq!(t0.get("created"), Some(&CValue::Null));
}

// ------------------------------------------------------------------ Unix filesystem security (D-058)

#[cfg(unix)]
#[test]
fn unix_symlinks_hard_links_and_unnamed_entries_are_refused_fail_closed() {
    use std::os::unix::fs::symlink;

    let env = TestEnv::build("unix-sec", false);
    let def = read_template_folder_def();
    let agent = agent_principal();

    // Outside file for symlink/hardlink smuggling attempts.
    let outside_file = env.base.join("secret.txt");
    fs::write(&outside_file, b"outside secret").unwrap();

    // 1. Symlinked template.json -> policy/outside_root, listed as invalid.
    let sym_manifest_dir = env.imports_dir.join("sym_manifest");
    fs::create_dir_all(&sym_manifest_dir).unwrap();
    symlink(&outside_file, sym_manifest_dir.join(MANIFEST_FILE)).unwrap();

    let rf_sm = resolve_read_folder(&agent, &def, "source", "root:imports/sym_manifest", &env.roots)
        .unwrap()
        .open_read()
        .unwrap();
    let err_sm = load_template(&rf_sm).unwrap_err();
    assert_eq!(err_sm.code(), "policy");
    let bus_sm = to_bus_error(&err_sm);
    assert_eq!(bus_sm.code(), Code::Policy);
    assert_eq!(bus_sm.reason(), PolicyReason::OutsideRoot.as_str());
    assert_no_os_path_leak(bus_sm.detail().as_untrusted_str(), &env);

    // 2. Symlinked blob -> policy/outside_root (or integrity if kind checked as Link first!).
    let sym_blob_dir = env.imports_dir.join("sym_blob");
    copy_dir_recursive(&fixture_root().join("good"), &sym_blob_dir);
    let good_tpl = load_template(
        &resolve_read_folder(&agent, &def, "source", "root:imports/sym_blob", &env.roots).unwrap().open_read().unwrap(),
    )
    .unwrap();
    let b0 = blob_filename(&good_tpl.manifest.blobs[0]).to_string();
    fs::remove_file(sym_blob_dir.join(&b0)).unwrap();
    symlink(&outside_file, sym_blob_dir.join(&b0)).unwrap();

    let rf_sb =
        resolve_read_folder(&agent, &def, "source", "root:imports/sym_blob", &env.roots).unwrap().open_read().unwrap();
    let err_sb = load_template(&rf_sb).unwrap_err();
    // Listing detects `EntryKind::Link` before opening -> fails closed with `integrity` naming the blob!
    assert_eq!(err_sb.code(), "integrity");
    assert_eq!(err_sb.failing_item(), Some(b0.as_str()));

    // 3. Hard-linked blob (nlink == 2) -> refused by ReadFolder::open_file with policy/outside_root (REQ-020).
    let hl_dir = env.imports_dir.join("hardlink_blob");
    copy_dir_recursive(&fixture_root().join("good"), &hl_dir);
    let hl_outside = env.base.join("hardlink_alias");
    fs::hard_link(hl_dir.join(&b0), &hl_outside).unwrap();

    let rf_hl = resolve_read_folder(&agent, &def, "source", "root:imports/hardlink_blob", &env.roots)
        .unwrap()
        .open_read()
        .unwrap();
    let err_hl = load_template(&rf_hl).unwrap_err();
    assert_eq!(err_hl.code(), "policy");
    let bus_hl = to_bus_error(&err_hl);
    assert_eq!(bus_hl.code(), Code::Policy);
    assert_eq!(bus_hl.reason(), PolicyReason::OutsideRoot.as_str());

    // 4. Unnamed entry inside package (`.fid-copy-1` reserved copy name) -> integrity naming `<unnamed entry>`.
    let unnamed_pkg_dir = env.imports_dir.join("has_unnamed_member");
    copy_dir_recursive(&fixture_root().join("good"), &unnamed_pkg_dir);
    fs::write(unnamed_pkg_dir.join(".fid-copy-temp"), b"junk").unwrap();
    let rf_un = resolve_read_folder(&agent, &def, "source", "root:imports/has_unnamed_member", &env.roots)
        .unwrap()
        .open_read()
        .unwrap();
    let err_un = load_template(&rf_un).unwrap_err();
    assert_eq!(err_un.code(), "integrity");
    assert_eq!(err_un.failing_item(), Some(fid_project::template_pkg::UNNAMED_ENTRY_LABEL));
    assert!(
        err_un.to_string().contains("unnamed entry(s) (non-handle-safe name or refused by root policy)"),
        "unexpected unnamed diagnostic: {err_un}"
    );

    // 5. Unnamed child folder in import root (`.fid-copy-folder`) -> counted in `unnamed_folders`.
    fs::create_dir_all(env.imports_dir.join(".fid-copy-folder")).unwrap();

    // List root: all 4 broken packages appear as `invalid`, unnamed folder is counted as 1, zero path leaks.
    let res = list_templates(&env.roots, &obj([("root", text("imports"))]), &CancelToken::never()).unwrap();
    let compiled_res = Compiled::compile(&list_templates_def().unwrap().result_schema).unwrap();
    compiled_res.evaluate_result(&res, &NoHooks).unwrap();
    let json_text = String::from_utf8(to_canonical_bytes(&res).unwrap()).unwrap();
    assert_no_os_path_leak(&json_text, &env);
    assert!(!json_text.contains(".fid-copy-folder"));

    let CValue::Obj(res_obj) = res else { panic!("object") };
    assert_eq!(res_obj.get("unnamed_folders"), Some(&CValue::Num(1.0)));
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("array") };
    assert_eq!(templates.len(), 4);
    for t in templates {
        let CValue::Obj(m) = t else { panic!("object") };
        assert_eq!(m.get("status"), Some(&text("invalid")));
    }
}

#[test]
fn to_bus_error_maps_all_variants_onto_closed_bus_catalogue() {
    let e_int = to_bus_error(&TemplateError::Integrity { item: "x".into(), detail: "bad".into() });
    assert_eq!(e_int.code(), Code::Validation);
    assert_eq!(e_int.reason(), ValidationReason::BadArtifact.as_str());
    assert!(e_int.detail().as_untrusted_str().starts_with("integrity: x: bad"));

    let e_val = to_bus_error(&TemplateError::Validation("bad schema".into()));
    assert_eq!(e_val.code(), Code::Validation);
    assert_eq!(e_val.reason(), ValidationReason::Schema.as_str());

    let e_lim = to_bus_error(&TemplateError::Validation("input_limit: too big".into()));
    assert_eq!(e_lim.code(), Code::Validation);
    assert_eq!(e_lim.reason(), ValidationReason::InputLimit.as_str());

    let e_nf = to_bus_error(&TemplateError::NotFound("missing".into()));
    assert_eq!(e_nf.code(), Code::NotFound);
    assert_eq!(e_nf.reason(), "unknown_entity");

    let e_pol = to_bus_error(&TemplateError::Policy {
        code: "policy".into(),
        reason: "outside_root".into(),
        detail: "link".into(),
    });
    assert_eq!(e_pol.code(), Code::Policy);
    assert_eq!(e_pol.reason(), PolicyReason::OutsideRoot.as_str());

    let e_io = to_bus_error(&TemplateError::Io("read failed".into()));
    assert_eq!(e_io.code(), Code::Internal);
    assert_eq!(e_io.reason(), "storage");

    let e_stop = to_bus_error(&TemplateError::Cancelled);
    assert_eq!((e_stop.code(), e_stop.reason()), (Code::Cancelled, "requested"));
}

// ------------------------------------------------------------------ Wave 2 regressions (BLOCKING-2 & BLOCKING-4)

fn write_minimal_template(dir: &Path, label: &str) {
    fs::create_dir_all(dir).unwrap();
    let manifest = obj([
        ("blobs", CValue::Arr(Vec::new())),
        ("created", text("2026-12-14T00:00:00Z")),
        ("elements", CValue::Arr(Vec::new())),
        ("groups", CValue::Arr(Vec::new())),
        ("label", text(label)),
        ("metadata", obj([])),
        ("plan", obj([])),
        ("schema_version", CValue::Num(1.0)),
        ("settings", obj([])),
        ("source_project_digest", CValue::Null),
        ("tags", obj([])),
    ]);
    fs::write(dir.join(MANIFEST_FILE), to_canonical_bytes(&manifest).unwrap()).unwrap();
}

#[test]
fn multi_root_aggregate_template_limit_fails_closed_without_truncating() {
    let env = TestEnv::build("agg-limit", false);
    write_minimal_template(&env.imports_dir.join("t1"), "Template A1");
    write_minimal_template(&env.imports_dir.join("t2"), "Template A2");
    write_minimal_template(&env.imports2_dir.join("t3"), "Template B1");
    write_minimal_template(&env.imports2_dir.join("t4"), "Template B2");

    // 2 + 2 = 4 templates across two import roots: max_templates = 3 must fail closed with
    // `validation/input_limit` (NEVER truncated, NEVER swallowed into `root_errors`).
    let err = list_templates_with_limit(&env.roots, &obj([]), &CancelToken::never(), 3).unwrap_err();
    assert_eq!(err.code(), Code::Validation);
    assert_eq!(err.reason(), ValidationReason::InputLimit.as_str());

    // Single-root mode with 2 templates and max_templates = 1 also fails with `validation/input_limit`.
    let err_single =
        list_templates_with_limit(&env.roots, &obj([("root", text("imports"))]), &CancelToken::never(), 1).unwrap_err();
    assert_eq!(err_single.code(), Code::Validation);
    assert_eq!(err_single.reason(), ValidationReason::InputLimit.as_str());

    // max_templates = 4 succeeds with all 4 templates and passes `Compiled::evaluate_result`.
    let res = list_templates_with_limit(&env.roots, &obj([]), &CancelToken::never(), 4).unwrap();
    let def = list_templates_def().unwrap();
    Compiled::compile(&def.result_schema).unwrap().evaluate_result(&res, &NoHooks).unwrap();
    let CValue::Obj(res_obj) = res else { panic!("object") };
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("array") };
    assert_eq!(templates.len(), 4);
    assert_eq!(res_obj.get("root_errors"), Some(&CValue::Arr(Vec::new())));
}

#[test]
fn extension_restricted_import_root_does_not_report_plain_folders_as_invalid() {
    let base = temp_dir("ext-restricted");
    let imports_dir = base.join("imports");
    let cad_ext_dir = base.join("cad_ext");
    let exp_ext_dir = base.join("exp_ext");
    fs::create_dir_all(&imports_dir).unwrap();
    fs::create_dir_all(&cad_ext_dir).unwrap();
    fs::create_dir_all(&exp_ext_dir).unwrap();

    // Valid template in unrestricted `imports`.
    copy_dir_recursive(&fixture_root().join("good"), &imports_dir.join("good"));

    // Plain CAD folders (zero `template.json`) inside `cad_ext` (`extensions: ["step", "stl"]`).
    fs::create_dir_all(cad_ext_dir.join("part_a")).unwrap();
    fs::write(cad_ext_dir.join("part_a/model.step"), b"ISO-10303-21;").unwrap();
    fs::create_dir_all(cad_ext_dir.join("part_b")).unwrap();
    fs::write(cad_ext_dir.join("part_b/mesh.stl"), b"solid part").unwrap();

    let root_items = vec![
        obj([("id", text("imports")), ("kind", text("import")), ("path", text(imports_dir.to_str().unwrap()))]),
        obj([
            ("id", text("cad_ext")),
            ("kind", text("import")),
            ("path", text(cad_ext_dir.to_str().unwrap())),
            ("extensions", CValue::Arr(vec![text("step"), text("stl")])),
        ]),
        obj([
            ("id", text("exp_ext")),
            ("kind", text("export")),
            ("path", text(exp_ext_dir.to_str().unwrap())),
            ("extensions", CValue::Arr(vec![text("step")])),
        ]),
    ];

    let mut values = BTreeMap::new();
    values.insert(ROOTS_KEY.to_string(), CValue::Arr(root_items));
    let doc = obj([("format", text("fid-settings/1")), ("values", CValue::Obj(values))]);
    let machine_path = base.join("cfg/machine/settings.json");
    let user_path = base.join("cfg/user/settings.json");
    fs::create_dir_all(machine_path.parent().unwrap()).unwrap();
    fs::write(&machine_path, to_canonical_bytes(&doc).unwrap()).unwrap();

    let machine = FileStore::new(Scope::Machine, machine_path).unwrap();
    let user = FileStore::new(Scope::User, user_path).unwrap();
    let sources = Sources { project: None, user: &user, machine: &machine };
    let (roots, warnings) = Roots::from_settings(&sources).unwrap();
    assert!(warnings.is_empty(), "unexpected root warnings: {warnings:?}");

    // 1) Explicit `root: "cad_ext"` returns `policy/extension_refused`.
    let err_cad = list_templates(&roots, &obj([("root", text("cad_ext"))]), &CancelToken::never()).unwrap_err();
    assert_eq!(err_cad.code(), Code::Policy);
    assert_eq!(err_cad.reason(), PolicyReason::ExtensionRefused.as_str());

    // 2) Explicit export root with `extensions: ["step"]` still fails with `policy/bad_root`.
    let err_exp = list_templates(&roots, &obj([("root", text("exp_ext"))]), &CancelToken::never()).unwrap_err();
    assert_eq!(err_exp.code(), Code::Policy);
    assert_eq!(err_exp.reason(), PolicyReason::BadRoot.as_str());

    // 3) Multi-root `{}` lists ONLY `good` (ZERO false-positive CAD folders!), isolates `cad_ext`
    //    into `root_errors`, leaks no OS paths, and passes `Compiled::evaluate_result`.
    let res = list_templates(&roots, &obj([]), &CancelToken::never()).unwrap();
    let def = list_templates_def().unwrap();
    Compiled::compile(&def.result_schema).unwrap().evaluate_result(&res, &NoHooks).unwrap();

    let json_text = String::from_utf8(to_canonical_bytes(&res).unwrap()).unwrap();
    assert!(!json_text.contains(base.to_str().unwrap()), "OS path leaked: {json_text}");
    assert!(!json_text.contains("part_a"));
    assert!(!json_text.contains("part_b"));

    let CValue::Obj(res_obj) = res else { panic!("object") };
    let CValue::Arr(templates) = res_obj.get("templates").unwrap() else { panic!("array") };
    assert_eq!(templates.len(), 1);
    let CValue::Obj(t0) = &templates[0] else { panic!("object") };
    assert_eq!(t0.get("handle"), Some(&text("root:imports/good")));
    assert_eq!(t0.get("status"), Some(&text("valid")));

    let CValue::Arr(rerrs) = res_obj.get("root_errors").unwrap() else { panic!("array") };
    assert_eq!(
        rerrs,
        &vec![obj([("code", text("policy")), ("reason", text("extension_refused")), ("root", text("cad_ext"))])]
    );

    let _ = fs::remove_dir_all(&base);
}
