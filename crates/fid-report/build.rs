//! Validate the bundled PDF fonts and embed the resolved print style. No font parsing.
use serde_json::Value;
use std::{env, error::Error, fs, io::Read, path::PathBuf};
#[path = "src/style/font_check.rs"]
mod font_check;
#[path = "src/style/import.rs"]
mod import;
#[path = "src/style/schema.rs"]
mod schema;

fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);
    let allow = "../../house-rules/spdx-allowlist.toml";
    let manifest = "bundled-fonts.json";
    let ux = "../../design/report/style.json";
    for p in [allow, manifest, "style-provisional.json", "../../design", "src/style"] {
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
    // Pre-UX journal entries implicitly used this style. Keep it available
    // for exact replay even when the published default has superseded it.
    let legacy = embed("style-provisional.json", true, &keys)?;
    fs::write(out.join("report-style-legacy.json"), &legacy)?;
    let current = if std::path::Path::new(ux).try_exists()? { embed(ux, false, &keys)? } else { legacy };
    fs::write(out.join("report-style.json"), current)?;
    Ok(())
}

fn embed(
    path: &str,
    provisional: bool,
    keys: &std::collections::BTreeSet<(String, String)>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let file = fs::File::open(path)?;
    let mut raw = Vec::new();
    const MAX_STYLE: u64 = 1024 * 1024;
    file.take(MAX_STYLE + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_STYLE {
        return Err("oversized print style".into());
    }
    // Pin the UX artifact itself, before adapting its fields to the saved report format.
    let canonical = fid_canon::canonicalize(&raw)?;
    let mut style: Value = serde_json::from_slice(&canonical)?;
    if style["format"] != "report-style@1" {
        return Err("unknown print style schema".into());
    }
    if !provisional {
        let package = fid_design_pkg::Package::load(std::path::Path::new("../../design"))?;
        import::resolve(&mut style, &package, keys)?;
    }
    style["provisional"] = Value::Bool(provisional);
    style["digest"] = Value::String(fid_canon::digest_bytes(&canonical).to_string());
    Ok(serde_json::to_vec(&style)?)
}
