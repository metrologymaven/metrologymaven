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

    // 2. Hostile SVG with <script>, <!DOCTYPE>, external URI, protocol-relative //, <style>,
    //    comment smuggling, CSS escapes, external url(), or SMIL <animate> -> InvalidAsset.
    for (tag, payload) in [
        ("script", br#"<svg viewBox="0 0 16 16"><script>alert(1)</script></svg>"#.as_slice()),
        ("doctype", br#"<!DOCTYPE svg><svg viewBox="0 0 16 16"/>"#.as_slice()),
        ("entity", br#"<!ENTITY x "1"><svg viewBox="0 0 16 16"/>"#.as_slice()),
        ("proto_rel", br#"<svg viewBox="0 0 16 16"><image href="//evil.example/x.png"/></svg>"#.as_slice()),
        ("truncated_png", b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".as_slice()),
        (
            "style_elem",
            br##"<svg viewBox="0 0 16 16"><style>@import url(https://evil.invalid/x.css);</style></svg>"##.as_slice(),
        ),
        ("comment_smuggle", br##"<!--><script>alert(1)</script><!--><svg viewBox="0 0 16 16"/>"##.as_slice()),
        (
            "css_escape",
            br##"<svg viewBox="0 0 16 16"><rect style="fill: url('https:\2f\2fevil.invalid/x.svg#a')"/></svg>"##
                .as_slice(),
        ),
        ("relative_url", br##"<svg viewBox="0 0 16 16"><rect fill="url(external.svg#g)"/></svg>"##.as_slice()),
        ("animate_tag", br##"<svg viewBox="0 0 16 16"><animate attributeName="x"/></svg>"##.as_slice()),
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

// ------------------------------------------------------------------ Iteration 2 Hardening Regression Tests

#[test]
fn missing_theme_and_density_bindings_fail_closed_to_bundled_fallback() {
    let fx = theme_fixtures_dir();
    let tmp = TempDirGuard::new("missing-bindings");

    // 08a: delete `sem.text.primary` from `tokens/themes/dark.json`.
    let d_dark = tmp.path().join("pkg-missing-dark");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_dark);
    let dark_path = d_dark.join("tokens/themes/dark.json");
    let dark_text = fs::read_to_string(&dark_path).unwrap();
    let pruned_dark: String =
        dark_text.lines().filter(|l| !l.contains("\"sem.text.primary\"")).collect::<Vec<_>>().join("\n");
    fs::write(&dark_path, pruned_dark).unwrap();
    let rt_dark = ThemeRuntime::load_or_fallback(Some(&d_dark), ThemeSetting::Dark, ThemeId::Light);
    assert!(rt_dark.is_fallback());
    assert!(
        rt_dark.diagnostics().iter().any(|d| d.code == "UnresolvedAlias"
            && d.detail.contains("sem.text.primary")
            && d.detail.contains("themes/dark.json")),
        "expected missing dark binding diagnostic, got {:?}",
        rt_dark.diagnostics()
    );

    // 08b: empty `tokens/themes/floor.json` bindings.
    let d_floor = tmp.path().join("pkg-empty-floor");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_floor);
    fs::write(
        d_floor.join("tokens/themes/floor.json"),
        r#"{"bindings":{},"format":"fid-design-theme@1","theme":"floor"}"#,
    )
    .unwrap();
    let rt_floor = ThemeRuntime::load_or_fallback(Some(&d_floor), ThemeSetting::ShopFloor, ThemeId::Light);
    assert!(rt_floor.is_fallback());
    assert!(
        rt_floor.diagnostics().iter().any(|d| d.detail.contains("themes/floor.json")),
        "expected themes/floor.json diagnostic, got {:?}",
        rt_floor.diagnostics()
    );

    // 08d: empty `tokens/density/compact.json` bindings.
    let d_compact = tmp.path().join("pkg-empty-compact");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_compact);
    fs::write(
        d_compact.join("tokens/density/compact.json"),
        r#"{"bindings":{},"density":"compact","format":"fid-design-density@1","target_min":{"dark":"28px","floor":"44px","hc":"28px","light":"28px"}}"#,
    )
    .unwrap();
    let rt_compact = ThemeRuntime::load_or_fallback(Some(&d_compact), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_compact.is_fallback());
    assert!(
        rt_compact
            .diagnostics()
            .iter()
            .any(|d| d.code == "PackageInvalid" && d.subject.contains("density/compact.json")),
        "expected PackageInvalid for density/compact.json, got {:?}",
        rt_compact.diagnostics()
    );
}

#[test]
fn multihop_broken_alias_names_leaf_missing_alias_cycle_and_depth_limit() {
    let fx = theme_fixtures_dir();
    let tmp = TempDirGuard::new("multihop-alias");

    // 1. Break `sem.brand.accent` (consumed by `comp.button.bg.primary`) -> names `prim.color.ghost.999`.
    let d_brand = tmp.path().join("pkg-ghost-brand");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_brand);
    let sem_path = d_brand.join("tokens/semantic/color.tokens.json");
    let sem_orig = fs::read_to_string(&sem_path).unwrap();
    let broken_brand = sem_orig.replacen("\"{prim.color.cobalt.600}\"", "\"{prim.color.ghost.999}\"", 1);
    assert_ne!(broken_brand, sem_orig);
    fs::write(&sem_path, broken_brand).unwrap();
    let rt_brand = ThemeRuntime::load_or_fallback(Some(&d_brand), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_brand.is_fallback());
    assert!(
        rt_brand.diagnostics().iter().any(|d| d.code == "UnresolvedAlias"
            && d.detail.contains("prim.color.ghost.999")
            && d.detail.contains("sem.brand.accent")),
        "expected direct-owner UnresolvedAlias naming prim.color.ghost.999 and sem.brand.accent, got {:?}",
        rt_brand.diagnostics()
    );

    // 2. Break `sem.text.secondary` (consumed by `comp.table.fg.header`) -> names `prim.color.ghost.999`.
    let d_sec = tmp.path().join("pkg-ghost-sec");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_sec);
    let sec_path = d_sec.join("tokens/semantic/color.tokens.json");
    let broken_sec = sem_orig.replacen("\"{prim.color.slate.900}\"", "\"{prim.color.ghost.999}\"", 1);
    assert_ne!(broken_sec, sem_orig);
    fs::write(&sec_path, broken_sec).unwrap();
    let rt_sec = ThemeRuntime::load_or_fallback(Some(&d_sec), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_sec.is_fallback());
    assert!(
        rt_sec.diagnostics().iter().any(|d| d.code == "UnresolvedAlias"
            && d.detail.contains("prim.color.ghost.999")
            && d.detail.contains("sem.text.secondary")),
        "expected direct-owner UnresolvedAlias naming prim.color.ghost.999 and sem.text.secondary, got {:?}",
        rt_sec.diagnostics()
    );

    // 3. 17-hop alias chain in DTCG `tokens/semantic/color.tokens.json` -> diagnostic names "more than 16 alias hops".
    let d_hops = tmp.path().join("pkg-17-hops");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_hops);
    let hops_path = d_hops.join("tokens/semantic/color.tokens.json");
    let mut val = fid_canon::parse_with_limits(sem_orig.as_bytes(), 1024 * 1024, 32).unwrap();
    let chain = [
        ("agent", "accent"),
        ("agent", "surface"),
        ("agent", "text"),
        ("border", "strong"),
        ("border", "subtle"),
        ("brand", "accent"),
        ("brand", "accent-hover"),
        ("brand", "on-accent"),
        ("brand", "subtle"),
        ("focus", "ring"),
        ("surface", "base"),
        ("surface", "inverse"),
        ("surface", "raised"),
        ("surface", "sunken"),
        ("text", "inverse"),
        ("text", "link"),
        ("text", "muted"),
        ("text", "primary"),
    ];
    if let CValue::Obj(ref mut root) = val {
        if let Some(CValue::Obj(ref mut sem)) = root.get_mut("sem") {
            for pair in chain.windows(2) {
                let (g, k) = pair[0];
                let (ng, nk) = pair[1];
                if let Some(CValue::Obj(ref mut group)) = sem.get_mut(g) {
                    if let Some(CValue::Obj(ref mut leaf)) = group.get_mut(k) {
                        leaf.insert("$value".to_string(), CValue::Str(format!("{{sem.{ng}.{nk}}}")));
                    }
                }
            }
        }
    }
    fs::write(&hops_path, fid_canon::to_canonical_bytes(&val).unwrap()).unwrap();
    let rt_hops = ThemeRuntime::load_or_fallback(Some(&d_hops), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_hops.is_fallback());
    assert!(
        rt_hops
            .diagnostics()
            .iter()
            .any(|d| d.code == "UnresolvedAlias" && d.detail.contains("more than 16 alias hops")),
        "expected 16-hop depth diagnostic, got {:?}",
        rt_hops.diagnostics()
    );
}

#[test]
fn tampered_brand_tier_and_display_font_brand_skin_end_to_end() {
    let fx = theme_fixtures_dir();
    let tmp = TempDirGuard::new("brand-tier-e2e");

    // 1. Tampered `brand-tier.json` including `sem.text.value.claimed` -> PackageInvalid fallback.
    let d_claimed = tmp.path().join("pkg-claimed");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_claimed);
    fs::write(
        d_claimed.join("tokens/brand-tier.json"),
        r#"{"format":"fid-design-brand-tier@1","tokens":["sem.brand.accent","sem.text.value.claimed"]}"#,
    )
    .unwrap();
    let rt_claimed = ThemeRuntime::load_or_fallback(Some(&d_claimed), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_claimed.is_fallback());
    assert!(rt_claimed.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 2. Tampered `brand-tier.json` listing 13 tokens -> PackageInvalid fallback.
    let d_13 = tmp.path().join("pkg-13");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_13);
    fs::write(
        d_13.join("tokens/brand-tier.json"),
        r#"{"format":"fid-design-brand-tier@1","tokens":["sem.brand.t0","sem.brand.t1","sem.brand.t2","sem.brand.t3","sem.brand.t4","sem.brand.t5","sem.brand.t6","sem.brand.t7","sem.brand.t8","sem.brand.t9","sem.brand.t10","sem.brand.t11","sem.brand.t12"]}"#,
    )
    .unwrap();
    let rt_13 = ThemeRuntime::load_or_fallback(Some(&d_13), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_13.is_fallback());
    assert!(rt_13.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 3. Valid `type.family.display` in `brand-tier.json` + brand skin override updates only display font across all 4 themes.
    let d_disp = tmp.path().join("pkg-display");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_disp);
    fs::write(
        d_disp.join("tokens/brand-tier.json"),
        r#"{"format":"fid-design-brand-tier@1","tokens":["sem.brand.accent","sem.brand.accent-hover","sem.brand.on-accent","sem.brand.subtle","type.family.display"]}"#,
    )
    .unwrap();
    let mut rt_disp = ThemeRuntime::load_or_fallback(Some(&d_disp), ThemeSetting::Light, ThemeId::Light);
    assert!(!rt_disp.is_fallback(), "display brand-tier package failed: {:?}", rt_disp.diagnostics());
    let before_all: BTreeMap<ThemeId, _> =
        ThemeId::ALL.into_iter().map(|id| (id, rt_disp.tokens_for(id).unwrap().clone())).collect();
    let guard = rt_disp.package().locked_status_guard();
    let disp_skin = RawSkin::parse_json(
        br#"{"format":"fid-shell-skin@1","name":"display-brand","tokens":{"type.family.display":"Acme Display"}}"#,
        None,
        "display-skin",
    )
    .unwrap();
    rt_disp.apply_skin(&disp_skin, &guard).expect("apply display font brand skin");
    for id in ThemeId::ALL {
        let before = &before_all[&id];
        let after = rt_disp.tokens_for(id).unwrap();
        assert_eq!(after.type_scale.get("type.family.display").unwrap().font_family, "Acme Display");
        assert_eq!(after.color, before.color);
        assert_eq!(after.all_bindings, before.all_bindings);
        assert_eq!(after.type_scale.len(), before.type_scale.len());
        for (role, tok) in &before.type_scale {
            if role != "type.family.display" {
                assert_eq!(after.type_scale.get(role), Some(tok), "non-display role {role} changed in {id:?}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn symlink_containment_rejects_pkg_root_dtcg_and_dangling_companions() {
    use std::os::unix::fs::symlink;

    let fx = theme_fixtures_dir();
    let tmp = TempDirGuard::new("symlink-containment");

    // 02c: symlinked package root -> PackageInvalid naming "symbolic link".
    let pkg_link = tmp.path().join("pkg-link");
    symlink(fx.join("pkg-ok"), &pkg_link).unwrap();
    let rt_root = ThemeRuntime::load_or_fallback(Some(&pkg_link), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_root.is_fallback());
    assert!(
        rt_root.diagnostics().iter().any(|d| d.code == "PackageInvalid" && d.detail.contains("symbolic link")),
        "expected symlink root PackageInvalid, got {:?}",
        rt_root.diagnostics()
    );

    // 02b: symlinked DTCG `.tokens.json` -> PackageInvalid naming "symbolic link" (NOT UnresolvedAlias / names.json).
    let d_dtcg = tmp.path().join("pkg-dtcg-symlink");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_dtcg);
    let ext_copy = tmp.path().join("external-color.tokens.json");
    let color_path = d_dtcg.join("tokens/primitive/color.tokens.json");
    fs::copy(&color_path, &ext_copy).unwrap();
    fs::remove_file(&color_path).unwrap();
    symlink(&ext_copy, &color_path).unwrap();
    let rt_dtcg = ThemeRuntime::load_or_fallback(Some(&d_dtcg), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_dtcg.is_fallback());
    assert!(
        rt_dtcg.diagnostics().iter().any(|d| d.code == "PackageInvalid"
            && d.detail.contains("symbolic link")
            && !d.detail.contains("names.json")),
        "expected symlink PackageInvalid ahead of names.json/alias cascades, got {:?}",
        rt_dtcg.diagnostics()
    );

    // Dangling symlink at optional `tokens/palettes/catalogue.json`.
    let d_cat = tmp.path().join("pkg-dangling-cat");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_cat);
    let cat_path = d_cat.join("tokens/palettes/catalogue.json");
    fs::remove_file(&cat_path).unwrap();
    symlink(tmp.path().join("nonexistent/catalogue.json"), &cat_path).unwrap();
    let rt_cat = ThemeRuntime::load_or_fallback(Some(&d_cat), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_cat.is_fallback());
    assert!(
        rt_cat.diagnostics().iter().any(|d| d.code == "PackageInvalid" && d.detail.contains("symbolic link")),
        "expected dangling catalogue symlink PackageInvalid, got {:?}",
        rt_cat.diagnostics()
    );

    // Dangling symlink at optional `tokens/density/compact.json`.
    let d_comp = tmp.path().join("pkg-dangling-compact");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_comp);
    let comp_path = d_comp.join("tokens/density/compact.json");
    fs::remove_file(&comp_path).unwrap();
    symlink(tmp.path().join("nonexistent/compact.json"), &comp_path).unwrap();
    let rt_comp = ThemeRuntime::load_or_fallback(Some(&d_comp), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_comp.is_fallback());
    assert!(
        rt_comp.diagnostics().iter().any(|d| d.code == "PackageInvalid" && d.detail.contains("symbolic link")),
        "expected dangling compact symlink PackageInvalid, got {:?}",
        rt_comp.diagnostics()
    );

    // Dangling symlink at intermediate optional `tokens/palettes` directory.
    let d_pal_dir = tmp.path().join("pkg-dangling-palettes-dir");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_pal_dir);
    let pal_dir = d_pal_dir.join("tokens/palettes");
    fs::remove_dir_all(&pal_dir).unwrap();
    symlink(tmp.path().join("nonexistent/palettes"), &pal_dir).unwrap();
    let rt_pal = ThemeRuntime::load_or_fallback(Some(&d_pal_dir), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_pal.is_fallback());
    assert!(
        rt_pal.diagnostics().iter().any(|d| d.code == "PackageInvalid" && d.detail.contains("symbolic link")),
        "expected dangling palettes dir symlink PackageInvalid, got {:?}",
        rt_pal.diagnostics()
    );
}

#[test]
fn negative_and_overflow_dimensions_fail_closed_while_signed_shadow_offsets_work() {
    let fx = theme_fixtures_dir();
    let tmp = TempDirGuard::new("dim-bounds");

    // 1. Overflowing `type.body.light.fontSize` ("3.4e38pt") -> PackageInvalid fallback.
    let d_font = tmp.path().join("pkg-overflow-font");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_font);
    let type_path = d_font.join("tokens/type.tokens.json");
    let type_json = fs::read_to_string(&type_path).unwrap();
    let bad_font = type_json.replacen("\"fontSize\": \"15px\"", "\"fontSize\": \"3.4e38pt\"", 1);
    assert_ne!(bad_font, type_json);
    fs::write(&type_path, bad_font).unwrap();
    let rt_font = ThemeRuntime::load_or_fallback(Some(&d_font), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_font.is_fallback());
    assert!(rt_font.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 2. Negative `prim.space.1` ("-4px") -> PackageInvalid fallback.
    let d_space = tmp.path().join("pkg-neg-space");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_space);
    let space_path = d_space.join("tokens/space.tokens.json");
    let space_json = fs::read_to_string(&space_path).unwrap();
    let bad_space = space_json.replacen("\"$value\": \"4px\"", "\"$value\": \"-4px\"", 1);
    assert_ne!(bad_space, space_json);
    fs::write(&space_path, bad_space).unwrap();
    let rt_space = ThemeRuntime::load_or_fallback(Some(&d_space), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_space.is_fallback());
    assert!(rt_space.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 3. Negative `elev.1.blur` ("-2px") -> PackageInvalid fallback.
    let d_blur = tmp.path().join("pkg-neg-blur");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_blur);
    let elev_path = d_blur.join("tokens/elevation.tokens.json");
    let elev_json = fs::read_to_string(&elev_path).unwrap();
    let bad_blur = elev_json.replacen("\"blur\": \"3px\"", "\"blur\": \"-2px\"", 1);
    assert_ne!(bad_blur, elev_json);
    fs::write(&elev_path, bad_blur).unwrap();
    let rt_blur = ThemeRuntime::load_or_fallback(Some(&d_blur), ThemeSetting::Light, ThemeId::Light);
    assert!(rt_blur.is_fallback());
    assert!(rt_blur.diagnostics().iter().any(|d| d.code == "PackageInvalid"));

    // 4. Signed negative `elev.1.{offsetX, offsetY, spread}` -> loads cleanly with exact (-1.0, -2.0, -1.0).
    let d_signed = tmp.path().join("pkg-signed-shadow");
    copy_dir_recursive(&fx.join("pkg-ok"), &d_signed);
    let signed_elev_path = d_signed.join("tokens/elevation.tokens.json");
    let mut elev_val = fid_canon::parse_with_limits(elev_json.as_bytes(), 1024 * 1024, 32).unwrap();
    if let CValue::Obj(ref mut root) = elev_val {
        if let Some(CValue::Obj(ref mut elev)) = root.get_mut("elev") {
            if let Some(CValue::Obj(ref mut e1)) = elev.get_mut("1") {
                if let Some(CValue::Obj(ref mut val_obj)) = e1.get_mut("$value") {
                    val_obj.insert("offsetX".to_string(), CValue::Str("-1px".to_string()));
                    val_obj.insert("offsetY".to_string(), CValue::Str("-2px".to_string()));
                    val_obj.insert("spread".to_string(), CValue::Str("-1px".to_string()));
                }
            }
        }
    }
    fs::write(&signed_elev_path, fid_canon::to_canonical_bytes(&elev_val).unwrap()).unwrap();
    let rt_signed = ThemeRuntime::load_or_fallback(Some(&d_signed), ThemeSetting::Light, ThemeId::Light);
    assert!(!rt_signed.is_fallback(), "signed shadow offsets must be accepted: {:?}", rt_signed.diagnostics());
    let e1 = rt_signed.active_tokens().unwrap().elevation.get("elev.1").unwrap();
    assert_eq!((e1.offset_x_px, e1.offset_y_px, e1.spread_px), (-1.0, -2.0, -1.0));
}

#[test]
fn set_theme_via_bus_reconciles_effective_setting_under_scope_precedence() {
    use fid_bus_api::{ApiError, ApiReply, BusCall, BusPort, ChannelInfo, PortKind, PrincipalKind};
    use fid_shell::ShellBus;
    use fid_surface::Outcome;
    use fid_types::Digest;

    struct MockSettingsPort {
        user: Option<String>,
        machine: Option<String>,
    }

    impl BusPort for MockSettingsPort {
        fn channel(&self) -> ChannelInfo {
            ChannelInfo { kind: PortKind::Cli, identity: "user:mock".to_string(), session: "mock-1".to_string() }
        }
        fn principal_kind(&self) -> PrincipalKind {
            PrincipalKind::Human
        }
        fn confirm_human(&mut self) -> Result<(), ApiError> {
            Ok(())
        }
        fn call_cancellable(&mut self, call: &BusCall, _: std::sync::Arc<dyn fid_bus_api::CancelFlag>) -> ApiReply {
            match call.command.as_str() {
                "settings.set_value@1" => {
                    if let CValue::Obj(obj) = &call.params {
                        let scope = match obj.get("scope") {
                            Some(CValue::Str(s)) => s.as_str(),
                            _ => "",
                        };
                        let val = match obj.get("value") {
                            Some(CValue::Str(s)) => s.clone(),
                            _ => String::new(),
                        };
                        match scope {
                            "user" => self.user = Some(val),
                            "machine" => self.machine = Some(val),
                            _ => {}
                        }
                    }
                    ApiReply::Committed { entry: Digest::from_bytes([0x55; 32]), result: Some(CValue::Null) }
                }
                "settings.list_values@1" => {
                    let effective =
                        self.user.clone().or_else(|| self.machine.clone()).unwrap_or_else(|| "system".to_string());
                    let mut row = BTreeMap::new();
                    row.insert("key".to_string(), CValue::Str(ThemeSetting::KEY.to_string()));
                    row.insert("value".to_string(), CValue::Str(effective));
                    ApiReply::Computed { result: Some(CValue::Arr(vec![CValue::Obj(row)])) }
                }
                _ => ApiReply::Computed { result: Some(CValue::Null) },
            }
        }
    }

    let fx = theme_fixtures_dir();
    let mut rt = ThemeRuntime::load_or_fallback(Some(&fx.join("pkg-ok")), ThemeSetting::System, ThemeId::Light);
    let mut bus = ShellBus::new(Box::new(MockSettingsPort { user: None, machine: None }));

    // (a) Committing "machine" = Dark with "user" unset activates Dark and bumps epoch +1.
    let e0 = rt.theme_epoch();
    let env1 = rt.set_theme_via_bus(&mut bus, "machine", ThemeSetting::Dark).expect("machine set");
    assert_eq!(env1.outcome, Outcome::Committed);
    assert_eq!(rt.setting(), ThemeSetting::Dark);
    assert_eq!(rt.active_theme(), ThemeId::Dark);
    assert_eq!(rt.theme_epoch(), e0 + 1);

    // (b) Committing "user" = HighContrast switches to Hc and bumps epoch +1.
    let e1 = rt.theme_epoch();
    let env2 = rt.set_theme_via_bus(&mut bus, "user", ThemeSetting::HighContrast).expect("user set");
    assert_eq!(env2.outcome, Outcome::Committed);
    assert_eq!(rt.setting(), ThemeSetting::HighContrast);
    assert_eq!(rt.active_theme(), ThemeId::Hc);
    assert_eq!(rt.theme_epoch(), e1 + 1);

    // (c) Committing "machine" = Light while "user" = HighContrast commits but leaves setting/theme/epoch unchanged.
    let e2 = rt.theme_epoch();
    let env3 = rt.set_theme_via_bus(&mut bus, "machine", ThemeSetting::Light).expect("shadowed machine set");
    assert_eq!(env3.outcome, Outcome::Committed);
    assert_eq!(rt.setting(), ThemeSetting::HighContrast);
    assert_eq!(rt.active_theme(), ThemeId::Hc);
    assert_eq!(rt.theme_epoch(), e2, "shadowed machine write must not bump theme_epoch");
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
