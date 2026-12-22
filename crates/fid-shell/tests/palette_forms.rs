//! Acceptance and edge-case test suite for `VIZ.SHELL.PALETTE.FORMS` (`AC-1`..`AC-6`).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus_api::{ApiError, ApiReply, ApiStage, BusCall, BusPort, ChannelInfo, PortKind};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_registry::{Catalogue, QuantityCatalogue as _};
use fid_shell::{
    check_manifest_forms, is_valid_root_handle, render_panels_headless_with_l10n, AlwaysEnabledEvaluator, Catalog,
    CatalogSet, CatalogUiText, CommandForm, CommandPalette, ContextGeneration, DisplayUnitPrefs, DockHost,
    EmptySelectionSource, EntityRef, EntityType, FieldKind, FieldValue, FormPrincipalPolicy, FormSpec,
    FormSubmitOutcome, FormValidationKind, L10nError, LanguageTag, LocaleRules, MessageId, PaletteIndex, PaletteScope,
    PanelHost as _, PanelId, PanelRenderOptions, PanelScaleContext, QuantityCatalog, RecencyList, ScriptFontTable,
    ShellBus, StaticSelectionSource, ThemeId, TokenBundle, PALETTE_FORM_PANEL_ID,
};
use fid_surface::{Envelope, ErrorCode};
use fid_types::{CommandId, Digest, PrincipalKind};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn manifest_200_bytes() -> Vec<u8> {
    fs::read(repo_root().join("fixtures/viz/palette/manifest-200.json")).expect("read manifest-200.json")
}

fn load_palette_ui_text(lang: &str) -> Arc<CatalogUiText> {
    let root = repo_root();
    let mut set = CatalogSet::load_dir(&root.join("fixtures/viz/l10n")).expect("load l10n dir");
    let pal_en = Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-en.json")).expect("palette en");
    let pal_de = Catalog::load_from_file(&root.join("fixtures/viz/palette/catalog-de.json")).expect("palette de");
    set.insert(pal_en);
    set.insert(pal_de);
    let fonts = ScriptFontTable::load_from_file(&root.join("fixtures/viz/l10n/script-fonts.json")).expect("fonts");
    Arc::new(CatalogUiText::new(Arc::new(set), LanguageTag::parse(lang).expect("lang"), fonts))
}

type RecordedCalls = Arc<Mutex<Vec<(CommandId, CValue)>>>;

struct RecordingBusPort {
    calls: RecordedCalls,
    fail_with: Option<(String, String)>,
}

impl RecordingBusPort {
    fn ok() -> (Self, RecordedCalls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (Self { calls: Arc::clone(&calls), fail_with: None }, calls)
    }

    fn failing(code: &str, msg: impl Into<String>) -> (Self, RecordedCalls) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (Self { calls: Arc::clone(&calls), fail_with: Some((code.to_string(), msg.into())) }, calls)
    }
}

impl BusPort for RecordingBusPort {
    fn channel(&self) -> ChannelInfo {
        ChannelInfo { kind: PortKind::Cli, identity: "user:test".to_string(), session: "test-session".to_string() }
    }

    fn principal_kind(&self) -> PrincipalKind {
        PrincipalKind::Human
    }

    fn confirm_human(&mut self) -> Result<(), ApiError> {
        Ok(())
    }

    fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
        self.calls.lock().unwrap().push((call.command.clone(), call.params.clone()));
        if let Some((code, msg)) = &self.fail_with {
            ApiReply::Failed(ApiError::new(code, "schema", msg, ApiStage::Validate).expect("valid ApiError"))
        } else {
            ApiReply::Committed { entry: Digest::from_bytes([0xAB; 32]), result: Some(CValue::Obj(BTreeMap::new())) }
        }
    }
}

fn load_cmd_def(cmd: &str) -> fid_shell::PaletteCommandDef {
    let bytes = manifest_200_bytes();
    let scope = PaletteScope::for_namespaces([
        "align", "datum", "feature", "project", "view", "cmm", "scan", "report", "admin",
    ]);
    let idx = PaletteIndex::from_manifest_bytes(&bytes, &scope).expect("palette index");
    let id = CommandId::parse(cmd).expect("cmd id");
    idx.get(&id).cloned().unwrap_or_else(|| panic!("command {cmd} missing in manifest-200"))
}

// ------------------------------------------------------------------ QuantityCatalog Parity

#[test]
fn quantity_catalog_geo_frame_matches_registry_catalogue_byte_for_byte() {
    let shell_cat = QuantityCatalog::geo_frame();
    let reg_cat = Catalogue::geo_frame().expect("registry geo_frame");
    assert_eq!(shell_cat.digest(), reg_cat.digest(), "canonical digest must match fid_registry::Catalogue::geo_frame");
    assert_eq!(shell_cat.kind_names(), reg_cat.kind_names());
    for kind in reg_cat.kind_names() {
        let rk = reg_cat.kind(kind).unwrap();
        assert_eq!(shell_cat.canonical_si_unit(kind), Some(rk.canonical.as_str()));
        let expected_units: Vec<&str> = rk.units.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(shell_cat.accepted_units(kind), expected_units);
        for u in &rk.units {
            assert!(shell_cat.accepts(kind, &u.symbol));
            let f = shell_cat.factor(&u.symbol).unwrap();
            assert_eq!(f.num, u.factor.ratio.num());
            assert_eq!(f.den, u.factor.ratio.den());
            assert_eq!(f.times_pi, u.factor.times_pi);
        }
    }

    let fixture_bytes = fs::read(repo_root().join("fixtures/core/reg/def/schema/catalogue/geo_frame_units.json"))
        .expect("read geo_frame_units.json");
    let loaded = QuantityCatalog::from_catalogue_json(&fixture_bytes).expect("parse geo_frame_units.json");
    assert_eq!(loaded, shell_cat);
    assert_eq!(loaded.to_canonical_json().unwrap().as_slice(), fixture_bytes.trim_ascii_end());
}

// ------------------------------------------------------------------ AC-1: Full Manifest & Workspace Coverage + Falsifiability

#[test]
fn ac1_manifest_200_zero_unsupported_constructs() {
    let bytes = manifest_200_bytes();
    let cat = QuantityCatalog::geo_frame();
    let audit = check_manifest_forms(&bytes, &cat).expect("check_manifest_forms");
    assert!(audit.passed, "expected 0 unsupported constructs across manifest-200:\n{}", audit.format_human());
    assert_eq!(audit.commands_checked, 200);
    assert!(audit.findings.is_empty());
    assert!(audit.fields_checked >= 200);
}

#[test]
fn ac1_live_workspace_manifest_zero_unsupported_constructs() {
    let ws_reg_cat = fid_registry_build::workspace_catalogue().expect("workspace catalogue");
    let ws_manifest = fid_registry_build::build_workspace(&ws_reg_cat).expect("export workspace manifest");
    let mut cat = QuantityCatalog::geo_frame();
    for src in fid_registry_build::QUANTITY_SOURCES {
        cat = cat.with_fragment_json((src.kinds)().as_bytes()).expect("merge workspace quantity fragment");
    }
    assert_eq!(cat.digest(), ws_reg_cat.digest());
    let audit = check_manifest_forms(&ws_manifest.bytes, &cat).expect("check live workspace manifest");
    assert!(audit.passed, "live workspace manifest produced unsupported constructs:\n{}", audit.format_human());
    assert!(audit.commands_checked > 0);
    assert!(audit.findings.is_empty());
}

#[test]
fn ac1_registry_dialect_fixture_schemas_all_keywords_and_refs_and_defs() {
    let cat = QuantityCatalog::geo_frame();
    for rel in [
        "fixtures/core/reg/def/schema/valid/all_keywords.json",
        "fixtures/core/reg/def/schema/valid/refs_and_defs.json",
    ] {
        let bytes = fs::read(repo_root().join(rel)).expect("read schema fixture");
        let schema = parse(&bytes).expect("parse schema fixture");
        let spec = FormSpec::from_schema(CommandId::parse("probe.measure_point@1").unwrap(), &schema, &cat)
            .expect("compile schema fixture");
        assert!(
            spec.is_fully_supported(),
            "fixture {rel} produced unsupported constructs: {:?}",
            spec.unsupported_constructs()
        );
    }
}

#[test]
fn ac1_negative_falsifiability_unsupported_constructs_are_detected() {
    let cat = QuantityCatalog::geo_frame();
    let cmd = CommandId::parse("test.bad_schema@1").unwrap();

    let bad_schemas: &[(&str, &str)] = &[
        ("external $ref", r#"{"type":"object","properties":{"x":{"$ref":"https://example.com/a.json"}}}"#),
        ("$dynamicRef", r##"{"type":"object","properties":{"x":{"$dynamicRef":"#node"}}}"##),
        ("deprecated definitions", r#"{"type":"object","definitions":{"a":{"type":"string"}}}"#),
        ("unknown keyword", r#"{"type":"object","properties":{"x":{"type":"string","x-bogus":1}}}"#),
        ("unknown format", r#"{"type":"object","properties":{"x":{"type":"string","format":"email"}}}"#),
        ("unknown x-quantity", r#"{"type":"object","properties":{"x":{"type":"number","x-quantity":"mass"}}}"#),
        (
            "mismatched x-unit",
            r#"{"type":"object","properties":{"x":{"type":"number","x-quantity":"length","x-unit":"deg"}}}"#,
        ),
        ("unknown x-ref", r#"{"type":"object","properties":{"x":{"type":"string","x-ref":"widget"}}}"#),
        ("unknown x-selector", r#"{"type":"object","properties":{"x":{"type":"string","x-selector":"many"}}}"#),
        ("false root schema", "false"),
        (
            "cyclic $ref",
            r##"{"type":"object","$defs":{"a":{"$ref":"#/$defs/b"},"b":{"$ref":"#/$defs/a"}},"properties":{"x":{"$ref":"#/$defs/a"}}}"##,
        ),
    ];

    for (label, raw) in bad_schemas {
        let val = parse(raw.as_bytes()).expect("parse negative schema");
        let spec = FormSpec::from_schema(cmd.clone(), &val, &cat).expect("compile negative schema");
        assert!(!spec.is_fully_supported(), "negative case {label:?} MUST emit an UnsupportedConstruct placeholder");
    }

    // Schema depth > 64 fails closed without stack overflow or panic.
    let mut deep = CValue::Obj(BTreeMap::new());
    for _ in 0..70 {
        let mut props = BTreeMap::new();
        props.insert("n".to_string(), deep);
        let mut obj = BTreeMap::new();
        obj.insert("type".to_string(), CValue::Str("object".to_string()));
        obj.insert("properties".to_string(), CValue::Obj(props));
        deep = CValue::Obj(obj);
    }
    let err = FormSpec::from_schema(cmd, &deep, &cat).expect_err("depth > 64 must fail closed");
    assert_eq!(err.code(), "DepthExceeded");
}

/// A value inside of a value of its own type (a group in the list of a group) has no last level; the
/// inner value is one JSON field. The outer fields stay typed.
#[test]
fn ac6_a_type_that_contains_itself_is_entered_as_json_from_the_second_level_on() {
    let cat = QuantityCatalog::geo_frame();
    let cmd = CommandId::parse("test.nested@1").unwrap();
    let ui = load_palette_ui_text("en");
    let shapes = [
        ("a list", r##"{"type":"array","items":{"$ref":"#/$defs/group"}}"##, "groups"),
        ("a member", r##"{"$ref":"#/$defs/group"}"##, "groups"),
        ("one of two", r##"{"anyOf":[{"type":"string"},{"$ref":"#/$defs/group"}]}"##, "groups"),
        ("a map", r##"{"type":"object","additionalProperties":{"$ref":"#/$defs/group"}}"##, "groups"),
        ("all of", r##"{"allOf":[{"$ref":"#/$defs/group"}]}"##, "groups"),
    ];
    for (label, inner, member) in shapes {
        let raw = format!(
            r##"{{"$defs":{{"group":{{"type":"object","required":["name"],"properties":{{"name":{{"type":"string"}},"{member}":{inner}}}}}}},
                "type":"object","required":["top"],"properties":{{"top":{{"$ref":"#/$defs/group"}}}}}}"##
        );
        let schema = parse(raw.as_bytes()).expect("parse nested schema");
        let spec = FormSpec::from_schema(cmd.clone(), &schema, &cat).expect("compile nested schema");
        assert!(spec.is_fully_supported(), "{label}: {:?}", spec.unsupported_constructs());
        assert!(matches!(spec.field_at("top/name").unwrap().kind, FieldKind::Text { .. }), "{label}");
        let inner = spec.field_at(&format!("top/{member}")).unwrap();
        assert!(!inner.read_only, "{label}");
        let json = |spec: &fid_shell::FormFieldSpec| matches!(spec.kind, FieldKind::JsonValue) && !spec.read_only;
        assert!(
            match &inner.kind {
                FieldKind::Array { item_spec: Some(item), .. } => json(item),
                FieldKind::Map { value_spec, .. } => json(value_spec),
                FieldKind::Union { variants, .. } => variants.len() == 2 && json(&variants[1].field),
                _ => json(inner),
            },
            "{label}: {:?}",
            inner.kind
        );
    }

    let raw = r##"{"$defs":{"group":{"type":"object","properties":{"inner":{"$ref":"#/$defs/group"},"name":{"type":"string"}}}},
        "type":"object","properties":{"top":{"$ref":"#/$defs/group"}}}"##;
    let schema = parse(raw.as_bytes()).unwrap();
    let mut form = CommandForm::new(FormSpec::from_schema(cmd.clone(), &schema, &cat).unwrap(), cat.clone());
    form.set_text("top/name", "outer").expect("set the name");
    form.set_text("top/inner", r#"{"inner":{"name":"c"},"name":"b"}"#).expect("set the inner group");
    let payload = form.validate(ui.as_ref(), None, None).expect("valid");
    let expected = br#"{"top":{"inner":{"inner":{"name":"c"},"name":"b"},"name":"outer"}}"#;
    assert_eq!(to_canonical_bytes(&payload).unwrap(), expected);
    form.set_text("top/inner", "{").expect("set damaged JSON");
    assert!(form.validate(ui.as_ref(), None, None).is_err());

    // No value in between: these schemas say nothing.
    for inner in [
        r##"{"$ref":"#/$defs/group"}"##,
        r##"{"anyOf":[{"type":"string"},{"$ref":"#/$defs/group"}]}"##,
        r##"{"allOf":[{"$ref":"#/$defs/group"}]}"##,
    ] {
        let raw = format!(
            r##"{{"$defs":{{"group":{inner}}},"type":"object","properties":{{"top":{{"$ref":"#/$defs/group"}}}}}}"##
        );
        let spec = FormSpec::from_schema(cmd.clone(), &parse(raw.as_bytes()).unwrap(), &cat).expect("compile");
        assert!(!spec.is_fully_supported(), "{inner}");
    }
}

/// A schema whose innermost string is inside of `n` copies of `wrap`, which has `@` for the next one.
/// JSON in a schema has a nesting limit of its own, so after some copies a reference goes on.
fn nested(wrap: &str, n: usize) -> String {
    const IN_ONE_TYPE: usize = 15;
    let mut defs = Vec::new();
    let mut body = r#"{"type":"string","default":"deep"}"#.to_string();
    for i in 1..=n {
        body = wrap.replace('@', &body);
        if i % IN_ONE_TYPE == 0 {
            defs.push(format!(r#""t{i}":{body}"#));
            body = format!(r##"{{"$ref":"#/$defs/t{i}"}}"##);
        }
    }
    format!(r#"{{"$defs":{{{}}},"type":"object","properties":{{"x":{body}}}}}"#, defs.join(","))
}

/// The main thread of a Windows program has a stack of 1 MiB. The test has less, because the form is not
/// the only thing on it.
#[test]
fn ac6_the_deepest_schema_fits_a_small_stack() {
    // What stands around the next level, and around its value.
    let shapes = [
        (r#"{"type":"object","properties":{"x":@}}"#, r#"{"x":@}"#),
        (r#"{"type":"array","items":@}"#, "[@]"),
        (r#"{"type":"array","prefixItems":[@]}"#, "[@]"),
        (r#"{"type":"object","additionalProperties":@}"#, r#"{"k":@}"#),
        (r#"{"type":"object","patternProperties":{"^k":@}}"#, r#"{"k":@}"#),
        (r#"{"anyOf":[@,{"type":"null"}]}"#, "@"),
        (r#"{"anyOf":[@,{"type":"integer"}]}"#, "@"),
        (r#"{"type":"object","not":@}"#, ""),
        (r#"{"type":"object","if":@}"#, ""),
        (r#"{"type":"object","dependentSchemas":{"k":@}}"#, ""),
        (r#"{"type":"array","contains":@}"#, ""),
    ];
    let deepest = move || {
        let cat = QuantityCatalog::geo_frame();
        let cmd = CommandId::parse("test.deep@1").unwrap();
        let ui = load_palette_ui_text("en");
        let compile = |raw: &str| FormSpec::from_schema(cmd.clone(), &parse(raw.as_bytes()).unwrap(), &cat);
        for (wrap, value) in shapes {
            let most = (40..70).take_while(|&n| compile(&nested(wrap, n)).is_ok()).last().expect("a deep schema");
            assert!((55..=62).contains(&most), "{wrap}: {most}");
            assert_eq!(compile(&nested(wrap, most + 1)).expect_err("too deep").code(), "DepthExceeded");
            let spec = compile(&nested(wrap, most)).unwrap();
            assert!(spec.is_fully_supported(), "{wrap}: {:?}", spec.unsupported_constructs());
            let mut form = CommandForm::new(spec, cat.clone());
            // Lists and maps begin empty.
            if wrap.contains(r#""items""#) {
                let mut path = "x".to_string();
                for _ in 0..most {
                    form.add_array_item(&path).expect("add an item");
                    path.push_str("/0");
                }
            } else if value == r#"{"k":@}"# {
                let text = FieldValue::Text("deep".to_string());
                let inner = (1..most).fold(text, |inner, _| FieldValue::Map(vec![("k".to_string(), inner)]));
                form.set_map_entry("x", "k", inner).expect("add an entry");
            }
            let payload = form.validate(ui.as_ref(), None, None);
            if !value.is_empty() {
                let payload = to_canonical_bytes(&payload.expect("valid")).unwrap();
                let value = (0..most).fold(r#""deep""#.to_string(), |inner, _| value.replace('@', &inner));
                assert_eq!(String::from_utf8(payload).unwrap(), format!(r#"{{"x":{value}}}"#), "{wrap}");
            }
        }
    };
    std::thread::Builder::new().stack_size(SMALL_STACK).spawn(deepest).unwrap().join().unwrap();
}

const SMALL_STACK: usize = 896 << 10;

/// Where a type comes back, the JSON field is still what its schema says about it.
#[test]
fn ac6_an_inner_value_keeps_its_annotations() {
    let cat = QuantityCatalog::geo_frame();
    let cmd = CommandId::parse("test.recursive@1").unwrap();
    let compile = |group: &str, inner: &str| {
        let raw = format!(
            r##"{{"$defs":{{"g":{{"type":"object",{group}"properties":{{"a":{inner}}}}},"h":{{"$ref":"#/$defs/g"}}}},
                "type":"object","properties":{{"top":{{"$ref":"#/$defs/g"}}}}}}"##
        );
        let spec = FormSpec::from_schema(cmd.clone(), &parse(raw.as_bytes()).unwrap(), &cat).expect("compile");
        assert!(spec.is_fully_supported(), "{inner}");
        let field = spec.field_at("top/a").unwrap().clone();
        assert!(matches!(field.kind, FieldKind::JsonValue), "{inner}: {:?}", field.kind);
        field
    };
    let said = r#""title":"Kid","description":"D","readOnly":true,"writeOnly":true,"default":{},"x-standards-ref":"S",
        "x-ui":{"label_message_id":"cmd.q.lbl"}"#;
    for inner in [
        format!(r##"{{"$ref":"#/$defs/g",{said}}}"##),
        format!(r##"{{"$ref":"#/$defs/h",{said}}}"##),
        format!(r##"{{{said},"allOf":[{{"$ref":"#/$defs/g"}}]}}"##),
        format!(r##"{{"allOf":[{{"$ref":"#/$defs/g"}},{{{said}}}]}}"##),
    ] {
        let a = compile("", &inner);
        assert_eq!((a.fallback_label.as_str(), a.description.as_deref()), ("Kid", Some("D")), "{inner}");
        assert_eq!((a.label_id.as_str(), a.standards_ref.as_deref()), ("cmd.q.lbl", Some("S")), "{inner}");
        assert_eq!((a.read_only, a.secret, a.value_of_record), (true, true, false), "{inner}");
        assert_eq!(to_canonical_bytes(a.default_value.as_ref().unwrap()).unwrap(), b"{}", "{inner}");
    }
    // A chain of references and `allOf`: as for a type that is not recursive.
    let chain = |end: &str| {
        let raw = format!(
            r##"{{"$defs":{{"g":{{"type":"object","title":"Type","value_of_record":true,"properties":{{{end}}}}},
                "h0":{{"allOf":[{{"$ref":"#/$defs/g"}}]}},"h1":{{"$ref":"#/$defs/h0","value_of_record":false,"title":"Place"}},
                "h2":{{"allOf":[{{"$ref":"#/$defs/h1"}}]}}}},"type":"object",
                "properties":{{"a":{{"$ref":"#/$defs/h2"}},"top":{{"$ref":"#/$defs/g"}}}}}}"##
        );
        FormSpec::from_schema(cmd.clone(), &parse(raw.as_bytes()).unwrap(), &cat).expect("compile")
    };
    let (finite, recursive) = (chain(""), chain(r##""b":{"$ref":"#/$defs/h2"}"##));
    let (finite, inner) = (finite.field_at("a").unwrap(), recursive.field_at("top/b").unwrap());
    assert!(matches!(inner.kind, FieldKind::JsonValue));
    assert_eq!((&inner.fallback_label, inner.read_only), (&finite.fallback_label, finite.read_only));
    // What the type says about itself, and what the place says against it.
    let of_record = r#""value_of_record":true,"title":"Group","#;
    let a = compile(of_record, r##"{"$ref":"#/$defs/h"}"##);
    assert_eq!((a.read_only, a.value_of_record, a.fallback_label.as_str()), (true, true, "Group"));
    let a = compile(of_record, r##"{"$ref":"#/$defs/h","value_of_record":false,"title":"Kid"}"##);
    assert_eq!((a.read_only, a.value_of_record, a.fallback_label.as_str()), (false, false, "Kid"));
}

/// A type is recursive if it contains itself, and not if a place adds another value of it.
#[test]
fn ac6_only_types_that_contain_themselves_end_in_json() {
    let cat = QuantityCatalog::geo_frame();
    let cmd = CommandId::parse("test.recursive@1").unwrap();
    let compile =
        |raw: &str| FormSpec::from_schema(cmd.clone(), &parse(raw.as_bytes()).unwrap(), &cat).expect("compile");
    for by in [r##""$ref":"#/$defs/pt""##, r##""allOf":[{"$ref":"#/$defs/pt"}]"##] {
        let spec = compile(&format!(
            r##"{{"$defs":{{"pt":{{"type":"object","properties":{{"n":{{"type":"integer"}}}}}}}},"type":"object",
                "properties":{{"a":{{{by},"properties":{{"next":{{"$ref":"#/$defs/pt"}}}}}}}}}}"##
        ));
        assert!(spec.is_fully_supported(), "{by}");
        assert!(matches!(spec.field_at("a/next/n").unwrap().kind, FieldKind::Integer { .. }), "{by}");
    }
    // Through `allOf`, also more than once: one level of the type, then JSON.
    for inner in [r##"{"allOf":[{"$ref":"#"}]}"##, r##"{"allOf":[{"$ref":"#"},{"$ref":"#"}]}"##, r##"{"$ref":"#"}"##] {
        let spec = compile(&format!(r##"{{"type":"object","properties":{{"p":{inner},"q":{inner}}}}}"##));
        assert!(spec.is_fully_supported(), "{inner}");
        assert!(matches!(spec.field_at("p").unwrap().kind, FieldKind::JsonValue), "{inner}");
        assert_eq!(spec.total_fields, 3, "{inner}");
    }
    for count in [1, 2] {
        let both = vec![r##"{"$ref":"#/$defs/g"}"##; count].join(",");
        let spec = compile(&format!(
            r##"{{"$defs":{{"g":{{"type":"object","properties":{{"p":{{"allOf":[{both}]}}}}}}}},"type":"object",
                "properties":{{"top":{{"allOf":[{both}]}}}}}}"##
        ));
        assert!(spec.is_fully_supported(), "{count}");
        assert!(matches!(spec.field_at("top/p").unwrap().kind, FieldKind::JsonValue), "{count}");
    }
    // Each type names the next one twice, so that there are 2^40 ways to the last one.
    let defs: Vec<String> = (0..40)
        .map(|i| format!(r##""t{i}":{{"allOf":[{{"$ref":"#/$defs/t{n}"}},{{"$ref":"#/$defs/t{n}"}}]}}"##, n = i + 1))
        .collect();
    let spec = compile(&format!(
        r##"{{"$defs":{{{},"t40":{{"type":"string"}}}},"type":"object","properties":{{"x":{{"$ref":"#/$defs/t0"}}}}}}"##,
        defs.join(",")
    ));
    assert_eq!(spec.unsupported_constructs()[0].construct, "allOf");
    // Many members that take over two types each are no such case.
    let members: Vec<String> =
        (0..4000).map(|i| format!(r##""m{i}":{{"allOf":[{{"$ref":"#/$defs/a"}},{{"$ref":"#/$defs/b"}}]}}"##)).collect();
    let spec = compile(&format!(
        r##"{{"$defs":{{"a":{{"type":"string"}},"b":{{"maxLength":9}}}},"type":"object","properties":{{{}}}}}"##,
        members.join(",")
    ));
    assert!(spec.is_fully_supported());
}

/// One copy of the schema for each name in `type`, all at once, would need more than a gigabyte here.
/// The test does not measure that; it keeps the case in the suite.
#[test]
fn a_long_list_of_types_compiles() {
    let cat = QuantityCatalog::geo_frame();
    let types = vec![r#""string""#; 1500].join(",");
    let raw = format!(r#"{{"type":[{types}],"$comment":"{}"}}"#, "x".repeat(800_000));
    let spec = FormSpec::from_schema(CommandId::parse("test.types@1").unwrap(), &parse(raw.as_bytes()).unwrap(), &cat)
        .expect("compile");
    assert_eq!(spec.total_fields, 1501);
}

// ------------------------------------------------------------------ AC-2: Exact Decimal Preservation (Zero Float)

#[test]
fn ac2_exact_decimal_and_unit_preserved_verbatim_no_float_conversion() {
    let def = load_cmd_def("align.run_bestfit@1");
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let (port, calls) = RecordingBusPort::ok();
    let mut bus = ShellBus::new(Box::new(port));

    let mut form = CommandForm::from_command_def(&def, cat.clone()).expect("form");
    form.set_text("tolerance", "12.3450").expect("set tolerance");
    form.set_unit("tolerance", "mm").expect("set unit");

    let outcome = form.submit(&mut bus, ui_en.as_ref(), None, None);
    assert!(matches!(outcome, FormSubmitOutcome::Submitted(_)), "expected Submitted, got {outcome:?}");
    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, def.command);

    let CValue::Obj(ref params) = recorded[0].1 else {
        panic!("expected object params");
    };
    // Optional fields untouched MUST be omitted (NOT null or empty string).
    assert_eq!(params.len(), 1, "omitted optional fields must not be emitted: {params:?}");
    let CValue::Obj(ref tol) = params.get("tolerance").expect("tolerance") else {
        panic!("expected literal object for x-quantity");
    };
    assert_eq!(tol.get("value"), Some(&CValue::Str("12.3450".to_string())));
    assert_eq!(tol.get("unit"), Some(&CValue::Str("mm".to_string())));

    // 21 significant digits (would lose precision if rounded through binary64!) MUST survive bit-exact.
    let mut form_hi = CommandForm::from_command_def(&def, cat).expect("form hi");
    form_hi.set_text("tolerance", "12.3450000000000000001").expect("set 21-digit");
    form_hi.set_unit("tolerance", "mm").expect("set mm");
    let payload = form_hi.validate(ui_en.as_ref(), None, None).expect("validate 21-digit");
    let CValue::Obj(map) = payload else { panic!("obj") };
    let CValue::Obj(lit) = map.get("tolerance").unwrap() else { panic!("lit") };
    assert_eq!(lit.get("value"), Some(&CValue::Str("12.3450000000000000001".to_string())));
    assert_eq!(lit.get("unit"), Some(&CValue::Str("mm".to_string())));
}

// ------------------------------------------------------------------ AC-3: Locale Normalization & Invariance

#[test]
fn ac3_german_and_japanese_and_english_produce_byte_identical_payloads() {
    let def = load_cmd_def("align.run_bestfit@1");
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let ui_de = load_palette_ui_text("de");
    let ui_ja = load_palette_ui_text("ja");

    let mut f_en = CommandForm::from_command_def(&def, cat.clone()).unwrap();
    f_en.set_text("tolerance", "12.5").unwrap();
    let p_en = f_en.validate(ui_en.as_ref(), None, None).expect("en valid");

    let mut f_de = CommandForm::from_command_def(&def, cat.clone()).unwrap();
    f_de.set_text("tolerance", "12,5").unwrap();
    let p_de = f_de.validate(ui_de.as_ref(), None, None).expect("de valid");

    let mut f_ja = CommandForm::from_command_def(&def, cat.clone()).unwrap();
    f_ja.set_text("tolerance", "１２．５").unwrap();
    let p_ja = f_ja.validate(ui_ja.as_ref(), None, None).expect("ja valid");

    let b_en = to_canonical_bytes(&p_en).unwrap();
    let b_de = to_canonical_bytes(&p_de).unwrap();
    let b_ja = to_canonical_bytes(&p_ja).unwrap();
    assert_eq!(b_de, b_en, "German 12,5 must produce byte-identical payload to English 12.5");
    assert_eq!(b_ja, b_en, "Japanese full-width １２．５ must produce byte-identical payload to English 12.5");
    assert_eq!(std::str::from_utf8(&b_en).unwrap(), r#"{"tolerance":{"unit":"mm","value":"12.5"}}"#);

    // Trailing zeros & grouping preserved identically across locales.
    f_en.set_text("tolerance", "1,234.50").unwrap();
    f_de.set_text("tolerance", "1.234,50").unwrap();
    assert_eq!(
        to_canonical_bytes(&f_en.validate(ui_en.as_ref(), None, None).unwrap()).unwrap(),
        to_canonical_bytes(&f_de.validate(ui_de.as_ref(), None, None).unwrap()).unwrap()
    );

    // A typed lone grouping separator with no decimal separator is refused, never read as thousands.
    f_en.set_text("tolerance", "1,234").unwrap();
    let errs_en = f_en.validate(ui_en.as_ref(), None, None).expect_err("en must refuse typed 1,234");
    assert!(errs_en.iter().any(|e| e.path == "tolerance" && e.kind == FormValidationKind::AmbiguousNumber));
    f_de.set_text("tolerance", "1.234").unwrap();
    let errs_de = f_de.validate(ui_de.as_ref(), None, None).expect_err("de must refuse typed 1.234");
    assert!(errs_de.iter().any(|e| e.path == "tolerance" && e.kind == FormValidationKind::AmbiguousNumber));
}

#[test]
fn locale_decimal_round_trip_bijection_and_ambiguity_rejection() {
    let locales = ["en", "en-IN", "de", "fr", "ar", "ja", "zh", "ko", "qps-ploc"];
    let canonicals = ["0", "-0.00", "12.3450", "1234", "1234567.8900", "-987654321.0001"];
    for loc in locales {
        let rules = LocaleRules::for_language(&LanguageTag::parse(loc).unwrap());
        for &c in &canonicals {
            let rendered = rules.render_canonical(c).expect("render_canonical");
            let parsed = rules.parse_decimal(&rendered).unwrap_or_else(|e| {
                panic!("round-trip failed for locale={loc} canonical={c:?} rendered={rendered:?}: {e}")
            });
            assert_eq!(parsed, c, "bijection violated for locale={loc}");
        }
    }

    // Ambiguous / foreign separator inputs MUST be rejected with `locale.ambiguous_number` (never guessed!).
    let de = LocaleRules::for_language(&LanguageTag::parse("de").unwrap());
    for bad in ["12.5", "1.23,4", "1,2,3", "1,234.5", "1.234e2", "1,234.50"] {
        let err = de.parse_decimal(bad).expect_err(&format!("de must reject {bad:?}"));
        assert_eq!(err.code(), "locale.ambiguous_number", "de {bad:?} -> {err:?}");
        assert!(matches!(err, L10nError::AmbiguousNumber(_)));
    }
    let en = LocaleRules::for_language(&LanguageTag::parse("en").unwrap());
    for bad in ["12,5", "1,23.4", "1.2.3", "1.234,5", "1,234e2", "12,34,567"] {
        let err = en.parse_decimal(bad).expect_err(&format!("en must reject {bad:?}"));
        assert_eq!(err.code(), "locale.ambiguous_number", "en {bad:?} -> {err:?}");
    }
    let en_in = LocaleRules::for_language(&LanguageTag::parse("en-IN").unwrap());
    assert_eq!(en_in.parse_decimal("12,34,567.89").unwrap(), "1234567.89");
    assert_eq!(en_in.parse_decimal("123,456").unwrap_err().code(), "locale.ambiguous_number");

    // A leading zero before a grouping separator is a mistyped decimal, never a grouped integer.
    for (rules, bad) in [(&en, "0,005"), (&de, "0.005"), (&en, "00,123")] {
        let err = rules.parse_decimal(bad).expect_err(&format!("must reject {bad:?}"));
        assert_eq!(err.code(), "locale.ambiguous_number", "{bad:?} -> {err:?}");
    }

    // Typed input: a lone `.` / `,` grouping separator with no decimal separator is never guessed, while
    // `parse_decimal` stays the exact inverse of `render_canonical`.
    assert_eq!(en.parse_decimal("1,234").unwrap(), "1234");
    assert_eq!(de.parse_decimal("1.234").unwrap(), "1234");
    assert_eq!(en.parse_typed_decimal("1,234").unwrap_err().code(), "locale.ambiguous_number");
    assert_eq!(de.parse_typed_decimal("1.234").unwrap_err().code(), "locale.ambiguous_number");
    assert_eq!(en.parse_typed_decimal("1,234.5").unwrap(), "1234.5");
    assert_eq!(en.parse_typed_decimal("1,234,567").unwrap(), "1234567");
    assert_eq!(de.parse_typed_decimal("1.234,5").unwrap(), "1234.5");
    assert_eq!(en.parse_typed_decimal("1234").unwrap(), "1234");
    assert_eq!(de.parse_typed_decimal("1234").unwrap(), "1234");

    // Full-width & Unicode minus normalization (`I18N.LOCALE` REQ-006).
    assert_eq!(en.parse_decimal("－１２．３４５０").unwrap(), "-12.3450");
    assert_eq!(de.parse_decimal("−12,5").unwrap(), "-12.5");
    assert_eq!(de.parse_decimal("１２，５").unwrap(), "12.5");
}

// ------------------------------------------------------------------ AC-4: Unit Kind Error & Local Validation (0 Bus Calls)

#[test]
fn ac4_unit_kind_mismatch_shows_inline_error_and_makes_zero_bus_calls() {
    let def = load_cmd_def("align.run_bestfit@1");
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let (port, calls) = RecordingBusPort::ok();
    let mut bus = ShellBus::new(Box::new(port));

    let mut form = CommandForm::from_command_def(&def, cat).expect("form");
    form.set_text("tolerance", "12.3450").unwrap();
    form.set_unit("tolerance", "deg").unwrap(); // angle unit on length parameter!

    let outcome = form.submit(&mut bus, ui_en.as_ref(), None, None);
    assert!(calls.lock().unwrap().is_empty(), "AC-4: zero calls may reach ShellBus on UnitKindMismatch");
    assert!(!form.can_submit());
    match outcome {
        FormSubmitOutcome::ValidationFailed(errs) => {
            assert_eq!(errs.len(), 1);
            assert_eq!(errs[0].path, "tolerance");
            assert!(matches!(
                errs[0].kind,
                FormValidationKind::UnitKindMismatch { ref quantity_kind, ref unit, .. }
                if quantity_kind == "length" && unit == "deg"
            ));
        }
        other => panic!("expected ValidationFailed(UnitKindMismatch), got {other:?}"),
    }
    assert!(form.field_errors().contains_key("tolerance"));
}

#[test]
fn local_validation_si_bounds_integers_hostile_inputs_and_zero_bus_calls() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let (port, calls) = RecordingBusPort::ok();
    let mut bus = ShellBus::new(Box::new(port));

    // 1. SI-space bounds consistency: `align.run_bestfit@1` has `maximum: 100` (SI metres!).
    //    "500 mm" = 0.5 m <= 100 m MUST PASS (never compare raw 500 > 100!).
    let bestfit = load_cmd_def("align.run_bestfit@1");
    let mut form = CommandForm::from_command_def(&bestfit, cat.clone()).unwrap();
    form.set_text("tolerance", "500").unwrap();
    form.set_unit("tolerance", "mm").unwrap();
    form.set_text("max_iterations", "25").unwrap();
    let payload = form.validate(ui_en.as_ref(), None, None).expect("500 mm <= 100 m must pass");
    let CValue::Obj(map) = payload else { panic!("obj") };
    // CRITICAL: integer parameter MUST emit `CValue::Num(25.0)` (NOT `CValue::I64`/`U64`)!
    assert_eq!(map.get("max_iterations"), Some(&CValue::Num(25.0)));

    // 2. `cmm.move_probe@1` has `clearance` `minimum: 1` (SI metres): 500 mm fails, 1000 mm passes!
    let move_probe = load_cmd_def("cmm.move_probe@1");
    let mut f_probe = CommandForm::from_command_def(&move_probe, cat.clone()).unwrap();
    f_probe.set_text("clearance", "500").unwrap();
    f_probe.set_unit("clearance", "mm").unwrap();
    assert!(matches!(f_probe.submit(&mut bus, ui_en.as_ref(), None, None), FormSubmitOutcome::ValidationFailed(_)));
    f_probe.set_text("clearance", "1000").unwrap();
    assert!(f_probe.validate(ui_en.as_ref(), None, None).is_ok());

    // 3. Tight SI bound `maximum: 0.05` (50 mm) & `minimum: 0.1` rounding midpoint edge (`100 mm`).
    let tight_schema = parse(
        br#"{"type":"object","required":["d"],"properties":{"d":{"type":"number","x-quantity":"length","x-unit":"mm","minimum":0.01,"maximum":0.05}}}"#,
    )
    .unwrap();
    let spec_tight = FormSpec::from_schema(CommandId::parse("test.tight@1").unwrap(), &tight_schema, &cat).unwrap();
    let mut f_tight = CommandForm::new(spec_tight, cat.clone());
    f_tight.set_text("d", "10").unwrap(); // 10 mm == 0.01 m exact boundary -> PASS
    assert!(f_tight.validate(ui_en.as_ref(), None, None).is_ok(), "10 mm == 0.01 m must pass minimum: 0.01");
    f_tight.set_text("d", "50").unwrap(); // 50 mm == 0.05 m exact boundary -> PASS
    assert!(f_tight.validate(ui_en.as_ref(), None, None).is_ok(), "50 mm == 0.05 m must pass maximum: 0.05");
    f_tight.set_text("d", "60").unwrap(); // 60 mm == 0.06 m > 0.05 m -> FAIL
    assert!(f_tight.validate(ui_en.as_ref(), None, None).is_err());

    // 4. Hostile numeric strings & precision/range/integer overflow -> 0 bus calls.
    let sixty_five_digits = format!("1{}", "0".repeat(64));
    let bad_decimals: Vec<&str> = vec![
        "abc",
        "",
        ".5",
        "1.",
        "NaN",
        "Infinity",
        "-Infinity",
        "inf",
        " 12",
        "1e401",
        "1e-401",
        "1e309",
        "1e-350",
        &sixty_five_digits,
    ];
    for raw in bad_decimals {
        form.set_text("tolerance", raw).unwrap();
        form.set_unit("tolerance", "mm").unwrap();
        let res = form.submit(&mut bus, ui_en.as_ref(), None, None);
        assert!(matches!(res, FormSubmitOutcome::ValidationFailed(_)), "expected rejection for {raw:?}, got {res:?}");
    }
    form.set_text("tolerance", "1.0").unwrap();
    for bad_int in ["1.5", "9007199254740993", "0", "501", "abc"] {
        form.set_text("max_iterations", bad_int).unwrap();
        let res = form.submit(&mut bus, ui_en.as_ref(), None, None);
        assert!(matches!(res, FormSubmitOutcome::ValidationFailed(_)), "expected int rejection for {bad_int:?}");
    }
    assert!(calls.lock().unwrap().is_empty(), "all invalid submits must make 0 bus calls");
}

#[test]
fn selection_source_x_ref_filtering_file_handle_and_nested_array() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let source = StaticSelectionSource::new()
        .with_entity(EntityRef::new("d1", "datum.plane"))
        .with_entity(EntityRef::new("x1", "featurex"))
        .with_entity(EntityRef::new("f1", "feature.bore").with_label("Bore 1"))
        .with_entity(EntityRef::new("f2", "feature").with_label("Top Plane"));

    // EntityType::matches_kind exact bus prefix rule.
    assert!(EntityType::Feature.matches_kind("feature"));
    assert!(EntityType::Feature.matches_kind("feature.bore"));
    assert!(!EntityType::Feature.matches_kind("featurex"));
    assert!(!EntityType::Feature.matches_kind("datum.plane"));

    // Single picker (`align.run_bestfit@1/target`) & list picker (`feature.measure_bore@1/targets`).
    let bestfit = load_cmd_def("align.run_bestfit@1");
    let mut f_single = CommandForm::from_command_def(&bestfit, cat.clone()).unwrap();
    let matched = f_single.matching_selection("target", &source).unwrap();
    assert_eq!(matched.len(), 2);
    assert_eq!(matched[0].id, "f1");
    assert_eq!(matched[1].id, "f2");
    assert_eq!(f_single.apply_selection("target", &source).unwrap(), 1);
    f_single.set_text("tolerance", "0.5").unwrap();
    let p = f_single.validate(ui_en.as_ref(), Some(&source), None).unwrap();
    let CValue::Obj(pm) = p else { panic!("obj") };
    assert_eq!(pm.get("target"), Some(&CValue::Str("f1".to_string())));

    // Wrong entity kind rejected inline.
    f_single.set_entity_ref("target", "d1", Some("datum.plane")).unwrap();
    assert!(f_single.validate(ui_en.as_ref(), Some(&source), None).is_err());

    let bore = load_cmd_def("feature.measure_bore@1");
    let mut f_list = CommandForm::from_command_def(&bore, cat.clone()).unwrap();
    assert_eq!(f_list.apply_selection("targets", &source).unwrap(), 2);
    f_list.set_text("nominal_diameter", "25.000").unwrap();
    let pl = f_list.validate(ui_en.as_ref(), Some(&source), None).unwrap();
    let CValue::Obj(plm) = pl else { panic!("obj") };
    assert_eq!(
        plm.get("targets"),
        Some(&CValue::Arr(vec![CValue::Str("f1".to_string()), CValue::Str("f2".to_string())]))
    );

    // `path_like` approved root handle validation (`REQ-UX.COMP.CMD-002`).
    let file_schema = parse(
        br#"{"type":"object","required":["cad"],"properties":{"cad":{"type":"string","path_like":true,"x-extensions":["step","stl"]}}}"#,
    )
    .unwrap();
    let file_spec = FormSpec::from_schema(CommandId::parse("io.import_cad@1").unwrap(), &file_schema, &cat).unwrap();
    let mut f_file =
        CommandForm::with_options(file_spec, cat.clone(), DisplayUnitPrefs::new(), FormPrincipalPolicy::NonHuman);
    assert_eq!(f_file.principal_policy(), FormPrincipalPolicy::NonHuman);
    for bad_path in ["/etc/passwd", r"C:\tmp\a.step", "root:cad/../escape.step", "root:cad/part.exe"] {
        assert!(!is_valid_root_handle(bad_path, &["step".to_string(), "stl".to_string()]));
        f_file.set_text("cad", bad_path).unwrap();
        assert!(f_file.validate(ui_en.as_ref(), None, None).is_err(), "must reject {bad_path:?}");
    }
    f_file.set_text("cad", "root:cad/housing.step").unwrap();
    assert!(f_file.validate(ui_en.as_ref(), None, None).is_ok());

    // Repeatable nested array of objects (`align.run_rps@1` `minItems: 3`).
    let rps = load_cmd_def("align.run_rps@1");
    let mut f_rps = CommandForm::from_command_def(&rps, cat).unwrap();
    for i in 0..2 {
        let idx = f_rps.add_array_item("points").unwrap();
        assert_eq!(idx, i);
        f_rps.set_entity_ref(&format!("points/{idx}/id"), format!("el-{idx}"), Some("element")).unwrap();
        f_rps.set_text(&format!("points/{idx}/limit"), "0.250").unwrap();
    }
    assert!(f_rps.validate(ui_en.as_ref(), None, None).is_err(), "2 items must fail minItems: 3");
    let idx = f_rps.add_array_item("points").unwrap();
    f_rps.set_entity_ref(&format!("points/{idx}/id"), "el-2", Some("element")).unwrap();
    f_rps.set_text(&format!("points/{idx}/limit"), "0.250").unwrap();
    assert!(f_rps.validate(ui_en.as_ref(), None, None).is_ok(), "3 valid items must pass");
}

// ------------------------------------------------------------------ AC-5: AxTree Widget IDs, Catalog Labels, Collision Immunity & Inspector Reuse

#[test]
fn ac5_axtree_widget_ids_catalog_names_collision_immunity_and_inspector_reuse() {
    let cat = QuantityCatalog::geo_frame();
    let rps = load_cmd_def("align.run_rps@1");
    let mut form = CommandForm::from_command_def(&rps, cat.clone()).unwrap();
    let idx = form.add_array_item("points").unwrap();
    assert_eq!(idx, 0);
    form.set_entity_ref("points/0/id", "el-1", Some("element")).unwrap();
    form.set_text("points/0/limit", "0.500").unwrap();
    assert_eq!(form.field_id_at("points/0/limit").unwrap(), "align.run_rps@1/points/0/limit");

    let shared = Arc::new(Mutex::new(form));
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light theme");
    let scale_ctx = PanelScaleContext::default();

    // Mount SAME form in both palette form panel (`viz.palette.form`) and inspector panel (`viz.inspector`)!
    for (lang, expected_limit_label) in [("en", "Point Deviation Limit"), ("de", "Punkt-Abweichungsgrenze")] {
        let ui_text = load_palette_ui_text(lang);
        let mut host = DockHost::new(1);
        host.register(CommandForm::panel_decl(Arc::clone(&shared)).expect("palette form decl")).unwrap();
        host.register(
            CommandForm::panel_decl_with_id(
                PanelId::parse("viz.inspector").unwrap(),
                MessageId::parse("panel.viz.palette.form.title").unwrap(),
                Arc::clone(&shared),
            )
            .expect("inspector decl"),
        )
        .unwrap();

        let frame =
            render_panels_headless_with_l10n(&mut host, tokens, scale_ctx, ui_text, &PanelRenderOptions::default())
                .expect("headless render");
        frame.ax_tree.assert_no_duplicates().expect("zero duplicate widget IDs");
        frame.ax_tree.verify_projection_parity().expect("100% platform/inspection parity");

        for panel_id in [PALETTE_FORM_PANEL_ID, "viz.inspector"] {
            let wid = format!("{panel_id}/align.run_rps@1/points/0/limit");
            let node = frame.ax_tree.get_str(&wid).unwrap_or_else(|| {
                panic!("missing expected nested WidgetId {wid:?}; got {:?}", frame.ax_tree.widget_ids())
            });
            assert_eq!(node.name, expected_limit_label, "AC-5 accessible name must equal catalog label in {lang}");
            assert_eq!(
                node.attrs.message_id.as_ref().map(MessageId::as_str),
                Some("cmd.align.run_rps.param.points.limit.label")
            );
            assert!(node.state.required, "limit is required in align.run_rps@1");
            assert!(
                node.attrs.description.as_deref().unwrap_or("").contains("mm"),
                "REQ-001: quantity field must expose unit symbol"
            );
        }
    }

    // Collision immunity: command with properties literally named `unit`, `error`, `ctrl`, `action`, `submit`, `cancel`!
    let hostile_names_schema = parse(
        br#"{"type":"object","required":["unit","error"],"properties":{"unit":{"type":"number","x-quantity":"length","x-unit":"mm"},"error":{"type":"string"},"ctrl":{"type":"boolean"},"action":{"type":"string"},"submit":{"type":"integer"},"cancel":{"type":"string"}}}"#,
    )
    .unwrap();
    let spec = FormSpec::from_schema(CommandId::parse("test.collide@1").unwrap(), &hostile_names_schema, &cat).unwrap();
    let mut cform = CommandForm::new(spec, cat.clone());
    cform.set_text("unit", "abc").unwrap(); // trigger inline error on field named "unit"!
    let ui_en = load_palette_ui_text("en");
    let _ = cform.validate(ui_en.as_ref(), None, None);

    let mut host = DockHost::new(2);
    host.register(CommandForm::panel_decl(Arc::new(Mutex::new(cform))).unwrap()).unwrap();
    let frame = render_panels_headless_with_l10n(&mut host, tokens, scale_ctx, ui_en, &PanelRenderOptions::default())
        .expect("render colliding-names form");
    frame
        .ax_tree
        .assert_no_duplicates()
        .expect("zero duplicate widget IDs even with properties named unit/error/action");
    assert!(frame.ax_tree.get_str("viz.palette.form/test.collide@1/unit").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/unit/test.collide@1/unit").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/error/test.collide@1/unit").is_some());

    // Single-field inspector helper `FormSpec::from_field_schema`.
    let single_schema = parse(br#"{"type":"number","x-quantity":"length","x-unit":"mm","minimum":0}"#).unwrap();
    let single_spec = FormSpec::from_field_schema(
        CommandId::parse("feature.set_diam@1").unwrap(),
        "diameter",
        &single_schema,
        true,
        &cat,
    )
    .unwrap();
    assert_eq!(single_spec.top_level_fields().len(), 1);
    assert_eq!(single_spec.top_level_fields()[0].field_id(), "feature.set_diam@1/diameter");
}

// ------------------------------------------------------------------ C6 Sanitization & Palette -> Form Handoff

#[test]
fn c6_hostile_text_bus_error_sanitization_and_palette_handoff() {
    let bytes = manifest_200_bytes();
    let scope = PaletteScope::for_namespaces(["align", "project", "view"]);
    let index = PaletteIndex::from_manifest_bytes(&bytes, &scope).unwrap();
    let ui_en = load_palette_ui_text("en");
    let cat = QuantityCatalog::geo_frame();

    // Command with untrusted string (`project.sign_record@1`) and bus failure + hostile C6 detail sanitization.
    let sign_def = load_cmd_def("project.sign_record@1");
    let (fail_port, _) = RecordingBusPort::failing("validation", "schema failed on bus");
    let mut fail_bus = ShellBus::new(Box::new(fail_port));
    let mut form = CommandForm::from_command_def(&sign_def, cat.clone()).unwrap();
    form.set_text("reason", "Approved\u{202e}OK\0").unwrap();
    let outcome = form.submit(&mut fail_bus, ui_en.as_ref(), None, None);
    assert!(matches!(outcome, FormSubmitOutcome::BusFailed { .. }), "expected BusFailed, got {outcome:?}");

    // Directly test C6 sanitization on hostile Envelope error detail carrying BiDi override & NUL.
    let hostile_env = Envelope::failed(
        sign_def.command.as_str(),
        ErrorCode::from_wire("validation"),
        "Bad\u{202e}detail\0\nline2",
        None,
    );
    let err = form.apply_bus_envelope(&hostile_env, ui_en.as_ref()).expect("failed envelope error");
    assert!(!err.message.contains('\u{202e}'), "BiDi override must be sanitized under C6");
    assert!(!err.message.contains('\0'), "NUL must be sanitized under C6");
    assert!(err.message.contains("\\u{202e}"), "C6 escape must be explicit");

    // End-to-end CommandPalette -> NeedsForm -> CommandForm -> submit_via_palette!
    let mut palette = CommandPalette::new(index, RecencyList::new());
    let eval = AlwaysEnabledEvaluator;
    palette.open(ContextGeneration::new(1), &eval, ui_en.as_ref());
    let bore_cmd = CommandId::parse("align.op_003@1").unwrap();
    let (ok_port, calls) = RecordingBusPort::ok();
    let mut ok_bus = ShellBus::new(Box::new(ok_port));

    let exec = palette.execute_command(&bore_cmd, &mut ok_bus).unwrap();
    let fid_shell::PaletteExecution::NeedsForm { command, params_schema, .. } = exec else {
        panic!("expected NeedsForm for {bore_cmd}, got {exec:?}");
    };
    assert!(calls.lock().unwrap().is_empty());

    let spec = FormSpec::from_schema(command, &params_schema, &cat).unwrap();
    let mut cform = CommandForm::new(spec, cat);
    // Invalid submit updates neither bus nor recency.
    let bad =
        cform.submit_via_palette(&mut palette, &mut ok_bus, ui_en.as_ref(), Some(&EmptySelectionSource), None).unwrap();
    assert!(matches!(bad, FormSubmitOutcome::ValidationFailed(_)));
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(palette.recency().rank_of(&bore_cmd), None);

    // Valid submit sends through ShellBus and records recency.
    let first_field = cform.spec().top_level_fields()[0].clone();
    match first_field.kind {
        FieldKind::Quantity { .. } => cform.set_text(&first_field.path, "1.250").unwrap(),
        FieldKind::Enum { .. } => cform.set_enum_index(&first_field.path, 0).unwrap(),
        FieldKind::EntityRef { .. } => cform.set_entity_ref(&first_field.path, "el-1", Some("element")).unwrap(),
        _ => cform.set_text(&first_field.path, "ok").unwrap(),
    }
    let ok = cform.submit_via_palette(&mut palette, &mut ok_bus, ui_en.as_ref(), None, None).unwrap();
    assert!(matches!(ok, FormSubmitOutcome::Submitted(_)));
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert_eq!(palette.recency().rank_of(&bore_cmd), Some(0));
}

// ------------------------------------------------------------------ Performance Budget (< 5 ms for 50-field form)

#[test]
fn fifty_field_form_generation_meets_performance_budget() {
    #[cfg(not(debug_assertions))]
    const BUDGET_MS: f64 = 5.0;
    #[cfg(debug_assertions)]
    const BUDGET_MS: f64 = 50.0;

    let mut props = BTreeMap::new();
    let mut required = Vec::new();
    for i in 0..50usize {
        let name = format!("field_{i:02}");
        if i % 3 == 0 {
            required.push(CValue::Str(name.clone()));
        }
        let schema_str = match i % 5 {
            0 => r#"{"type":"number","x-quantity":"length","x-unit":"mm","minimum":0,"maximum":100}"#,
            1 => r#"{"type":"number","x-quantity":"angle","x-unit":"deg"}"#,
            2 => r#"{"type":"integer","minimum":1,"maximum":1000}"#,
            3 => r#"{"type":"string","enum":["a","b","c","d"]}"#,
            _ => r#"{"type":"string","x-ref":"feature","x-selector":"single"}"#,
        };
        props.insert(name, parse(schema_str.as_bytes()).unwrap());
    }
    let mut root = BTreeMap::new();
    root.insert("type".to_string(), CValue::Str("object".to_string()));
    root.insert("additionalProperties".to_string(), CValue::Bool(false));
    root.insert("required".to_string(), CValue::Arr(required));
    root.insert("properties".to_string(), CValue::Obj(props));
    let schema = CValue::Obj(root);
    let cmd = CommandId::parse("bench.fifty_fields@1").unwrap();
    let cat = QuantityCatalog::geo_frame();

    // Warmup
    let warm = FormSpec::from_schema(cmd.clone(), &schema, &cat).expect("warmup");
    assert_eq!(warm.top_level_fields().len(), 50);
    assert!(warm.is_fully_supported());

    let mut samples_ms = Vec::with_capacity(9);
    for _ in 0..9 {
        let start = Instant::now();
        let spec = FormSpec::from_schema(cmd.clone(), &schema, &cat).unwrap();
        let _form = CommandForm::new(spec, cat.clone());
        samples_ms.push(start.elapsed().as_secs_f64() * 1_000.0);
    }
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let median_ms = samples_ms[samples_ms.len() / 2];
    assert!(
        median_ms < BUDGET_MS,
        "50-field form generation median {median_ms:.3} ms exceeded budget {BUDGET_MS:.1} ms (samples: {samples_ms:?})"
    );
}

// ------------------------------------------------------------------ Wave-2 Regression Tests (Major #1–#6, Minor #1–#3)

#[test]
fn regression_major1_nullable_error_and_map_colliding_keys_zero_duplicate_widget_ids() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light theme");
    let scale_ctx = PanelScaleContext::default();

    let schema = parse(
        br#"{
            "type": "object",
            "required": ["offset"],
            "properties": {
                "offset": {
                    "type": ["number", "null"],
                    "x-quantity": "length",
                    "x-unit": "mm",
                    "minimum": 0
                },
                "entries": {
                    "type": "object",
                    "additionalProperties": {
                        "type": "object",
                        "required": ["key", "val"],
                        "properties": {
                            "key": { "type": "string", "minLength": 1 },
                            "val": { "type": "integer", "minimum": 1 }
                        }
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let spec = FormSpec::from_schema(CommandId::parse("test.map_nullable@1").unwrap(), &schema, &cat).unwrap();
    assert!(spec.is_fully_supported());
    let mut form = CommandForm::new(spec, cat);

    // 1. Trigger validation error on a non-null `Nullable` quantity field!
    form.set_text("offset", "not-a-number").unwrap();

    // 2. Populate `Map` with hostile colliding keys ("", "0", "a/b", "a_b", ".", "..", "node") AND
    //    object values containing a property literally named `"key"` (plus an invalid integer to
    //    exercise map-entry inline error rendering).
    for (idx, k) in ["", "0", "a/b", "a_b", ".", "..", "node"].iter().enumerate() {
        let mut obj = BTreeMap::new();
        obj.insert("key".to_string(), FieldValue::Text(format!("label-{idx}")));
        obj.insert("val".to_string(), FieldValue::Integer(if idx == 2 { "0".to_string() } else { "5".to_string() }));
        form.set_map_entry("entries", *k, FieldValue::Object(obj)).unwrap();
    }

    let errs = form.validate(ui_en.as_ref(), None, None).expect_err("expected nullable + map validation errors");
    assert!(errs.iter().any(|e| e.path == "offset"));
    assert!(errs.iter().any(|e| e.path == "entries/a/b/val"));

    let mut host = DockHost::new(3);
    host.register(CommandForm::panel_decl(Arc::new(Mutex::new(form))).unwrap()).unwrap();
    let frame = render_panels_headless_with_l10n(&mut host, tokens, scale_ctx, ui_en, &PanelRenderOptions::default())
        .expect("render nullable + colliding map form");

    // ZERO duplicate widget IDs and 100% platform/inspection projection parity!
    frame.ax_tree.assert_no_duplicates().expect("zero DuplicateWidgetId on Nullable error + colliding Map keys");
    frame.ax_tree.verify_projection_parity().expect("projection parity");
    assert!(frame.ax_tree.get_str("viz.palette.form/test.map_nullable@1/offset").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/error/test.map_nullable@1/offset").is_some());
    // Map key labels live cleanly under auxiliary `ctrl/map_key/...` (never colliding with `key` property!).
    assert!(frame.ax_tree.get_str("viz.palette.form/ctrl/map_key/test.map_nullable@1/entries/0").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/ctrl/map_key/test.map_nullable@1/entries/6").is_some());
    // Colliding keys "a/b" (idx 2) and "a_b" (idx 3) get distinct scopes `e2_a_b` and `e3_a_b`!
    assert!(frame.ax_tree.get_str("viz.palette.form/test.map_nullable@1/entries/e2_a_b/key").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/test.map_nullable@1/entries/e3_a_b/key").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/error/test.map_nullable@1/entries/e2_a_b/val").is_some());
}

#[test]
fn regression_major2_union_req005_widget_id_parity_and_inline_error_visibility() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light theme");
    let scale_ctx = PanelScaleContext::default();

    let schema = parse(
        br#"{
            "type": "object",
            "required": ["scalar_choice", "obj_choice"],
            "properties": {
                "scalar_choice": {
                    "oneOf": [
                        { "title": "Length", "type": "number", "x-quantity": "length", "x-unit": "mm", "minimum": 0 },
                        { "title": "Tag", "type": "string", "minLength": 2 }
                    ]
                },
                "obj_choice": {
                    "oneOf": [
                        {
                            "title": "Structured",
                            "type": "object",
                            "required": ["sub"],
                            "properties": {
                                "sub": { "type": "integer", "minimum": 1 }
                            }
                        },
                        { "title": "Plain", "type": "string" }
                    ]
                }
            }
        }"#,
    )
    .unwrap();

    let spec = FormSpec::from_schema(CommandId::parse("test.union_ids@1").unwrap(), &schema, &cat).unwrap();
    assert!(spec.is_fully_supported());
    let mut form = CommandForm::new(spec, cat);

    // Mutate active variants directly (scalar union at "scalar_choice", object union child at "obj_choice/sub").
    form.set_text("scalar_choice", "-5").unwrap();
    form.set_text("obj_choice/sub", "0").unwrap();
    let errs = form.validate(ui_en.as_ref(), None, None).expect_err("expected union validation errors");
    assert!(errs.iter().any(|e| e.path == "scalar_choice"));
    assert!(errs.iter().any(|e| e.path == "obj_choice/sub"));

    assert_eq!(form.field_id_at("scalar_choice").unwrap(), "test.union_ids@1/scalar_choice");
    assert_eq!(form.field_id_at("obj_choice/sub").unwrap(), "test.union_ids@1/obj_choice/sub");

    let shared = Arc::new(Mutex::new(form.clone()));
    let mut host = DockHost::new(4);
    host.register(CommandForm::panel_decl(shared).unwrap()).unwrap();
    let frame =
        render_panels_headless_with_l10n(&mut host, tokens, scale_ctx, ui_en.clone(), &PanelRenderOptions::default())
            .expect("render union form");

    frame.ax_tree.assert_no_duplicates().expect("zero duplicates on Union form with errors");
    frame.ax_tree.verify_projection_parity().expect("projection parity");

    // REQ-005 parity: NO synthetic `/value` segment — exact `<panel>/<cmd>/<path>` IDs!
    let scalar_node = frame
        .ax_tree
        .get_str("viz.palette.form/test.union_ids@1/scalar_choice")
        .expect("scalar union widget must live at exact <panel>/<cmd>/scalar_choice");
    assert!(scalar_node.attrs.reason_code.is_some(), "scalar union inline error must carry reason_code");
    let sub_node = frame
        .ax_tree
        .get_str("viz.palette.form/test.union_ids@1/obj_choice/sub")
        .expect("object union child must live at exact <panel>/<cmd>/obj_choice/sub");
    assert!(sub_node.attrs.reason_code.is_some(), "object union child inline error must carry reason_code");
    assert!(frame.ax_tree.get_str("viz.palette.form/error/test.union_ids@1/scalar_choice").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/error/test.union_ids@1/obj_choice/sub").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/ctrl/variant/test.union_ids@1/scalar_choice").is_some());
    assert!(frame.ax_tree.get_str("viz.palette.form/ctrl/variant/test.union_ids@1/obj_choice").is_some());

    // Switch variants and confirm clean validation.
    form.set_union_variant("scalar_choice", 1).unwrap();
    form.set_text("scalar_choice", "ok").unwrap();
    form.set_text("obj_choice/sub", "7").unwrap();
    let valid_payload = form.validate(ui_en.as_ref(), None, None).expect("valid union submission");
    let CValue::Obj(pm) = valid_payload else { panic!("obj") };
    assert_eq!(pm.get("scalar_choice"), Some(&CValue::Str("ok".to_string())));
}

#[test]
fn regression_major3_and_minor1_nbsp_ambiguity_and_decimal_out_of_range_classification() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let ui_de = load_palette_ui_text("de");
    let ui_fr = load_palette_ui_text("fr");

    let schema = parse(
        br#"{
            "type": "object",
            "required": ["d"],
            "properties": {
                "d": { "type": "number", "x-quantity": "length", "x-unit": "mm" }
            }
        }"#,
    )
    .unwrap();
    let spec = FormSpec::from_schema(CommandId::parse("test.nbsp_range@1").unwrap(), &schema, &cat).unwrap();
    let mut form = CommandForm::new(spec, cat);

    // Narrow NBSP (`U+202F`) passes in `fr` and classifies as `AmbiguousNumber` in `en`/`de`.
    form.set_text("d", "1\u{202f}234,5").unwrap();
    assert!(form.validate(ui_fr.as_ref(), None, None).is_ok(), "fr must accept narrow NBSP grouping");
    for ui in [&ui_en, &ui_de] {
        let errs = form.validate(ui.as_ref(), None, None).expect_err("non-fr must reject U+202F");
        assert_eq!(errs[0].kind, FormValidationKind::AmbiguousNumber);
    }

    // Regular NBSP (`U+00A0`) classifies as `AmbiguousNumber` across `fr`/`en`/`de`.
    form.set_text("d", "1\u{00a0}234,5").unwrap();
    for ui in [&ui_fr, &ui_en, &ui_de] {
        let errs = form.validate(ui.as_ref(), None, None).expect_err("must reject U+00A0 as AmbiguousNumber");
        assert_eq!(errs[0].kind, FormValidationKind::AmbiguousNumber);
    }

    // NBSP inside exponent classifies as `InvalidDecimal` (not AmbiguousNumber).
    form.set_text("d", "1e\u{202f}2").unwrap();
    let exp_errs = form.validate(ui_fr.as_ref(), None, None).expect_err("exponent NBSP must fail");
    assert_eq!(exp_errs[0].kind, FormValidationKind::InvalidDecimal);

    // Minor #1: exponent > 400, exponent < -400, and > 64 sig digits classify as `DecimalOutOfRange`!
    let sixty_five_digits = format!("1{}", "0".repeat(64));
    for raw in ["1e401", "1e-401", sixty_five_digits.as_str()] {
        form.set_text("d", raw).unwrap();
        let errs = form.validate(ui_en.as_ref(), None, None).expect_err("must fail CORE.BUS.UNIT range");
        assert_eq!(
            errs[0].kind,
            FormValidationKind::DecimalOutOfRange,
            "expected DecimalOutOfRange for {raw:?}, got {:?}",
            errs[0].kind
        );
    }
}

#[test]
fn regression_major4_fractional_defaults_and_quantity_default_units_are_locale_invariant() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let ui_de = load_palette_ui_text("de");
    let ui_fr = load_palette_ui_text("fr");
    let ui_ja = load_palette_ui_text("ja");

    let schema = parse(
        br#"{
            "type": "object",
            "required": ["scale", "ratio", "tol_si", "tol_zero", "tol_obj"],
            "properties": {
                "scale": { "type": "number", "default": 0.5 },
                "ratio": { "type": "number", "default": 1.234 },
                "tol_si": { "type": "number", "x-quantity": "length", "x-unit": "mm", "default": 0.005 },
                "tol_zero": { "type": "number", "x-quantity": "length", "x-unit": "mm", "default": 0 },
                "tol_obj": {
                    "type": "number",
                    "x-quantity": "length",
                    "x-unit": "mm",
                    "default": { "unit": "mm", "value": "1.234" }
                }
            }
        }"#,
    )
    .unwrap();

    let spec = FormSpec::from_schema(CommandId::parse("test.defaults@1").unwrap(), &schema, &cat).unwrap();
    // User prefers inches — MUST NOT corrupt non-zero SI default `0.005` (`m`) or object default `"mm"`!
    let prefs = DisplayUnitPrefs::new().with_unit("length", "in");
    let mut form = CommandForm::with_options(spec, cat, prefs, FormPrincipalPolicy::Human);

    let p_en = to_canonical_bytes(&form.validate(ui_en.as_ref(), None, None).expect("en defaults")).unwrap();
    let p_de = to_canonical_bytes(&form.validate(ui_de.as_ref(), None, None).expect("de defaults")).unwrap();
    let p_fr = to_canonical_bytes(&form.validate(ui_fr.as_ref(), None, None).expect("fr defaults")).unwrap();
    let p_ja = to_canonical_bytes(&form.validate(ui_ja.as_ref(), None, None).expect("ja defaults")).unwrap();

    assert_eq!(p_de, p_en, "German untouched defaults must be byte-identical to English (no 1,000x corruption!)");
    assert_eq!(p_fr, p_en, "French untouched defaults must be byte-identical to English");
    assert_eq!(p_ja, p_en, "Japanese untouched defaults must be byte-identical to English");
    assert_eq!(
        std::str::from_utf8(&p_en).unwrap(),
        r#"{"ratio":1.234,"scale":0.5,"tol_obj":{"unit":"mm","value":"1.234"},"tol_si":{"unit":"m","value":"0.005"},"tol_zero":{"unit":"in","value":"0"}}"#
    );

    // Rendering untouched defaults in German displays German decimal commas (`0,5` / `1,234`).
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light theme");
    let mut host = DockHost::new(5);
    host.register(CommandForm::panel_decl(Arc::new(Mutex::new(form.clone()))).unwrap()).unwrap();
    let frame_de = render_panels_headless_with_l10n(
        &mut host,
        tokens,
        PanelScaleContext::default(),
        ui_de.clone(),
        &PanelRenderOptions::default(),
    )
    .expect("render de defaults");
    assert_eq!(
        frame_de.ax_tree.get_str("viz.palette.form/test.defaults@1/scale").and_then(|n| n.value.as_deref()),
        Some("0,5")
    );
    assert_eq!(
        frame_de.ax_tree.get_str("viz.palette.form/test.defaults@1/tol_obj").and_then(|n| n.value.as_deref()),
        Some("1,234")
    );

    // Once the user edits `scale` to `"0.5"` in German locale, strict locale parsing applies again!
    form.set_text("scale", "0.5").unwrap();
    let errs = form.validate(ui_de.as_ref(), None, None).expect_err("user-typed 0.5 in de must reject");
    assert_eq!(errs[0].kind, FormValidationKind::AmbiguousNumber);
}

#[test]
fn regression_major5_multiple_of_enforced_locally_with_zero_bus_calls() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let (port, calls) = RecordingBusPort::ok();
    let mut bus = ShellBus::new(Box::new(port));

    let schema = parse(
        br#"{
            "type": "object",
            "required": ["steps", "ratio", "step_len", "inch_len"],
            "properties": {
                "steps": { "type": "integer", "multipleOf": 5 },
                "ratio": { "type": "number", "multipleOf": 0.5 },
                "step_len": { "type": "number", "x-quantity": "length", "x-unit": "mm", "multipleOf": 0.0005 },
                "inch_len": { "type": "number", "x-quantity": "length", "x-unit": "in", "multipleOf": 0.001 }
            }
        }"#,
    )
    .unwrap();
    let spec = FormSpec::from_schema(CommandId::parse("test.multiples@1").unwrap(), &schema, &cat).unwrap();
    assert!(spec.is_fully_supported());
    let mut form = CommandForm::new(spec, cat);

    // Non-multiples MUST fail locally with OutOfBounds and 0 bus calls!
    form.set_text("steps", "14").unwrap();
    form.set_text("ratio", "0.7").unwrap();
    form.set_text("step_len", "12.3").unwrap(); // 0.0123 m is not a multiple of 0.0005 m
    form.set_text("inch_len", "1").unwrap(); // 0.0254 m is not a multiple of 0.001 m
    let bad = form.submit(&mut bus, ui_en.as_ref(), None, None);
    assert!(calls.lock().unwrap().is_empty(), "non-multiples must make 0 bus calls");
    let FormSubmitOutcome::ValidationFailed(errs) = bad else {
        panic!("expected ValidationFailed, got {bad:?}");
    };
    assert_eq!(errs.len(), 4);
    assert!(errs.iter().all(|e| e.kind == FormValidationKind::OutOfBounds));

    // Exact multiples (including 0.5 mm in SI metres and 5 in = 0.127 m) MUST pass!
    form.set_text("steps", "15").unwrap();
    form.set_text("ratio", "0.5").unwrap();
    form.set_text("step_len", "12.500").unwrap(); // exact 25 * 0.0005 m, trailing zeros preserved!
    form.set_text("inch_len", "5").unwrap(); // 5 in = 0.127 m = 127 * 0.001 m!
    let ok = form.submit(&mut bus, ui_en.as_ref(), None, None);
    assert!(matches!(ok, FormSubmitOutcome::Submitted(_)), "exact multiples must pass: {ok:?}");
    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    let CValue::Obj(ref pm) = recorded[0].1 else { panic!("obj") };
    let CValue::Obj(ref sl) = pm.get("step_len").unwrap() else { panic!("lit") };
    assert_eq!(sl.get("value"), Some(&CValue::Str("12.500".to_string())));
}

#[test]
fn regression_major6_and_minor2_minor3_blind_spots_ref_allof_if_bus_code_and_array_label() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let cmd = CommandId::parse("test.audit@1").unwrap();

    // 1. All Major #6 falsifiability blind spots MUST emit UnsupportedConstruct findings!
    let blind_spots: &[(&str, &str)] = &[
        ("unevaluatedProperties $dynamicRef", r##"{"type":"object","unevaluatedProperties":{"$dynamicRef":"#x"}}"##),
        (
            "unevaluatedItems unknown keyword",
            r#"{"type":"array","items":{"type":"string"},"unevaluatedItems":{"x-bogus":1}}"#,
        ),
        ("propertyNames unknown format", r#"{"type":"object","propertyNames":{"format":"email"}}"#),
        (
            "x-selector:list items $dynamicRef",
            r##"{"type":"object","properties":{"refs":{"type":"array","x-selector":"list","items":{"type":"string","x-ref":"element","$dynamicRef":"#x"}}}}"##,
        ),
        (
            "non-object not $dynamicRef",
            r##"{"type":"object","properties":{"s":{"type":"string","not":{"$dynamicRef":"#x"}}}}"##,
        ),
        (
            "non-object if unknown keyword",
            r#"{"type":"object","properties":{"n":{"type":"number","if":{"x-bogus":1}}}}"#,
        ),
        (
            "unreferenced $defs $dynamicRef",
            r##"{"type":"object","$defs":{"unused":{"$dynamicRef":"#x"}},"properties":{"a":{"type":"string"}}}"##,
        ),
        (
            "contentSchema unknown keyword",
            r#"{"type":"object","properties":{"s":{"type":"string","contentSchema":{"x-bogus":1}}}}"#,
        ),
        ("non-positive multipleOf", r#"{"type":"object","properties":{"n":{"type":"number","multipleOf":0}}}"#),
    ];
    for (label, raw) in blind_spots {
        let val = parse(raw.as_bytes()).expect("parse blind-spot schema");
        let spec = FormSpec::from_schema(cmd.clone(), &val, &cat).expect("compile blind-spot schema");
        assert!(!spec.is_fully_supported(), "blind spot {label:?} MUST produce an UnsupportedConstruct finding");
    }

    // 2. `$ref` sibling merge & nested `allOf` bound tightening (never drop target properties or loosen bounds!).
    let merged_schema = parse(
        br##"{
            "type": "object",
            "$defs": {
                "base_obj": {
                    "type": "object",
                    "required": ["a"],
                    "properties": {
                        "a": { "type": "integer", "minimum": 10, "maximum": 100 }
                    }
                }
            },
            "allOf": [
                {
                    "allOf": [
                        {
                            "$ref": "#/$defs/base_obj",
                            "required": ["b"],
                            "properties": {
                                "a": { "minimum": 5, "maximum": 20 },
                                "b": { "type": "string" }
                            }
                        }
                    ]
                }
            ]
        }"##,
    )
    .unwrap();
    let merged_spec = FormSpec::from_schema(cmd.clone(), &merged_schema, &cat).unwrap();
    assert!(merged_spec.is_fully_supported());
    let mut merged_form = CommandForm::new(merged_spec, cat.clone());
    merged_form.set_text("b", "ok").unwrap();
    merged_form.set_text("a", "7").unwrap(); // violates stricter minimum: 10 (from $ref target, NOT loosened to 5!)
    assert!(merged_form.validate(ui_en.as_ref(), None, None).is_err(), "minimum: 10 must not be loosened to 5");
    merged_form.set_text("a", "25").unwrap(); // violates stricter maximum: 20 (from sibling, NOT loosened to 100!)
    assert!(merged_form.validate(ui_en.as_ref(), None, None).is_err(), "maximum: 20 must not be loosened to 100");
    merged_form.set_text("a", "15").unwrap();
    assert!(merged_form.validate(ui_en.as_ref(), None, None).is_ok());

    // 3. `simple_if_matches`: handles `enum`, `required`, and defers unmodeled keywords (`minimum`) without false rejection.
    let if_enum_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "mode": { "enum": ["a", "b", "c"] },
                "extra": { "type": "string" }
            },
            "if": { "required": ["mode"], "properties": { "mode": { "enum": ["a", "b"] } } },
            "then": { "required": ["extra"] }
        }"#,
    )
    .unwrap();
    let mut f_if_enum =
        CommandForm::new(FormSpec::from_schema(cmd.clone(), &if_enum_schema, &cat).unwrap(), cat.clone());
    f_if_enum.set_enum_index("mode", 2).unwrap(); // "c" -> if is false -> extra NOT required!
    assert!(f_if_enum.validate(ui_en.as_ref(), None, None).is_ok());
    f_if_enum.set_enum_index("mode", 0).unwrap(); // "a" -> if is true -> extra IS required!
    assert!(f_if_enum.validate(ui_en.as_ref(), None, None).is_err());

    let if_unmodeled_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "count": { "type": "integer" },
                "reason": { "type": "string" }
            },
            "if": { "properties": { "count": { "minimum": 10 } } },
            "then": { "required": ["reason"] }
        }"#,
    )
    .unwrap();
    let mut f_unmodeled =
        CommandForm::new(FormSpec::from_schema(cmd.clone(), &if_unmodeled_schema, &cat).unwrap(), cat.clone());
    f_unmodeled.set_text("count", "1").unwrap(); // count=1 does NOT meet minimum:10 -> must NOT falsely reject locally!
    assert!(f_unmodeled.validate(ui_en.as_ref(), None, None).is_ok());

    // 4. Minor #2: `apply_bus_envelope` records wire `ErrorCode::as_str()` (not Debug enum formatting).
    let wire_env = Envelope::failed(cmd.as_str(), ErrorCode::from_wire("validation"), "bad field", None);
    let bus_err = f_unmodeled.apply_bus_envelope(&wire_env, ui_en.as_ref()).expect("bus error");
    assert!(
        matches!(bus_err.kind, FormValidationKind::BusRejected { ref code, .. } if code == "validation"),
        "Minor #2: expected wire ErrorCode \"validation\", got {:?}",
        bus_err.kind
    );

    // 5. Minor #3: repeatable primitive array `item_spec.fallback_label` uses property name (not command name).
    let arr_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "feature_tags": { "type": "array", "items": { "type": "string" } }
            }
        }"#,
    )
    .unwrap();
    let arr_spec = FormSpec::from_schema(cmd, &arr_schema, &cat).unwrap();
    let FieldKind::Array { item_spec: Some(item), .. } = &arr_spec.top_level_fields()[0].kind else {
        panic!("expected repeatable array");
    };
    assert_eq!(item.fallback_label, "Feature Tags");
}

#[test]
fn regression_w3_major2_multiple_of_exact_fid_bus_parity_and_allof() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let cmd = CommandId::parse("test.w3_mult@1").unwrap();

    // 1. All 8 Wave-2 Challenger targeted counterexamples for Quantity & Number!
    let qty_cases: &[(&str, &str, &str, &str, f64, bool)] = &[
        ("180 deg / PI", "angle", "deg", "180", std::f64::consts::PI, true),
        ("90 deg / FRAC_PI_2", "angle", "deg", "90", std::f64::consts::FRAC_PI_2, true),
        ("2^53+1 m / 3", "length", "m", "9007199254740993", 3.0, false),
        ("(2^53+1) mm / 0.003", "length", "mm", "9007199254740993", 0.003, false),
        ("1+1e-17 m / 0.5", "length", "m", "1.00000000000000001", 0.5, true),
        ("18-digit m / 3", "length", "m", "123456789012345678", 3.0, false),
    ];
    for &(label, qkind, unit, val_str, mult, expected_ok) in qty_cases {
        let raw = format!(
            r#"{{"type":"object","required":["q"],"properties":{{"q":{{"type":"number","x-quantity":"{qkind}","x-unit":"{unit}","multipleOf":{mult:?}}}}}}}"#
        );
        let schema = parse(raw.as_bytes()).expect("parse qty schema");
        let spec = FormSpec::from_schema(cmd.clone(), &schema, &cat).expect("compile");
        let mut form = CommandForm::new(spec, cat.clone());
        form.set_unit("q", unit).unwrap();
        form.set_text("q", val_str).unwrap();
        let res = form.validate(ui_en.as_ref(), None, None);
        assert_eq!(res.is_ok(), expected_ok, "Quantity case {label:?} mismatch: got {res:?}");
        if let Ok(CValue::Obj(payload)) = res {
            // REQ-002 sacred: authored wire string MUST remain byte-for-byte untouched!
            let CValue::Obj(ref lit) = payload["q"] else { panic!("literal obj") };
            assert_eq!(lit.get("value"), Some(&CValue::Str(val_str.to_string())));
            assert_eq!(lit.get("unit"), Some(&CValue::Str(unit.to_string())));
        }
    }

    let num_cases: &[(&str, &str, f64, bool)] = &[
        ("Number 2^53+1 / 3", "9007199254740993", 3.0, false),
        ("Number 1+1e-17 / 0.5", "1.00000000000000001", 0.5, true),
    ];
    for &(label, val_str, mult, expected_ok) in num_cases {
        let raw = format!(
            r#"{{"type":"object","required":["n"],"properties":{{"n":{{"type":"number","multipleOf":{mult:?}}}}}}}"#
        );
        let schema = parse(raw.as_bytes()).expect("parse num schema");
        let spec = FormSpec::from_schema(cmd.clone(), &schema, &cat).expect("compile");
        let mut form = CommandForm::new(spec, cat.clone());
        form.set_text("n", val_str).unwrap();
        let res = form.validate(ui_en.as_ref(), None, None);
        assert_eq!(res.is_ok(), expected_ok, "Number case {label:?} mismatch: got {res:?}");
    }

    // 2. `allOf` combining multiple `multipleOf` constraints MUST enforce EVERY multipleOf!
    let allof_schema = parse(
        br#"{
            "type": "object",
            "required": ["n_int", "n_num", "q_len"],
            "properties": {
                "n_int": {
                    "type": "integer",
                    "allOf": [{"multipleOf": 2}, {"multipleOf": 3}]
                },
                "n_num": {
                    "type": "number",
                    "allOf": [{"multipleOf": 2}, {"multipleOf": 3}]
                },
                "q_len": {
                    "type": "number",
                    "x-quantity": "length",
                    "x-unit": "m",
                    "allOf": [{"multipleOf": 2}, {"multipleOf": 3}]
                }
            }
        }"#,
    )
    .unwrap();
    let allof_spec = FormSpec::from_schema(cmd, &allof_schema, &cat).unwrap();
    assert!(allof_spec.is_fully_supported());
    let mut form = CommandForm::new(allof_spec, cat);
    // 3 satisfies `multipleOf: 3` ONLY, violating `multipleOf: 2`!
    form.set_text("n_int", "3").unwrap();
    form.set_text("n_num", "3").unwrap();
    form.set_text("q_len", "3").unwrap();
    let errs = form.validate(ui_en.as_ref(), None, None).expect_err("3 must fail allOf [2, 3]");
    assert_eq!(errs.len(), 3);
    assert!(errs.iter().all(|e| e.kind == FormValidationKind::OutOfBounds));

    // 4 satisfies `multipleOf: 2` ONLY, violating `multipleOf: 3`!
    form.set_text("n_int", "4").unwrap();
    form.set_text("n_num", "4").unwrap();
    form.set_text("q_len", "4").unwrap();
    let errs2 = form.validate(ui_en.as_ref(), None, None).expect_err("4 must fail allOf [2, 3]");
    assert_eq!(errs2.len(), 3);

    // 6 satisfies BOTH 2 and 3!
    form.set_text("n_int", "6").unwrap();
    form.set_text("n_num", "6").unwrap();
    form.set_text("q_len", "6").unwrap();
    assert!(form.validate(ui_en.as_ref(), None, None).is_ok());
}

#[test]
fn regression_w3_major3_bare_string_quantity_default_and_anyof_oneof_nullable_default() {
    let cat = QuantityCatalog::geo_frame();
    let schema = parse(
        br#"{
            "type": "object",
            "required": ["q_str_default", "q_str_no_xunit", "q_str_zero", "null_anyof", "null_oneof_qty", "null_explicit"],
            "properties": {
                "q_str_default": { "type": "number", "x-quantity": "length", "x-unit": "mm", "default": "1.234" },
                "q_str_no_xunit": { "type": "number", "x-quantity": "length", "default": "0.25" },
                "q_str_zero": { "type": "number", "x-quantity": "length", "x-unit": "mm", "default": "0" },
                "null_anyof": {
                    "anyOf": [{ "type": "number" }, { "type": "null" }],
                    "default": 0.5
                },
                "null_oneof_qty": {
                    "oneOf": [
                        { "type": "null" },
                        { "type": "number", "x-quantity": "length", "x-unit": "mm" }
                    ],
                    "default": "2.5"
                },
                "null_explicit": {
                    "anyOf": [{ "type": "number" }, { "type": "null" }],
                    "default": null
                }
            }
        }"#,
    )
    .unwrap();
    let spec = FormSpec::from_schema(CommandId::parse("test.w3_defaults@1").unwrap(), &schema, &cat).unwrap();
    assert!(spec.is_fully_supported());

    let cases = [("en", "mm"), ("de", "in"), ("fr", "ft"), ("ja", "um")];
    for (lang, pref_unit) in cases {
        let ui = load_palette_ui_text(lang);
        let prefs = DisplayUnitPrefs::new().with_unit("length", pref_unit);
        let mut form = CommandForm::with_options(spec.clone(), cat.clone(), prefs, FormPrincipalPolicy::Human);
        let payload = form.validate(ui.as_ref(), None, None).expect("untouched defaults must validate cleanly");
        let CValue::Obj(ref m) = payload else { panic!("obj") };

        // Bare string non-zero defaults MUST NEVER rescale under DisplayUnitPrefs!
        assert_eq!(
            to_canonical_bytes(&m["q_str_default"]).unwrap(),
            br#"{"unit":"mm","value":"1.234"}"#,
            "locale={lang} pref={pref_unit}: q_str_default rescaled!"
        );
        assert_eq!(
            to_canonical_bytes(&m["q_str_no_xunit"]).unwrap(),
            br#"{"unit":"m","value":"0.25"}"#,
            "locale={lang} pref={pref_unit}: q_str_no_xunit rescaled!"
        );
        // Zero bare string default is physically invariant across multiplicative units.
        assert_eq!(
            to_canonical_bytes(&m["q_str_zero"]).unwrap(),
            format!(r#"{{"unit":"{pref_unit}","value":"0"}}"#).as_bytes(),
            "locale={lang} pref={pref_unit}: q_str_zero"
        );
        // Outer non-null default on anyOf/oneOf nullable MUST be preserved across all locales!
        assert_eq!(m.get("null_anyof"), Some(&CValue::Num(0.5)), "locale={lang}: null_anyof lost default 0.5");
        assert_eq!(
            to_canonical_bytes(&m["null_oneof_qty"]).unwrap(),
            br#"{"unit":"mm","value":"2.5"}"#,
            "locale={lang} pref={pref_unit}: null_oneof_qty lost/rescaled default"
        );
        assert_eq!(m.get("null_explicit"), Some(&CValue::Null), "locale={lang}: null_explicit must stay null");
    }
}

#[test]
fn regression_w3_minors_4_5_6_and_reviewer_minor3() {
    let cat = QuantityCatalog::geo_frame();
    let ui_en = load_palette_ui_text("en");
    let bundle = TokenBundle::load_from_dir(&repo_root().join("design/tokens")).expect("tokens");
    let tokens = bundle.theme(ThemeId::Light).expect("light theme");

    // 1. Minor #4: Array-of-Object item-level validation error at `items/0` MUST render in AxTree!
    let arr_obj_schema = parse(
        br#"{
            "type": "object",
            "required": ["items"],
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "minProperties": 1,
                        "properties": {
                            "opt": { "type": "string" }
                        }
                    }
                }
            }
        }"#,
    )
    .unwrap();
    let arr_spec =
        FormSpec::from_schema(CommandId::parse("test.arr_obj_err@1").unwrap(), &arr_obj_schema, &cat).unwrap();
    let mut arr_form = CommandForm::new(arr_spec, cat.clone());
    arr_form.add_array_item("items").unwrap();
    let errs = arr_form.validate(ui_en.as_ref(), None, None).expect_err("empty item must fail minProperties: 1");
    assert!(errs.iter().any(|e| e.path == "items/0"), "expected error at items/0, got {errs:?}");
    let mut host = DockHost::new(5);
    host.register(CommandForm::panel_decl(Arc::new(Mutex::new(arr_form))).unwrap()).unwrap();
    let frame = render_panels_headless_with_l10n(
        &mut host,
        tokens,
        PanelScaleContext::default(),
        ui_en.clone(),
        &PanelRenderOptions::default(),
    )
    .expect("render array-of-object error");
    assert!(frame.ax_tree.assert_no_duplicates().is_ok());
    assert!(
        frame.ax_tree.get_str("viz.palette.form/error/test.arr_obj_err@1/items/0").is_some(),
        "Minor #4: item-level error at items/0 MUST render in AxTree"
    );

    // 2. Minor #5: Colliding sanitized sibling Object property names (`"a/b"` & `"a_b"`, `"."`/`".."`/`"node"`)
    //    MUST NOT trigger `DuplicateWidgetId` and MUST preserve unique sibling IDs verbatim!
    let collide_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "a/b": { "type": "string" },
                "a_b": { "type": "string" },
                "a_b_k1": { "type": "string" },
                ".": { "type": "string" },
                "..": { "type": "string" },
                "node": { "type": "string" },
                "nested": {
                    "type": "object",
                    "properties": {
                        "x/y": { "type": "string" },
                        "x_y": { "type": "string" }
                    }
                }
            }
        }"#,
    )
    .unwrap();
    let collide_spec =
        FormSpec::from_schema(CommandId::parse("test.collide_props@1").unwrap(), &collide_schema, &cat).unwrap();
    assert!(collide_spec.is_fully_supported());
    let collide_form = CommandForm::new(collide_spec, cat.clone());
    let mut host2 = DockHost::new(5);
    host2.register(CommandForm::panel_decl(Arc::new(Mutex::new(collide_form))).unwrap()).unwrap();
    let frame2 = render_panels_headless_with_l10n(
        &mut host2,
        tokens,
        PanelScaleContext::default(),
        ui_en.clone(),
        &PanelRenderOptions::default(),
    )
    .expect("Minor #5: colliding sibling property names must render with zero DuplicateWidgetId");
    assert!(frame2.ax_tree.assert_no_duplicates().is_ok());
    assert!(
        frame2.ax_tree.get_str("viz.palette.form/test.collide_props@1/a_b_k1").is_some(),
        "unique sibling a_b_k1 must preserve its exact widget ID"
    );

    // 3. Minor #6: Valid JSON Schema 2020-12 `"else": false`, `"not": false`, `"dependentSchemas": {"x": false}`,
    //    and `"contains": false` MUST NOT emit `UnsupportedConstruct`!
    let bool_false_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "mode": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" }, "contains": false, "minContains": 0 }
            },
            "if": { "properties": { "mode": { "const": "ok" } }, "required": ["mode"] },
            "then": { "required": ["mode"] },
            "else": false,
            "not": false,
            "dependentSchemas": { "forbidden_key": false }
        }"#,
    )
    .unwrap();
    let bf_spec =
        FormSpec::from_schema(CommandId::parse("test.bool_false@1").unwrap(), &bool_false_schema, &cat).unwrap();
    assert!(
        bf_spec.is_fully_supported(),
        "Minor #6: valid 2020-12 false subschemas must be supported, got {:?}",
        bf_spec.unsupported_constructs()
    );

    // 4. Reviewer Minor #3: `simple_if_matches` returns `None` early on `x-quantity` property
    //    sub-schemas even when `const`/`enum` also appears in alphabetical order before `x-quantity`.
    let qty_if_schema = parse(
        br#"{
            "type": "object",
            "properties": {
                "len": { "type": "number", "x-quantity": "length", "x-unit": "mm" },
                "fallback": { "type": "string" }
            },
            "if": {
                "properties": {
                    "len": { "const": 0.01, "x-quantity": "length" }
                }
            },
            "else": { "required": ["fallback"] }
        }"#,
    )
    .unwrap();
    let qty_if_spec = FormSpec::from_schema(CommandId::parse("test.qty_if@1").unwrap(), &qty_if_schema, &cat).unwrap();
    let mut qty_if_form = CommandForm::new(qty_if_spec, cat);
    qty_if_form.set_text("len", "10").unwrap(); // 10 mm == 0.01 m -> if matches in fid-bus -> fallback NOT required!
    assert!(
        qty_if_form.validate(ui_en.as_ref(), None, None).is_ok(),
        "Reviewer Minor #3: x-quantity inside if must defer to fid-bus instead of falsely firing else.required"
    );
}
