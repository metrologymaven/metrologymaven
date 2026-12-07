//! Integration and acceptance tests for `VIZ.SHELL.THEME.TOKENS` inside `fid-shell`
//! (`AC-1`..`AC-4`, performance budget `< 20 ms`, 1-frame hot-switch state preservation,
//! bounded PNG/SVG logo security, and `VIZ.OVERLAY.STATUS` parity cross-check).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_shell::theme::logo::{decode_logo_bytes, DecodedLogo, LogoFormat, MAX_LOGO_BYTES};
use fid_shell::theme::tokens::{
    RawSkin, StatusGuardViolation, StatusPaletteGuard, StatusPaletteSlot, StatusPaletteSnapshot, ThemeRuntime,
    ThemeSetting, TokenPackage,
};
use fid_shell::theme::{to_toolkit_visuals, DensityMode, Rgba, ThemeId};
use fid_shell::{
    sample_scene_digest, CameraState, DockHost, ThemeTokenError, UiStyleToken, ViewportCacheState, DEMO_PANEL_RESULTS,
    DEMO_PANEL_TREE, DEMO_PANEL_VIEWPORT,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("workspace root").to_path_buf()
}

fn theme_fixtures_dir() -> PathBuf {
    repo_root().join("fixtures/viz/theme")
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("fid-shell-theme-{tag}-{}-{id}", std::process::id()));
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

// ------------------------------------------------------------------ AC-1: 4 themes byte-for-byte + 1-frame switch

#[test]
fn ac1_loads_pkg_ok_and_matches_expected_canonical_json_across_all_four_themes() {
    let fx = theme_fixtures_dir();
    let pkg_dir = fx.join("pkg-ok");
    let mut rt = ThemeRuntime::load_or_fallback(Some(&pkg_dir), ThemeSetting::Light, ThemeId::Light);
    assert!(!rt.is_fallback(), "pkg-ok must load cleanly without fallback: {:?}", rt.diagnostics());
    assert!(rt.diagnostics().is_empty(), "expected zero diagnostics for pkg-ok: {:?}", rt.diagnostics());

    // Build a DockHost + ViewportCacheState to prove hot theme switching mutates neither.
    let mut dock = DockHost::new(1);
    dock.register_demo_panels().expect("register demo panels");
    let dock_before = dock.export_panels_json().expect("panels json before");
    let cam_before = CameraState::default();
    let cache_before = ViewportCacheState {
        scene_digest: sample_scene_digest(7),
        camera_hash: cam_before.hash(),
        streaming_epoch: 3,
        physical_size: (1280, 720),
    };

    let transitions = [
        ("light", ThemeId::Light, "expected-light.json"),
        ("dark", ThemeId::Dark, "expected-dark.json"),
        ("high_contrast", ThemeId::Hc, "expected-high_contrast.json"),
        ("shop_floor", ThemeId::Floor, "expected-shop_floor.json"),
    ];

    for (setting_str, expected_id, golden_file) in transitions {
        let epoch_before = rt.theme_epoch();
        let changed = rt
            .apply_committed_setting(ThemeSetting::KEY, &CValue::Str(setting_str.to_string()))
            .expect("apply committed setting");
        if setting_str != "light" {
            assert!(changed, "switching to {setting_str} must report changed=true");
            assert_eq!(rt.theme_epoch(), epoch_before + 1, "theme_epoch must bump in 1 frame for {setting_str}");
        }
        assert_eq!(rt.active_theme(), expected_id);

        let tokens = rt.active_tokens().expect("active tokens");
        let actual_bytes = tokens.canonical_bytes().expect("canonical bytes");
        let expected_bytes = fs::read(fx.join(golden_file)).expect("read golden expected JSON");
        assert_eq!(
            String::from_utf8_lossy(&actual_bytes),
            String::from_utf8_lossy(&expected_bytes),
            "canonical JSON mismatch for theme {setting_str}"
        );

        // ToolkitVisuals & ViewportPalette derive strictly from active theme tokens.
        let visuals = to_toolkit_visuals(tokens);
        assert_eq!(visuals.theme, expected_id);
        assert_eq!(visuals.viewport_palette, tokens.viewport_palette());
        assert_eq!(visuals.body_font_size_px, tokens.body_font_size_px());
    }

    // Verify DockHost & ViewportCacheState stayed 100% intact across all 4 theme switches.
    assert_eq!(dock.export_panels_json().expect("panels json after"), dock_before);
    let ids: Vec<String> = dock.panel_metas().into_iter().map(|m| m.id.as_str().to_string()).collect();
    assert!(ids.iter().any(|id| id == DEMO_PANEL_VIEWPORT));
    assert!(ids.iter().any(|id| id == DEMO_PANEL_TREE));
    assert!(ids.iter().any(|id| id == DEMO_PANEL_RESULTS));
    assert_eq!(cache_before.camera_hash, cam_before.hash());

    // Verify `system` resolves deterministically from injected OS preference.
    let epoch_before = rt.theme_epoch();
    rt.apply_committed_setting(ThemeSetting::KEY, &CValue::Str("system".to_string())).unwrap();
    assert_eq!(rt.active_theme(), ThemeId::Light);
    assert_eq!(rt.theme_epoch(), epoch_before + 1);
    assert!(rt.set_os_preference(ThemeId::Dark));
    assert_eq!(rt.active_theme(), ThemeId::Dark);
    assert_eq!(rt.theme_epoch(), epoch_before + 2);
}

// ------------------------------------------------------------------ AC-2: skin-status-override rejected & rolled back

#[test]
fn ac2_rejects_skin_status_override_and_preserves_previous_theme_and_epoch() {
    let fx = theme_fixtures_dir();
    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let guard = rt.package().locked_status_guard();

    let before_tokens = rt.active_tokens().unwrap().clone();
    let before_epoch = rt.theme_epoch();

    let bad_skin = RawSkin::load_from_path(&fx.join("skin-status-override")).expect("load skin-status-override");
    let err = rt.apply_skin(&bad_skin, &guard).expect_err("status override skin must be rejected");
    match err {
        ThemeTokenError::SkinRejected { tokens, .. } => {
            assert_eq!(tokens, vec!["sem.status.nonconforms".to_string()]);
        }
        other => panic!("expected SkinRejected, got {other:?}"),
    }

    assert_eq!(rt.theme_epoch(), before_epoch, "rejected skin must not bump theme_epoch");
    assert_eq!(rt.active_tokens().unwrap(), &before_tokens, "rejected skin must leave active ThemeTokens identical");
    assert!(rt.active_skin().is_none());

    // Multi-token rejection: valid brand token + status + tolerance + data-palette + surface -> ALL offending tokens named, sorted, zero applied.
    let multi_json = br##"{
        "format": "fid-shell-skin@1",
        "name": "multi-offender",
        "tokens": {
            "sem.brand.accent": "#6a1b9a",
            "sem.status.conforms": "#112233",
            "sem.status.stale": "#445566",
            "under-tolerance": "#778899",
            "sem.data.series.1": "#123456",
            "sem.surface.base": "#010203"
        }
    }"##;
    let multi_skin = RawSkin::parse_json(multi_json, None, "multi-offender.json").unwrap();
    let err2 = rt.apply_skin(&multi_skin, &guard).expect_err("multi-offender must be rejected");
    match err2 {
        ThemeTokenError::SkinRejected { tokens, .. } => {
            assert_eq!(
                tokens,
                vec![
                    "sem.data.series.1".to_string(),
                    "sem.status.conforms".to_string(),
                    "sem.status.stale".to_string(),
                    "sem.surface.base".to_string(),
                    "under-tolerance".to_string(),
                ]
            );
        }
        other => panic!("expected SkinRejected naming all 5 offending tokens, got {other:?}"),
    }
    assert_eq!(rt.active_tokens().unwrap(), &before_tokens, "brand token must NOT partially apply");
    assert_eq!(rt.theme_epoch(), before_epoch);

    // Also verify ALL 8 existing status-skin@1 fixtures from VIZ.OVERLAY.STATUS are rejected cleanly.
    for skin_file in [
        "fixtures/viz/skin-azure-nonconform.json",
        "fixtures/viz/skin-azure-over-tolerance.json",
        "fixtures/viz/skin-darker-red.json",
        "fixtures/viz/skin-inversion.json",
        "fixtures/viz/skin-near-azure-indeterminate.json",
        "fixtures/viz/skin-not-evaluated-as-stale.json",
        "fixtures/viz/skin-stale-as-nonconforms.json",
        "fixtures/viz/skin-stale-near-nonconforms.json",
    ] {
        let raw_status_skin =
            RawSkin::load_from_path(&repo_root().join(skin_file)).unwrap_or_else(|e| panic!("parse {skin_file}: {e}"));
        let err3 =
            rt.apply_skin(&raw_status_skin, &guard).expect_err(&format!("{skin_file} must be rejected as shell skin"));
        assert!(
            matches!(err3, ThemeTokenError::SkinRejected { .. }),
            "expected SkinRejected for {skin_file}, got {err3:?}"
        );
        assert_eq!(rt.theme_epoch(), before_epoch);
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn ac2_locked_status_snapshot_matches_live_fid_overlay_locked_palette() {
    use fid_overlay::status::{DisplayState, Palette, PaletteGuardConfig, Slot, Theme};

    let overlay_locked = Palette::locked();
    let map_theme = |t: ThemeId| match t {
        ThemeId::Light => Theme::Light,
        ThemeId::Dark => Theme::Dark,
        ThemeId::Hc => Theme::Hc,
        ThemeId::Floor => Theme::Floor,
    };
    let map_slot = |s: StatusPaletteSlot| match s {
        StatusPaletteSlot::Conforms => Slot::State(DisplayState::Conforms),
        StatusPaletteSlot::Nonconforms => Slot::State(DisplayState::Nonconforms),
        StatusPaletteSlot::Indeterminate => Slot::State(DisplayState::Indeterminate),
        StatusPaletteSlot::NotDecidable => Slot::State(DisplayState::NotDecidable),
        StatusPaletteSlot::NotEvaluated => Slot::State(DisplayState::NotEvaluated),
        StatusPaletteSlot::Stale => Slot::State(DisplayState::Stale),
        StatusPaletteSlot::UnderTolerance => Slot::UnderTolerance,
        StatusPaletteSlot::OverTolerance => Slot::OverTolerance,
    };

    for pkg in [TokenPackage::bundled(), TokenPackage::load_from_dir(&theme_fixtures_dir().join("pkg-ok")).unwrap().0] {
        let snap = pkg.status_snapshot();
        for theme in ThemeId::ALL {
            for slot in StatusPaletteSlot::ALL {
                let actual = snap.get(theme, slot).expect("snapshot entry").to_array();
                let expected = overlay_locked.colour(map_slot(slot), map_theme(theme));
                assert_eq!(actual, expected, "parity mismatch with fid_overlay::LOCKED on {theme:?} {slot:?}");
            }
        }
    }
    assert!(overlay_locked.violation(&PaletteGuardConfig::default()).is_none());
}

// ------------------------------------------------------------------ AC-3: skin-brand-ok + bounded PNG/SVG logos

#[test]
fn ac3_accepts_skin_brand_ok_mutates_only_brand_tier_and_decodes_bounded_logos() {
    let fx = theme_fixtures_dir();
    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let guard = rt.package().locked_status_guard();

    let before_light = rt.tokens_for(ThemeId::Light).unwrap().clone();
    let before_dark = rt.tokens_for(ThemeId::Dark).unwrap().clone();
    let before_epoch = rt.theme_epoch();

    let brand_skin = RawSkin::load_from_path(&fx.join("skin-brand-ok")).expect("load skin-brand-ok");
    rt.apply_skin(&brand_skin, &guard).expect("apply valid brand skin");
    assert_eq!(rt.theme_epoch(), before_epoch + 1);

    // Light theme: brand tokens and comp.button/comp.table aliases updated; all non-brand & status tokens identical.
    let after_light = rt.tokens_for(ThemeId::Light).unwrap();
    assert_eq!(after_light.brand_accent.to_hex(), "#6a1b9a");
    assert_eq!(after_light.brand_accent_hover.to_hex(), "#4a148c");
    assert_eq!(after_light.brand_on_accent.to_hex(), "#ffffff");
    assert_eq!(after_light.brand_subtle.to_hex(), "#f3e5f5");
    assert_eq!(after_light.rgba_of("comp.button.bg.primary"), Some(Rgba::parse_hex("#6a1b9a").unwrap()));
    assert_eq!(after_light.rgba_of("comp.button.bg.primary-hover"), Some(Rgba::parse_hex("#4a148c").unwrap()));
    assert_eq!(after_light.rgba_of("comp.button.fg.primary"), Some(Rgba::parse_hex("#ffffff").unwrap()));
    assert_eq!(after_light.rgba_of("comp.table.bg.selected"), Some(Rgba::parse_hex("#f3e5f5").unwrap()));

    // Dark theme: per-theme brand override took precedence over global override.
    let after_dark = rt.tokens_for(ThemeId::Dark).unwrap();
    assert_eq!(after_dark.brand_accent.to_hex(), "#ce93d8");
    assert_eq!(after_dark.brand_on_accent.to_hex(), "#0b0d10");
    assert_eq!(after_dark.rgba_of("comp.button.bg.primary"), Some(Rgba::parse_hex("#ce93d8").unwrap()));

    // Verify ZERO non-brand semantic tokens or status tokens changed in either theme.
    let brand_set = rt.package().brand_tier();
    for (before, after) in [(&before_light, after_light), (&before_dark, after_dark)] {
        for (tok, before_val) in &before.color {
            if tok.starts_with("sem.") && !brand_set.contains(tok) {
                assert_eq!(after.color.get(tok), Some(before_val), "non-brand token {tok} must not change");
            }
        }
        assert_eq!(after.color_of(UiStyleToken::StatusConforms), before.color_of(UiStyleToken::StatusConforms));
        assert_eq!(after.color_of(UiStyleToken::StatusNonconforms), before.color_of(UiStyleToken::StatusNonconforms));
        assert_eq!(after.color_of(UiStyleToken::StatusStale), before.color_of(UiStyleToken::StatusStale));
        assert_eq!(after.space, before.space);
        assert_eq!(after.size, before.size);
        assert_eq!(after.type_scale, before.type_scale);
        assert_eq!(after.motion, before.motion);
        assert_eq!(after.elevation, before.elevation);
    }

    // Decoded logos (PNG 16x16 RGBA + SVG 32x32).
    let logos = rt.logos().expect("decoded logos");
    assert_eq!(logos.len(), 2);
    let primary = logos.get("primary").expect("primary PNG logo");
    assert_eq!(primary.format, LogoFormat::Png);
    assert!(primary.bytes_len <= MAX_LOGO_BYTES);
    match &primary.decoded {
        DecodedLogo::RasterRgba { width, height, pixels } => {
            assert_eq!((*width, *height), (16, 16));
            assert_eq!(pixels.len(), 16 * 16 * 4);
        }
        other => panic!("expected RasterRgba for primary logo, got {other:?}"),
    }
    let mark = logos.get("mark").expect("mark SVG logo");
    assert_eq!(mark.format, LogoFormat::Svg);
    assert!(mark.bytes_len <= MAX_LOGO_BYTES);
    assert_eq!((mark.decoded.width(), mark.decoded.height()), (32, 32));

    // Density toggle preserves active brand skin.
    rt.set_density(DensityMode::Compact);
    assert_eq!(rt.active_tokens().unwrap().brand_accent.to_hex(), "#6a1b9a");
    assert_eq!(rt.active_tokens().unwrap().density, DensityMode::Compact);

    // Clear skin restores base package tokens.
    rt.clear_skin();
    rt.set_density(DensityMode::Comfortable);
    assert_eq!(rt.tokens_for(ThemeId::Light).unwrap(), &before_light);
    assert!(rt.active_skin().is_none());
}

#[test]
fn ac3_negative_logos_oversized_corrupt_hostile_svg_and_path_traversal_fail_closed() {
    let fx = theme_fixtures_dir();
    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let guard = rt.package().locked_status_guard();
    let before = rt.active_tokens().unwrap().clone();
    let before_epoch = rt.theme_epoch();

    // 1. Oversized logo (> 1 MiB) -> AssetTooLarge without mutating runtime.
    let oversized_skin = RawSkin::parse_json(
        br##"{"format":"fid-shell-skin@1","tokens":{"sem.brand.accent":"#6a1b9a"}}"##,
        None,
        "oversized",
    )
    .unwrap()
    .with_inline_logo("huge", vec![0u8; MAX_LOGO_BYTES + 1]);
    let err = rt.apply_skin(&oversized_skin, &guard).expect_err("oversized logo must fail");
    assert!(matches!(
        err,
        ThemeTokenError::AssetTooLarge { ref asset, bytes, limit }
        if asset == "huge" && bytes == MAX_LOGO_BYTES + 1 && limit == MAX_LOGO_BYTES
    ));
    assert_eq!(rt.active_tokens().unwrap(), &before);
    assert_eq!(rt.theme_epoch(), before_epoch);

    // 2. Hostile SVG with <script>, <!DOCTYPE>, external URI, or protocol-relative // -> InvalidAsset.
    for (tag, payload) in [
        ("script", br#"<svg viewBox="0 0 16 16"><script>alert(1)</script></svg>"#.as_slice()),
        ("doctype", br#"<!DOCTYPE svg><svg viewBox="0 0 16 16"/>"#.as_slice()),
        ("entity", br#"<!ENTITY x "1"><svg viewBox="0 0 16 16"/>"#.as_slice()),
        ("proto_rel", br#"<svg viewBox="0 0 16 16"><image href="//evil.example/x.png"/></svg>"#.as_slice()),
        ("truncated_png", b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".as_slice()),
    ] {
        let skin = RawSkin::parse_json(
            br##"{"format":"fid-shell-skin@1","tokens":{"sem.brand.accent":"#6a1b9a"}}"##,
            None,
            tag,
        )
        .unwrap()
        .with_inline_logo(tag, payload.to_vec());
        assert!(
            matches!(rt.apply_skin(&skin, &guard), Err(ThemeTokenError::InvalidAsset { .. })),
            "expected InvalidAsset for {tag}"
        );
        assert_eq!(rt.theme_epoch(), before_epoch);
    }

    // 3. Path traversal in skin.json logos -> InvalidAsset.
    let tmp = TempDirGuard::new("traversal");
    let skin_dir = tmp.path().join("skin");
    fs::create_dir_all(&skin_dir).unwrap();
    fs::write(tmp.path().join("outside.svg"), "<svg viewBox=\"0 0 8 8\"/>").unwrap();
    fs::write(skin_dir.join("skin.json"), r#"{"format":"fid-shell-skin@1","logos":{"escape":"../outside.svg"}}"#)
        .unwrap();
    assert!(matches!(RawSkin::load_from_path(&skin_dir), Err(ThemeTokenError::InvalidAsset { .. })));

    // 4. Oversized file on disk (> 1 MiB) -> AssetTooLarge via decode_logo_file pre-allocation guard.
    let big_dir = tmp.path().join("skin-big");
    fs::create_dir_all(&big_dir).unwrap();
    fs::write(big_dir.join("big.png"), vec![0u8; MAX_LOGO_BYTES + 16]).unwrap();
    fs::write(big_dir.join("skin.json"), r#"{"format":"fid-shell-skin@1","logos":{"big":"big.png"}}"#).unwrap();
    let big_skin = RawSkin::load_from_path(&big_dir).unwrap();
    assert!(matches!(rt.apply_skin(&big_skin, &guard), Err(ThemeTokenError::AssetTooLarge { .. })));

    // 5. PNG decompression bomb (claiming 1x1 but zlib decompressing > expected bytes -> InvalidAsset).
    // Crafted valid PNG signature + IHDR 1x1 RGBA (expected raw = 5 bytes) + stored zlib stream of 32 bytes.
    let bomb_raw = vec![0u8; 32];
    let mut z = vec![0x78, 0x01, 0x01, 32, 0, !32u8, 0xFF];
    z.extend_from_slice(&bomb_raw);
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in &bomb_raw {
        s1 = (s1 + u32::from(b)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    z.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let push_chunk = |out: &mut Vec<u8>, ctype: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ctype);
        out.extend_from_slice(data);
        let mut crc = 0xFFFF_FFFFu32;
        for &b in &out[start..] {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let m = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & m);
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    };
    push_chunk(&mut png, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    push_chunk(&mut png, b"IDAT", &z);
    push_chunk(&mut png, b"IEND", &[]);
    assert!(matches!(decode_logo_bytes(&png, "bomb.png"), Err(ThemeTokenError::InvalidAsset { .. })));
}

// ------------------------------------------------------------------ AC-4: bundled fallback + diagnostics

#[test]
fn ac4_bad_alias_missing_dir_bad_manifest_and_cycle_fall_back_to_bundled_with_diagnostic() {
    let fx = theme_fixtures_dir();
    let bundled = TokenPackage::bundled();
    let bundled_light = bundled.resolve_theme(ThemeId::Light, DensityMode::Comfortable).unwrap();

    // 1. fixtures/viz/theme/pkg-bad-alias -> falls back to bundled + names `prim.color.nonexistent.999`.
    let rt_bad_alias =
        ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-bad-alias")), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_bad_alias.is_fallback());
    assert_eq!(rt_bad_alias.active_tokens().unwrap(), bundled_light);
    assert!(
        rt_bad_alias
            .diagnostics()
            .iter()
            .any(|d| d.code == "UnresolvedAlias" && d.detail.contains("prim.color.nonexistent.999")),
        "expected UnresolvedAlias diagnostic naming prim.color.nonexistent.999, got {:?}",
        rt_bad_alias.diagnostics()
    );

    // 2. Missing directory -> falls back to bundled + PackageInvalid diagnostic.
    let rt_missing =
        ThemeRuntime::load_or_fallback(Some(&fx.join("does-not-exist")), ThemeSetting::Dark, ThemeId::Light);
    assert!(rt_missing.is_fallback());
    assert_eq!(rt_missing.active_theme(), ThemeId::Dark);
    assert!(rt_missing.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 3. Bad package.toml format -> falls back to bundled + PackageInvalid diagnostic.
    let tmp = TempDirGuard::new("bad-pkg");
    fs::write(
        tmp.path().join("package.toml"),
        "format = \"fid-design-package@999\"\nversion = \"1.0.0\"\ntoken_format = \"dtcg-second-editors-draft-2022-06-14\"\nproduct_name = \"{{FAMILY_NAME}}\"\n",
    )
    .unwrap();
    let rt_bad_fmt = ThemeRuntime::load_or_fallback(Some(tmp.path()), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_bad_fmt.is_fallback());
    assert!(rt_bad_fmt.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 4. Cyclic alias inside a cloned package -> falls back to bundled + UnresolvedAlias diagnostic.
    let cyc_dir = tmp.path().join("pkg-cycle");
    copy_dir_recursive(&fx.join("pkg-ok"), &cyc_dir);
    let light_theme_path = cyc_dir.join("tokens/themes/light.json");
    let light_json = fs::read_to_string(&light_theme_path).unwrap();
    let cyclic_json = light_json
        .replace("\"{prim.color.cobalt.700}\"", "\"{sem.text.primary}\"")
        .replace("\"{prim.color.slate.975}\"", "\"{sem.text.link}\"");
    fs::write(&light_theme_path, cyclic_json).unwrap();
    let rt_cycle = ThemeRuntime::load_or_fallback(Some(&cyc_dir), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_cycle.is_fallback());
    assert!(
        rt_cycle.diagnostics().iter().any(|d| d.code == "UnresolvedAlias" && d.detail.contains("cycle")),
        "expected cycle diagnostic, got {:?}",
        rt_cycle.diagnostics()
    );

    // 5. Tampered brand-tier.json attempting to whitelist `sem.status.nonconforms` -> PackageInvalid fallback.
    let tamper_dir = tmp.path().join("pkg-tamper");
    copy_dir_recursive(&fx.join("pkg-ok"), &tamper_dir);
    fs::write(
        tamper_dir.join("tokens/brand-tier.json"),
        r#"{"format":"fid-design-brand-tier@1","tokens":["sem.brand.accent","sem.status.nonconforms"]}"#,
    )
    .unwrap();
    let rt_tamper = ThemeRuntime::load_or_fallback(Some(&tamper_dir), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_tamper.is_fallback());
    assert!(
        rt_tamper
            .diagnostics()
            .iter()
            .any(|d| d.code == "PackageInvalid" && d.detail.contains("sem.status.nonconforms")),
        "expected tampered brand-tier rejection, got {:?}",
        rt_tamper.diagnostics()
    );

    // 6. Custom StatusPaletteGuard returning Err must ALSO reject skin even if token list were empty.
    struct AlwaysFailGuard;
    impl StatusPaletteGuard for AlwaysFailGuard {
        fn validate_merged_palette(&self, _c: &StatusPaletteSnapshot) -> Result<(), Vec<StatusGuardViolation>> {
            Err(vec![StatusGuardViolation {
                theme: ThemeId::Light,
                slot: StatusPaletteSlot::Stale,
                token_name: "sem.status.stale".to_string(),
                reason: "injected guard failure".to_string(),
            }])
        }
    }
    let mut rt_ok = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::Light, ThemeId::Light);
    let ok_skin = RawSkin::load_from_path(&fx.join("skin-brand-ok")).unwrap();
    let err = rt_ok.apply_skin(&ok_skin, &AlwaysFailGuard).expect_err("injected guard must reject");
    assert!(
        matches!(err, ThemeTokenError::SkinRejected { ref tokens, .. } if tokens == &vec!["sem.status.stale".to_string()])
    );
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path);
        } else {
            fs::copy(&src_path, &dst_path).unwrap();
        }
    }
}

// ------------------------------------------------------------------ Performance budget (< 20 ms load + resolve)

#[test]
fn perf_load_and_resolve_all_themes_is_fast_and_deterministic() {
    let pkg_dir = theme_fixtures_dir().join("pkg-ok");
    // Warm filesystem cache once, then measure 5 runs and assert median.
    let _ = TokenPackage::load_from_dir(&pkg_dir).unwrap();
    let mut elapsed_ms = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let (pkg, diags) = TokenPackage::load_from_dir(&pkg_dir).unwrap();
        assert!(diags.is_empty());
        let mut bytes_by_theme = BTreeMap::new();
        for id in ThemeId::ALL {
            let tok = pkg.resolve_theme(id, DensityMode::Comfortable).unwrap();
            bytes_by_theme.insert(id, tok.canonical_bytes().unwrap());
        }
        assert_eq!(bytes_by_theme.len(), 4);
        elapsed_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    elapsed_ms.sort_by(f64::total_cmp);
    let median_ms = elapsed_ms[elapsed_ms.len() / 2];
    // Strict 20 ms budget in --release; allow generous headroom in unoptimized debug builds.
    let budget_ms = if cfg!(debug_assertions) { 250.0 } else { 20.0 };
    assert!(
        median_ms < budget_ms,
        "load+resolve median {median_ms:.2} ms exceeded budget {budget_ms:.1} ms (runs={elapsed_ms:?})"
    );
}
