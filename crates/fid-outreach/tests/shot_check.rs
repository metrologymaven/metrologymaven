//! Screenshot and design artefact acceptance cases for OUTR.BRAND.GUIDE.VISUAL.
use fid_canon::CValue;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Test = Result<(), Box<dyn std::error::Error>>;
fn repo(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(relative)
}
fn fixture(name: &str) -> PathBuf {
    repo("fixtures/outr/brand/visual").join(name)
}
fn check(root: &Path, exit: i32) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
        .args(["shot-check", "--root"])
        .arg(root)
        .arg("--json")
        .output()?;
    assert_eq!(output.status.code(), Some(exit), "{root:?} {output:?}");
    let text = String::from_utf8(output.stdout)?;
    if exit == 2 {
        assert!(text.is_empty())
    } else {
        assert_eq!(fid_canon::canonicalize(text.as_bytes())?, text.trim().as_bytes());
    }
    Ok(text)
}

#[test]
fn ac1_through_ac4_provenance_errors_name_the_image() -> Test {
    let root = fixture("ok");
    assert_eq!(check(&root, 0)?.trim(), r#"{"findings":[],"ok":true}"#);
    for (case, code) in [
        ("no-sidecar", "capture_provenance_missing"),
        ("wrong-digest", "capture_digest_mismatch"),
        ("other-command", "capture_command_invalid"),
    ] {
        let report = check(&fixture(case), 1)?;
        assert_eq!(report, check(&fixture(case), 1)?);
        assert!(report.contains(code) && report.contains("guide/screenshots/overview.png"), "{report}");
    }
    check(&fixture("missing"), 2)?;
    Ok(())
}

#[test]
fn all_raster_extensions_nested_in_screenshots_and_invalid_sidecars() -> Test {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("ignored.png"), "outside")?;
    let shots = root.join("screenshots/detail");
    fs::create_dir_all(&shots)?;
    for ext in ["PNG", "jpg", "JpEg", "webp"] {
        fs::write(shots.join(format!("f.{ext}")), "bytes")?;
    }
    fs::write(shots.join("f.jpg.capture.json"), "{")?;
    fs::write(shots.join("f.PNG.capture.json"), r#"{"command":"capture.take_screenshot@1"}"#)?;
    let report = check(root, 1)?;
    assert_eq!(report.matches("capture_provenance_missing").count(), 3);
    assert_eq!(report.matches("sidecar_parse").count(), 1);
    assert!(report.contains("detail/f.JpEg") && !report.contains("ignored"));
    Ok(())
}

#[test]
fn ac5_proposal_matches_the_design_package() -> Test {
    let text = fs::read_to_string(repo("brand/brand-tier.toml"))?;
    let mut proposal = text.parse::<toml::Table>()?;
    let reference = fs::read(fixture("brand-tier.json"))?;
    assert_eq!(reference, fs::read(repo("design/tokens/brand-tier.json"))?);
    let CValue::Obj(obj) = fid_canon::parse(&reference)? else { return Err("missing brand token object".into()) };
    let Some(CValue::Arr(tokens)) = obj.get("tokens") else { return Err("missing tokens".into()) };
    assert_eq!(proposal.remove("status"), Some(toml::Value::String("proposal".into())));
    assert!(!proposal.is_empty());
    for key in proposal.keys() {
        assert!(tokens.contains(&CValue::Str(key.clone())), "{key}");
    }
    let guide = fs::read_to_string(repo("brand/guidelines/visual.md"))?;
    let color = fid_canon::parse(&fs::read(repo("design/tokens/semantic/color.tokens.json"))?)?;
    let typography = fid_canon::parse(&fs::read(repo("design/tokens/type.tokens.json"))?)?;
    for token in guide.split('\x60').skip(1).step_by(2) {
        let mut current = if token.starts_with("type.") {
            &typography
        } else if token.starts_with("sem.") {
            &color
        } else {
            continue;
        };
        for key in token.split('.') {
            let CValue::Obj(table) = current else { return Err(format!("missing {token}").into()) };
            current = table.get(key).ok_or_else(|| format!("missing {token}"))?;
        }
        assert!(matches!(current,CValue::Obj(t) if t.contains_key("$value")), "{token}");
    }
    Ok(())
}

#[test]
fn ac6_every_listed_size_has_both_themes() -> Test {
    let text = fs::read_to_string(repo("brand/assets/logo/variants.toml"))?;
    let manifest = text.parse::<toml::Table>()?;
    let list = manifest.get("variant").and_then(toml::Value::as_array).ok_or("missing variants")?;
    let mut rasters = BTreeSet::new();
    for variant in list {
        if variant.get("kind").and_then(toml::Value::as_str) != Some("raster") {
            continue;
        }
        let size = variant.get("size_px").and_then(toml::Value::as_integer).ok_or("missing size")?;
        let theme = variant.get("theme").and_then(toml::Value::as_str).ok_or("missing theme")?;
        assert!(rasters.insert((size, theme)), "duplicate raster");
    }
    let sizes = [32, 64, 128, 256, 512];
    let themes = ["light", "dark"];
    assert_eq!(rasters, sizes.into_iter().flat_map(|size| themes.map(|theme| (size, theme))).collect());
    let guide = fs::read_to_string(repo("brand/guidelines/visual.md"))?;
    let sizes = sizes.map(|size| size.to_string()).join(", ");
    assert!(guide.contains(&format!("raster sizes of {sizes} px for both {} themes", themes.join(" and "))));
    Ok(())
}
