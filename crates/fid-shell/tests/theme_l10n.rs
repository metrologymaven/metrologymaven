//! Acceptance and boundary verification suite for `VIZ.SHELL.THEME.L10N` (`REQ-001`..`REQ-005`,
//! `AC-2`, `AC-4`, `AC-5`, `I18N.LOCALE` parity, `C6` bidi/control sanitization, hostile bounds,
//! `WidgetId`/`panels.json` locale invariance, and `< 1 µs` cached lookup performance sanity).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_num::fmt::{format as kernel_format, FormatSpec, FormatterId, Precision, Unit};
use fid_shell::{
    bidi_isolate_for_shaping, export_audit_matrix_with_l10n, render_panels_headless_with_l10n,
    theme::scale::MATRIX_SCALES, A11yExportFormat, Args, Catalog, CatalogSet, CatalogUiText, DockArea, DockHost,
    EvaluationBasis, KernelFormattedValue, LanguageSetting, LanguageTag, LocaleRules, MessageId, OsScaleFactor,
    PanelDecl, PanelHost as _, PanelId, PanelRenderOptions, PanelScaleContext, RgbaCanvas, ScriptFontTable, ShellError,
    TextDirection, ThemeId, ThemeRuntime, ThemeSetting, TokenBundle, TokenPackage, UiNumber, UiStyleToken, UiText as _,
    UntrustedText, DEFAULT_LOCALE_RELEASE, DEMO_PANEL_RESULTS, DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
    DIAG_MISSING_MESSAGE, MAX_CATALOG_BYTES, MAX_VIEWPORT_DIM,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn l10n_fixtures_dir() -> PathBuf {
    repo_root().join("fixtures/viz/l10n")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-l10n-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------ AC-2: German UI Numbers vs Verbatim Kernel Records

#[test]
fn ac2_german_status_bar_point_count_grouped_and_kernel_deviation_verbatim() {
    let dir = l10n_fixtures_dir();
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load l10n catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts.json");

    let de_tag = LanguageTag::parse("de").expect("de tag");
    let de_ui = Arc::new(CatalogUiText::new(Arc::clone(&catalogs), de_tag, fonts));

    // Real kernel-formatted deviation produced by KRN.NUM.FMT (`fmt.length@1`, mm, 4 decimals).
    let dev_spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let dev_reported = kernel_format(-0.000_012, &dev_spec).expect("kernel format -0.0120 mm");
    assert_eq!(dev_reported.value, "-0.0120");
    let dev_value = KernelFormattedValue::from_reported(&dev_reported);

    let bore_reported = kernel_format(0.012, &dev_spec).expect("kernel format 12.0000 mm");
    assert_eq!(bore_reported.value, "12.0000");

    // Direct AC-2 check: point count 1234567 -> "1.234.567", deviation -> exact kernel string "-0.0120".
    assert_eq!(de_ui.format_ui_number(UiNumber::Count(1_234_567)), "1.234.567");
    assert_eq!(dev_value.as_str(), "-0.0120");

    // End-to-end panel rendering in German UI.
    let mut host = DockHost::new(1);
    let pid = PanelId::parse("viz.status_bar_ac2").unwrap();
    let msg_pts = MessageId::parse("shell.status_bar.points").unwrap();
    let msg_dev = MessageId::parse("shell.status_bar.deviation").unwrap();
    let dev_for_panel = dev_reported.clone();
    let bore_for_panel = bore_reported.clone();

    host.register(PanelDecl {
        id: pid.clone(),
        owning_crate: "fid-shell".to_string(),
        title: MessageId::parse("panel.viz.results.title").unwrap(),
        default_area: DockArea::Bottom,
        is_viewport: false,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            let pts_args = Args::new().with_ui_number("count", UiNumber::Count(1_234_567));
            let pts_text = ui.message(&msg_pts, &pts_args);
            ui.text("points", pts_text, UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase);

            let kv_dev = ui.format_record(&dev_for_panel);
            let dev_args = Args::new().with_kernel_value("value", kv_dev.clone());
            let dev_text = ui.message(&msg_dev, &dev_args);
            ui.text("deviation_chip", dev_text, UiStyleToken::TextValueMeasured, UiStyleToken::SurfaceBase);

            ui.ax_value_of_record(
                "deviation_vor",
                UntrustedText::from_content("Position B"),
                kv_dev,
                EvaluationBasis::Points,
                "char-pos-b",
                None,
            );
            ui.ax_value_of_record(
                "bore_vor",
                UntrustedText::from_content("Bore Dia"),
                &bore_for_panel,
                EvaluationBasis::Points,
                "char-bore-1",
                None,
            );
        }),
    })
    .unwrap();

    let nodes = host.render_panel_with_l10n(&pid, PanelScaleContext::default(), Arc::clone(&de_ui) as _).unwrap();
    assert_eq!(nodes[0].label, "Punkte: 1.234.567", "German point count must show 1.234.567");
    assert_eq!(nodes[1].label, "Abweichung: -0.0120", "German deviation must preserve verbatim kernel string -0.0120");
    assert_eq!(nodes[2].ax.value.as_deref(), Some("-0.0120"));
    assert_eq!(nodes[3].ax.value.as_deref(), Some("12.0000"));
    assert!(de_ui.diagnostics().is_empty(), "expected zero diagnostics for complete German keys");
}

// ------------------------------------------------------------------ AC-4: Missing Message in Pseudo-Locale

#[test]
fn ac4_missing_message_in_pseudo_locale_renders_fallback_and_records_diagnostic() {
    let dir = l10n_fixtures_dir();
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let pseudo_tag = LanguageTag::pseudo();
    let pseudo_ui = Arc::new(CatalogUiText::new(Arc::clone(&catalogs), pseudo_tag, fonts));

    // `shell.l10n.fallback_probe` exists in `catalog-en.json` and is intentionally absent from `catalog-pseudo.json`.
    let probe_id = MessageId::parse("shell.l10n.fallback_probe").unwrap();
    // `panel.unknown.totally_missing` exists in NO catalog at all.
    let unknown_id = MessageId::parse("panel.unknown.totally_missing").unwrap();
    let present_id = MessageId::parse("panel.viz.tree.title").unwrap();

    let mut host = DockHost::new(2);
    let pid = PanelId::parse("viz.l10n_probe").unwrap();
    let p_id = probe_id.clone();
    let u_id = unknown_id.clone();
    let ok_id = present_id.clone();
    host.register(PanelDecl {
        id: pid.clone(),
        owning_crate: "fid-shell".to_string(),
        title: present_id,
        default_area: DockArea::Center,
        is_viewport: true,
        redact_in_capture: false,
        render: Box::new(move |ui| {
            ui.heading("ok_hdr", ok_id.clone(), None);
            ui.text("fallback_en", p_id.clone(), UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase);
            ui.text("fallback_id", u_id.clone(), UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase);
        }),
    })
    .unwrap();

    // Frame renders cleanly without error or panic (REQ-005).
    let nodes = host
        .render_panel_with_l10n(&pid, PanelScaleContext::default(), Arc::clone(&pseudo_ui) as _)
        .expect("frame must render even with missing messages");
    assert!(nodes[0].label.starts_with('[') && nodes[0].label.contains("~~~"), "present key uses pseudo text");
    assert_eq!(nodes[1].label, "Fallback Probe Ready", "missing key in pseudo falls back to English text");
    assert_eq!(nodes[2].label, "[panel.unknown.totally_missing]", "totally unknown key renders deterministic fallback");

    // Verify AxTree also builds cleanly with non-empty accessible names!
    let ax = host
        .build_ax_tree_with_l10n(
            PanelScaleContext::default(),
            Arc::clone(&pseudo_ui) as _,
            None,
            &Default::default(),
            fid_shell::AxBounds::ZERO,
        )
        .expect("AxTree builds cleanly on missing message");
    ax.assert_no_duplicates().unwrap();
    ax.verify_projection_parity().unwrap();

    // Verify `locale.missing_message` diagnostics recorded for BOTH missing IDs (and NOT for the present ID).
    let diags = pseudo_ui.drain_diagnostics();
    assert!(
        diags.iter().any(|d| {
            d.code == DIAG_MISSING_MESSAGE
                && d.locale == "qps-ploc"
                && d.message_id.as_deref() == Some("shell.l10n.fallback_probe")
        }),
        "expected locale.missing_message for shell.l10n.fallback_probe, got {diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d.code == DIAG_MISSING_MESSAGE
                && d.locale == "qps-ploc"
                && d.message_id.as_deref() == Some("panel.unknown.totally_missing")
        }),
        "expected locale.missing_message for panel.unknown.totally_missing, got {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.message_id.as_deref() == Some("panel.viz.tree.title")),
        "present pseudo-locale message must not emit diagnostic"
    );
    assert!(pseudo_ui.diagnostics().is_empty(), "drain_diagnostics must clear buffer");
}

// ------------------------------------------------------------------ AC-5: Japanese Script Font Fallback Switch

#[test]
fn ac5_language_switch_to_ja_selects_japanese_han_variant_font_fallback_chain() {
    let dir = l10n_fixtures_dir();
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let mut rt = ThemeRuntime::from_package(TokenPackage::bundled(), ThemeSetting::Light, ThemeId::Light);
    assert_eq!(rt.active_language().as_str(), "en");
    let en_chain = rt.font_fallback_chain(&fonts);
    assert!(!en_chain.ui_sans.iter().any(|f| f.contains("Noto Sans JP")));

    let epoch0 = rt.l10n_epoch();
    let render0 = rt.render_epoch();

    // Commit `viz.shell.language = "ja"` event -> updates active language, epochs, and font chain on next frame!
    assert!(rt.apply_committed_setting(LanguageSetting::KEY, &CValue::Str("ja".to_string())).unwrap());
    assert_eq!(rt.active_language().as_str(), "ja");
    assert_eq!(rt.l10n_epoch(), epoch0 + 1);
    assert_eq!(rt.render_epoch(), render0 + 1);

    let ja_ui = rt.ui_text(Arc::clone(&catalogs), fonts.clone());
    let ja_chain = ja_ui.font_fallback_chain();
    assert_eq!(ja_chain.locale, "ja");
    assert_eq!(ja_chain.direction, TextDirection::Ltr);
    assert!(ja_chain.ui_sans.iter().any(|f| f == "Noto Sans JP"), "ja ui_sans={:?}", ja_chain.ui_sans);
    assert!(ja_chain.mono.iter().any(|f| f == "Noto Sans Mono CJK JP"), "ja mono={:?}", ja_chain.mono);

    // Distinct Han/CJK variants across ja / zh-Hans / zh-Hant / ko (never conflated!).
    let zh_hans = fonts.resolve(&LanguageTag::parse("zh-Hans").unwrap()).0;
    let zh_hant = fonts.resolve(&LanguageTag::parse("zh-Hant").unwrap()).0;
    let ko = fonts.resolve(&LanguageTag::parse("ko").unwrap()).0;
    let ar = fonts.resolve(&LanguageTag::parse("ar").unwrap()).0;

    assert!(zh_hans.ui_sans.iter().any(|f| f == "Noto Sans SC"));
    assert!(zh_hant.ui_sans.iter().any(|f| f == "Noto Sans TC"));
    assert!(ko.ui_sans.iter().any(|f| f == "Noto Sans KR"));
    assert_eq!(ar.direction, TextDirection::Rtl);
    assert!(ar.ui_sans.iter().any(|f| f == "Noto Sans Arabic"));
    assert_ne!(ja_chain.ui_sans, zh_hans.ui_sans);
    assert_ne!(ja_chain.ui_sans, zh_hant.ui_sans);
    assert_ne!(ja_chain.ui_sans, ko.ui_sans);

    // Verify Japanese UI strings render through `CatalogUiText`.
    let tree_title_id = MessageId::parse("panel.viz.tree.title").unwrap();
    assert_eq!(ja_ui.message(&tree_title_id, &Args::empty()).as_ref(), "要素ツリー");
}

// ------------------------------------------------------------------ I18N.LOCALE Parity Against fid-report Corpus

#[test]
fn locale_rules_matches_fid_report_locale_corpus_golden_byte_for_byte() {
    let fmt_dir = repo_root().join("fixtures/rpt/model/fmt");
    let corpus_val = parse(&fs::read(fmt_dir.join("locale_corpus.json")).expect("read corpus")).expect("parse corpus");
    let golden_val =
        parse(&fs::read(fmt_dir.join("locale_corpus.golden.json")).expect("read golden")).expect("parse golden");

    let CValue::Obj(corpus_obj) = corpus_val else { panic!("corpus root obj") };
    let CValue::Arr(canonical_arr) = corpus_obj.get("canonical").expect("canonical array") else {
        panic!("canonical arr")
    };
    let CValue::Obj(locales_obj) = corpus_obj.get("locales").expect("locales obj") else { panic!("locales obj") };
    let CValue::Obj(golden_obj) = golden_val else { panic!("golden root obj") };

    let mut checked = 0usize;
    for (loc_id, loc_spec) in locales_obj {
        let CValue::Obj(spec) = loc_spec else { panic!("spec obj") };
        let CValue::Str(dec_s) = spec.get("decimal").unwrap() else { panic!("decimal") };
        let CValue::Str(grp_s) = spec.get("group").unwrap() else { panic!("group") };
        let CValue::Str(minus_s) = spec.get("minus").unwrap() else { panic!("minus") };
        let CValue::Num(p) = spec.get("primary").unwrap() else { panic!("primary") };
        let CValue::Num(s) = spec.get("secondary").unwrap() else { panic!("secondary") };

        let rules = LocaleRules::new(
            loc_id,
            DEFAULT_LOCALE_RELEASE,
            dec_s.chars().next().unwrap(),
            grp_s.chars().next(),
            *p as u8,
            *s as u8,
            minus_s,
        )
        .expect("valid locale rules");

        let CValue::Arr(expected_arr) = golden_obj.get(loc_id).expect("golden locale") else { panic!("golden arr") };
        assert_eq!(canonical_arr.len(), expected_arr.len());

        for (raw_val, exp_val) in canonical_arr.iter().zip(expected_arr.iter()) {
            let CValue::Str(raw) = raw_val else { panic!("raw str") };
            let CValue::Str(exp) = exp_val else { panic!("exp str") };
            let actual = rules.render_canonical(raw).expect("render canonical");
            assert_eq!(actual, *exp, "locale={loc_id} raw={raw}");
            checked += 1;
        }
    }
    assert_eq!(checked, 36 * 4, "expected all 36 canonical numbers x 4 locales verified");
}

// ------------------------------------------------------------------ C6 Sanitization, Bidi, Hostile Bounds & Perf

#[test]
fn c6_sanitization_arabic_ui_numbers_bidi_helper_and_hostile_bounds() {
    // 1. UntrustedText and MsgArg::Text neutralize U+202E bidi overrides and C0 controls.
    let hostile = UntrustedText::from_content("Bore\u{202E}1\n");
    assert_eq!(hostile.as_str(), "Bore\\u{202e}1\\u{000a}");

    let en_ui = CatalogUiText::bundled_english();
    let ar_tag = LanguageTag::parse("ar").unwrap();
    let ar_rules = LocaleRules::for_language(&ar_tag);
    // Arabic UI display numbers never embed C6-forbidden U+061C in accessible text.
    let ar_neg = ar_rules.format_ui_number(UiNumber::Count(-1234));
    assert!(!ar_neg.chars().any(fid_types::text::is_forbidden_char), "ar_neg={ar_neg:?}");
    assert_eq!(ar_neg, "-1\u{066c}234");
    // Bidi isolation helper is explicit for shaping runs only.
    let shaped = bidi_isolate_for_shaping(&ar_neg, TextDirection::Ltr);
    assert!(shaped.starts_with('\u{2066}') && shaped.ends_with('\u{2069}'));

    // 2. Hostile catalog bounds: invalid format, invalid message ID, oversized bytes, symlink refusal.
    assert!(Catalog::parse_json(br#"{"format":"bad@1","version":1,"locale":"en","messages":{}}"#, "t").is_err());
    assert!(Catalog::parse_json(
        br#"{"format":"fid-i18n-catalog@1","version":1,"locale":"en","messages":{"BadKey":"x"}}"#,
        "t"
    )
    .is_err());
    let oversized = vec![b' '; MAX_CATALOG_BYTES + 1];
    assert!(Catalog::parse_json(&oversized, "oversized").is_err());

    let tmp = TempDirGuard::new("symlink");
    let real_file = tmp.path().join("real.json");
    fs::write(&real_file, fs::read(l10n_fixtures_dir().join("catalog-en.json")).unwrap()).unwrap();
    #[cfg(unix)]
    {
        let link = tmp.path().join("catalog-link.json");
        std::os::unix::fs::symlink(&real_file, &link).unwrap();
        assert!(Catalog::load_from_file(&link).is_err(), "symlinked catalog must be refused");
        assert!(ScriptFontTable::load_from_file(&link).is_err(), "symlinked script-fonts must be refused");
    }

    // 3. Cached UiText lookup performance sanity (< 1 µs/lookup across 10,000 hits; generous ceiling for CI).
    let msg_id = MessageId::parse("panel.viz.viewport.fit_view").unwrap();
    let empty = Args::empty();
    let start = Instant::now();
    for _ in 0..10_000 {
        let s = en_ui.message(&msg_id, &empty);
        assert_eq!(s.as_ref(), "Fit View");
    }
    let elapsed_ns = start.elapsed().as_nanos();
    let ns_per_lookup = elapsed_ns / 10_000;
    assert!(ns_per_lookup < 5_000, "cached lookup unexpectedly slow: {ns_per_lookup} ns/op");
}

// ------------------------------------------------------------------ Locale Invariance of WidgetId & panels.json

#[test]
fn widget_ids_and_panels_json_are_identical_across_en_de_pseudo_and_ja() {
    let dir = l10n_fixtures_dir();
    let catalogs = Arc::new(CatalogSet::load_dir(&dir).expect("load catalogs"));
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let expected_ids_val = parse(&fs::read(repo_root().join("fixtures/viz/a11y/ids-min.json")).unwrap()).unwrap();
    let CValue::Obj(obj) = expected_ids_val else { panic!("ids-min obj") };
    let CValue::Arr(arr) = obj.get("widget_ids").unwrap() else { panic!("widget_ids arr") };
    let expected_ids: Vec<String> = arr
        .iter()
        .map(|v| match v {
            CValue::Str(s) => s.clone(),
            _ => panic!("str"),
        })
        .collect();

    let mut host = DockHost::new(1);
    host.register_demo_panels().unwrap();
    let base_panels_json = host.export_panels_json().unwrap();
    let vp_id = PanelId::parse(DEMO_PANEL_VIEWPORT).unwrap();
    let tree_id = PanelId::parse(DEMO_PANEL_TREE).unwrap();
    let res_id = PanelId::parse(DEMO_PANEL_RESULTS).unwrap();

    let mut rendered_tree_titles = Vec::new();
    for loc in ["en", "de", "qps-ploc", "ja"] {
        let tag = LanguageTag::parse(loc).unwrap();
        let ui_text = Arc::new(CatalogUiText::new(Arc::clone(&catalogs), tag, fonts.clone()));

        let ax = host
            .build_ax_tree_with_l10n(
                PanelScaleContext::default(),
                Arc::clone(&ui_text) as _,
                None,
                &Default::default(),
                fid_shell::AxBounds::ZERO,
            )
            .unwrap();
        ax.assert_no_duplicates().unwrap();
        ax.verify_projection_parity().unwrap();
        assert_eq!(ax.widget_ids(), expected_ids, "WidgetId sequence drifted for locale {loc}");
        assert_eq!(host.export_panels_json().unwrap(), base_panels_json, "panels.json drifted for locale {loc}");

        // Verify UI text genuinely changes while kernel values stay verbatim!
        let tree_nodes =
            host.render_panel_with_l10n(&tree_id, PanelScaleContext::default(), Arc::clone(&ui_text) as _).unwrap();
        let vp_nodes =
            host.render_panel_with_l10n(&vp_id, PanelScaleContext::default(), Arc::clone(&ui_text) as _).unwrap();
        let res_nodes =
            host.render_panel_with_l10n(&res_id, PanelScaleContext::default(), Arc::clone(&ui_text) as _).unwrap();

        rendered_tree_titles.push(tree_nodes[0].label.clone());
        assert!(!vp_nodes[0].label.is_empty());

        // Results cells stay verbatim kernel strings across every locale!
        let tbl = &res_nodes[1];
        let cells: Vec<&str> =
            tbl.children.iter().filter(|c| c.role == fid_shell::UiRole::Cell).map(|c| c.label.as_str()).collect();
        assert_eq!(cells, vec!["12.0000", "0.0500", "-0.0120"], "kernel values mutated in locale {loc}");
    }

    assert_eq!(
        rendered_tree_titles,
        vec![
            "Element Tree".to_string(),
            "Elementbaum".to_string(),
            "[Éļéɱéñţ Ţŕéé ~~~~]".to_string(),
            "要素ツリー".to_string(),
        ]
    );
}

// ------------------------------------------------------------------ Wave-2 Regression Tests

#[test]
fn bundled_english_arc_handles_have_isolated_diagnostics() {
    let handle_a = CatalogUiText::bundled_english_arc();
    let handle_b = CatalogUiText::bundled_english_arc();

    let missing_a = MessageId::parse("panel.isolated.missing_only_on_a").unwrap();
    let missing_b = MessageId::parse("panel.isolated.missing_only_on_b").unwrap();

    assert_eq!(handle_a.message(&missing_a, &Args::empty()).as_ref(), "[panel.isolated.missing_only_on_a]");
    assert_eq!(handle_a.diagnostics().len(), 1);
    assert_eq!(handle_a.diagnostics()[0].message_id.as_deref(), Some("panel.isolated.missing_only_on_a"));
    assert!(
        handle_b.diagnostics().is_empty(),
        "missing-key lookup on handle A must not leak diagnostics into handle B: {:?}",
        handle_b.diagnostics()
    );
    assert!(handle_b.drain_diagnostics().is_empty());

    assert_eq!(handle_b.message(&missing_b, &Args::empty()).as_ref(), "[panel.isolated.missing_only_on_b]");
    let drained_a = handle_a.drain_diagnostics();
    assert_eq!(drained_a.len(), 1);
    assert_eq!(drained_a[0].message_id.as_deref(), Some("panel.isolated.missing_only_on_a"));

    let drained_b = handle_b.drain_diagnostics();
    assert_eq!(drained_b.len(), 1);
    assert_eq!(drained_b[0].message_id.as_deref(), Some("panel.isolated.missing_only_on_b"));
    assert!(handle_a.diagnostics().is_empty());
    assert!(handle_b.diagnostics().is_empty());
}

#[test]
fn en_x_pseudo_emits_missing_message_diagnostic_while_returning_english_fallback() {
    assert_eq!(LanguageTag::pseudo().script(), None);
    assert_eq!(LanguageTag::parse("zh-Hans").unwrap().script(), Some("Hans"));
    assert_eq!(LanguageTag::parse("zh-Hant").unwrap().script(), Some("Hant"));
    assert!(!LanguageTag::parse("en-x-pseudo1").unwrap().is_pseudo());
    assert!(!LanguageTag::parse("en-x-pseudos").unwrap().is_pseudo());

    let dir = l10n_fixtures_dir();
    let mut catalogs = CatalogSet::load_dir(&dir).expect("load catalogs");
    let partial_en_x_pseudo = Catalog::parse_json(
        r#"{"format":"fid-i18n-catalog@1","version":1,"locale":"en-x-pseudo","messages":{"panel.viz.tree.title":"[Éļéɱéñţ Ţŕéé ~~]"}}"#.as_bytes(),
        "partial-en-x-pseudo",
    )
    .expect("parse partial en-x-pseudo catalog");
    catalogs.insert(partial_en_x_pseudo);
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");

    let tag = LanguageTag::parse("en-x-pseudo").unwrap();
    assert!(tag.is_pseudo());
    let ui = CatalogUiText::new(Arc::new(catalogs), tag, fonts);
    assert!(
        ui.diagnostics().is_empty(),
        "en-x-pseudo should inherit English font fallback without spurious font diagnostics: {:?}",
        ui.diagnostics()
    );

    let present_id = MessageId::parse("panel.viz.tree.title").unwrap();
    let missing_id = MessageId::parse("shell.l10n.fallback_probe").unwrap();

    assert_eq!(ui.message(&present_id, &Args::empty()).as_ref(), "[Éļéɱéñţ Ţŕéé ~~]");
    assert!(ui.diagnostics().is_empty(), "present en-x-pseudo key must not emit diagnostic");

    assert_eq!(
        ui.message(&missing_id, &Args::empty()).as_ref(),
        "Fallback Probe Ready",
        "en-x-pseudo missing key must return English fallback text"
    );
    let diags = ui.drain_diagnostics();
    assert_eq!(diags.len(), 1, "expected strictly one missing_message diagnostic, got {diags:?}");
    assert_eq!(diags[0].code, DIAG_MISSING_MESSAGE);
    assert_eq!(diags[0].locale, "en-x-pseudo");
    assert_eq!(diags[0].message_id.as_deref(), Some("shell.l10n.fallback_probe"));
}

// ------------------------------------------------------------------ Wave-3 Canvas Bounds & Pre-Validation Tests

#[test]
fn hostile_oversize_catalog_fails_closed_before_rasterizing_or_writing_partial_files() {
    let root = repo_root();
    let dir = l10n_fixtures_dir();
    let base_catalogs = CatalogSet::load_dir(&dir).expect("load catalogs");
    let fonts = ScriptFontTable::load_from_file(&dir.join("script-fonts.json")).expect("load script-fonts");
    let bundle = TokenBundle::load_from_dir(&root.join("design/tokens")).expect("load design/tokens");
    let light = bundle.theme(ThemeId::Light).expect("light theme");

    // 1. RgbaCanvas::new directly fails closed on dim and total-pixel limit breaches.
    for (w, h) in [(MAX_VIEWPORT_DIM + 1, 1), (1, MAX_VIEWPORT_DIM + 1), (4096, 4097), (u32::MAX, 2)] {
        assert!(
            matches!(RgbaCanvas::new(w, h, light.surface_base), Err(ShellError::Data(_))),
            "RgbaCanvas::new({w}, {h}) must fail closed"
        );
    }

    // 2. Full 4x4 export_audit_matrix_with_l10n pre-validates all themes x scales BEFORE creating
    //    directories, rasterizing frame 1, or writing any partial .rgba / manifest.json files.
    let tmp = TempDirGuard::new("hostile-canvas-bounds");
    let cases = [
        ("brace-64k-tree", "panel.viz.tree.title", format!("{}{{count}}", "{".repeat(65_536))),
        ("brace-64k-save", "shell.toolbar.save", format!("{}{{count}}", "{".repeat(65_536))),
        ("long-2k-tree", "panel.viz.tree.title", "A".repeat(2_000)),
        ("brace-4k-tree", "panel.viz.tree.title", "{".repeat(4_096)),
    ];

    for (tag, hostile_key, payload) in &cases {
        let mut catalogs = base_catalogs.clone();
        let json = format!(
            r#"{{"format":"fid-i18n-catalog@1","version":1,"locale":"en","messages":{{"{hostile_key}":"{payload}"}}}}"#
        );
        let hostile_cat = Catalog::parse_json(json.as_bytes(), tag).expect("parse hostile catalog");
        catalogs.insert(hostile_cat);
        let ui_text = Arc::new(CatalogUiText::new(Arc::new(catalogs), LanguageTag::english(), fonts.clone()));

        let out_dir = tmp.path().join(tag);
        let start = Instant::now();
        let res = export_audit_matrix_with_l10n(
            &root,
            &out_dir,
            &MATRIX_SCALES,
            OsScaleFactor::ONE,
            A11yExportFormat::Canonical,
            Arc::clone(&ui_text) as _,
        );
        let elapsed = start.elapsed();

        match res {
            Err(ShellError::Data(msg)) => {
                assert!(msg.contains("exceeds viewport limits"), "case={tag} unexpected error: {msg}");
            }
            other => panic!("case={tag} expected ShellError::Data, got {other:?}"),
        }
        assert!(
            !out_dir.exists(),
            "case={tag} must not create output directory or partial manifest/.rgba files: {}",
            out_dir.display()
        );
        assert!(
            elapsed.as_secs() < 5,
            "case={tag} pre-validation took unexpectedly long ({elapsed:?}); should fail before rasterizing"
        );
    }

    // 3. render_panels_headless_with_l10n shares the exact same canvas bounds guard.
    let mut catalogs = base_catalogs;
    let payload_64k = format!("{}{{count}}", "{".repeat(65_536));
    let json = format!(
        r#"{{"format":"fid-i18n-catalog@1","version":1,"locale":"en","messages":{{"panel.viz.tree.title":"{payload_64k}"}}}}"#
    );
    catalogs.insert(Catalog::parse_json(json.as_bytes(), "headless-64k").expect("parse hostile catalog"));
    let ui_text = Arc::new(CatalogUiText::new(Arc::new(catalogs), LanguageTag::english(), fonts));
    let mut host = DockHost::new(1);
    host.register_demo_panels().expect("register demo panels");
    let headless_res = render_panels_headless_with_l10n(
        &mut host,
        light,
        PanelScaleContext::default(),
        ui_text,
        &PanelRenderOptions::default(),
    );
    match headless_res {
        Err(ShellError::Data(msg)) => {
            assert!(msg.contains("exceeds viewport limits"), "unexpected headless error: {msg}");
        }
        other => panic!("expected render_panels_headless_with_l10n to fail closed, got {other:?}"),
    }
}
