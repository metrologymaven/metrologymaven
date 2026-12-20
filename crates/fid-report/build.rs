//! Validate the existing project-owned PDF font assets. No font parsing.
use serde_json::Value;
use std::{env, error::Error, fs, path::PathBuf};
#[path = "src/style/font_check.rs"]
mod font_check;
fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);
    let allow = "../../house-rules/spdx-allowlist.toml";
    let manifest = "bundled-fonts.json";
    let ux = "../../design/report/style.json";
    for p in [allow, manifest, "style-provisional.json", "../../design/report", "src/style/font_check.rs"] {
        println!("cargo:rerun-if-changed={p}")
    }
    let toml = fs::read_to_string(allow)?.parse::<toml::Value>()?;
    let ids: Vec<_> = toml
        .get("asset_licences")
        .and_then(|v| v.as_array())
        .ok_or("missing asset licences")?
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(manifest)?)?;
    let mut keys = std::collections::BTreeSet::new();
    if rows.len() != 4 {
        return Err("expected four bundled print font faces".into());
    }
    for (i, row) in rows.into_iter().enumerate() {
        let get = |key: &str| row[key].as_str().ok_or("missing font manifest key");
        let (file, family, style, licence, digest) =
            (get("file")?, get("family")?, get("style")?, get("licence")?, get("digest")?);
        if !file.ends_with(".ttf")
            || file.contains(['/', '\\', ':'])
            || !keys.insert((family.to_owned(), style.to_owned()))
        {
            return Err("invalid print font entry".into());
        }
        let p = format!("../fid-report-pdf/assets/fonts/{file}");
        println!("cargo:rerun-if-changed={p}");
        if fs::metadata(&p)?.len() > font_check::MAX {
            return Err("oversized print font".into());
        }
        let bytes = fs::read(&p)?;
        font_check::check(&ids, licence, digest, &bytes)?;
        for (key, v) in [("FAMILY", family), ("STYLE", style), ("DIGEST", digest), ("ASSET", &p)] {
            if v.contains(['\n', '\r']) {
                return Err("invalid font metadata".into());
            }
            println!("cargo:rustc-env=REPORT_FONT_{i}_{key}={v}");
        }
    }
    let provisional = !std::path::Path::new(ux).try_exists()?;
    let raw = fs::read(if provisional { "style-provisional.json" } else { ux })?;
    let mut style: Value = serde_json::from_slice(&raw)?;
    if style["format"] != "report-style@1" {
        return Err("unknown print style schema".into());
    }
    style["provisional"] = Value::Bool(provisional);
    let canonical = fid_canon::canonicalize(&raw)?;
    style["digest"] = Value::String(fid_canon::digest_bytes(&canonical).to_string());
    fs::write(out.join("report-style.json"), serde_json::to_vec(&style)?)?;
    Ok(())
}
