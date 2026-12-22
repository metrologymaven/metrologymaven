//! Validate the existing project-owned PDF font assets. No font parsing.
use serde_json::{json, Map, Value};
use std::{env, error::Error, fs, path::PathBuf};
#[path = "src/style/font_check.rs"]
mod font_check;
const DESIGN: &str = "../../design";

/// The typed form of the published UX.REPORT.STYLE set, whose values are all token references.
/// Print sizes, type faces and outcome words are resolved here; colours stay token references.
/// Rule weights, the zebra colour, glyphs and fill patterns have no field in `StyleSet` yet.
fn adopt(source: &Value) -> Result<Value, Box<dyn Error>> {
    let read = |file: &str| -> Result<Value, Box<dyn Error>> {
        Ok(serde_json::from_slice(&fs::read(format!("{DESIGN}/{file}"))?)?)
    };
    let tokens = [
        read("tokens/print.tokens.json")?,
        read("tokens/type.tokens.json")?,
        read("tokens/semantic/color.tokens.json")?,
    ];
    let icons = read("icons/index.json")?;
    // A name that is missing, or an alias where a print value is needed, stops the build.
    let value = |reference: &Value| -> Result<Value, Box<dyn Error>> {
        let text = reference.as_str().ok_or("print style value is no text")?;
        let name = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')).ok_or("print style value is no token")?;
        let found = tokens.iter().find_map(|t| name.split('.').try_fold(t, |node, key| node.get(key))?.get("$value"));
        Ok(found.ok_or_else(|| format!("print style token {name} is not there"))?.clone())
    };
    let colour = |reference: &Value| value(reference).map(|_| reference.clone());
    let object = |v: &Value, what: &str| v.as_object().cloned().ok_or(format!("print style has no {what}"));

    let mut roles = Map::new();
    for (role, r) in object(&source["roles"], "roles")? {
        let face = value(&r["font"])?;
        let family = face["fontFamily"].as_str().ok_or("print face has no family")?;
        let weight = face["fontWeight"].as_u64().ok_or("print face has no weight")?;
        // The two bundled print families stand for the screen families, at the nearer of their weights.
        let font = if family.ends_with(" Mono") { "Maven Report Mono" } else { "Maven Report Sans" };
        let style = if weight >= 600 { "Bold" } else { "Regular" };
        let size = centipoints(&value(&r["size"])?)?;
        let entry = json!({ "font": font, "style": style, "size": size, "colour": colour(&r["colour"])? });
        roles.insert(role.replace('.', "_"), entry);
    }
    let mut outcomes = Map::new();
    for (outcome, o) in object(&source["outcomes"], "outcomes")? {
        let id = value(&o["text"])?;
        let icon = icons["icons"].as_array().and_then(|all| all.iter().find(|i| i["a11y_id"] == id));
        let word = icon.and_then(|i| i["a11y_en"].as_str()).ok_or("print outcome has no word")?;
        outcomes.insert(outcome, json!({ "colour": colour(&o["fill"])?, "symbol": word }));
    }
    let table = &source["table"];
    colour(&table["zebra"])?;
    Ok(json!({
        "format": source["format"],
        "roles": roles,
        "table": {
            "rule": colour(&table["rule_colour"])?,
            "header_fill": colour(&table["header_fill"])?,
            "zebra": true,
        },
        "outcomes": outcomes,
    }))
}

/// `"9.5pt"` as 950.
fn centipoints(size: &Value) -> Result<u32, Box<dyn Error>> {
    let text = size.as_str().and_then(|s| s.strip_suffix("pt")).ok_or("print size is not in pt")?;
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if frac.len() > 2 {
        return Err("print size is finer than 0.01 pt".into());
    }
    Ok(format!("{whole}{frac:0<2}").parse()?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);
    let allow = "../../house-rules/spdx-allowlist.toml";
    let manifest = "bundled-fonts.json";
    let ux = "../../design/report/style.json";
    println!("cargo:rerun-if-changed=../../design/icons/index.json");
    for p in [
        allow,
        manifest,
        "style-provisional.json",
        "../../design/report",
        "../../design/tokens",
        "src/style/font_check.rs",
    ] {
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
    if !provisional {
        style = adopt(&style)?;
    }
    style["provisional"] = Value::Bool(provisional);
    let canonical = fid_canon::canonicalize(&raw)?;
    style["digest"] = Value::String(fid_canon::digest_bytes(&canonical).to_string());
    fs::write(out.join("report-style.json"), serde_json::to_vec(&style)?)?;
    Ok(())
}
