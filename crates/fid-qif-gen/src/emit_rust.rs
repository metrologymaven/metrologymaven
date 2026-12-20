//! Deterministic Rust emitter. One compact invocation per generated concrete type.
//! Areas are grouped in modules to keep all file names short on Windows.
use fid_qif_ir::{shape::Shape, SchemaIr, TypeKind};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
pub type Files = BTreeMap<String, Vec<u8>>;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub fn emit(ir: &SchemaIr, manifest: &Digest) -> Result<Files, &'static str> {
    let mut files = Files::new();
    let header = format!("// qif-gen {VERSION} {}\n", manifest.as_str());
    let mut lib = format!("{header}{}", include_str!("model.rs.in").replace("\r\n", "\n"));
    let mut areas = BTreeMap::<String, String>::new();
    let mut roots = vec![];
    let mut count = String::new();
    for (key, t) in &ir.types {
        let name = ir.names.get(key).ok_or("missing_type_name")?;
        if !valid(name) {
            return Err("invalid_type_name");
        }
        let area = t.source.file.rsplit('/').next().unwrap_or("other").trim_end_matches(".xsd").to_ascii_lowercase();
        if !valid(&area) {
            return Err("invalid_area_name");
        }
        let body = areas.entry(area).or_default();
        let kind = if t.kind == TypeKind::Complex { "model" } else { "simple" };
        body.push_str(&format!("{kind}!({name}, {key:?});\n"));
        count.push_str(&format!("stringify!({name}),\n"));
        if matches!(
            name.as_str(),
            "QIFDocumentType" | "CharacteristicAspectsListsType" | "ResultsType" | "MeasurementResultsType"
        ) {
            roots.push(format!("{name:?}"))
        }
        let shape = Shape::new(ir, t);
        let variants: BTreeSet<_> = shape
            .children
            .iter()
            .filter(|c| c.ordered || c.substitution)
            .map(|c| crate::flat::to_emit_name(&c.name.local))
            .collect();
        if !variants.is_empty() {
            body.push_str(&format!("pub enum {name}Choice {{\n"));
            for variant in variants {
                if !valid(&variant) {
                    return Err("invalid_variant");
                }
                body.push_str(&format!("    {variant}(Content),\n"))
            }
            body.push_str("}\n");
        }
    }
    let mut cargo = format!("# qif-gen {VERSION} {}\n", manifest.as_str());
    cargo.push_str(
        r#"[package]
name = "fid-qif-model"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
repository.workspace = true
publish = false

[dependencies]
fid-xml = { path = "../fid-xml" }
fid-io-reg = { path = "../fid-io-reg" }
fid-qif-ir = { path = "../fid-qif-ir" }

[lints]
workspace = true

[features]
"#,
    );
    let features = areas.keys().map(|s| format!("{s:?}")).collect::<Vec<_>>();
    cargo.push_str(&format!("default = [{}]\n", features.join(", ")));
    for (area, body) in areas {
        cargo.push_str(&format!("{area} = []\n"));
        lib.push_str(&format!("\n#[cfg(feature = \"{area}\")]\n#[rustfmt::skip]\npub mod {area};\n#[cfg(feature = \"{area}\")]\npub use {area}::*;\n"));
        files.insert(format!("src/{area}.rs"), format!("{header}use super::*;\n{body}").into_bytes());
    }
    let count_cfg = features.iter().map(|s| format!("feature = {s}")).collect::<Vec<_>>().join(", ");
    lib.push_str(&format!("\n#[rustfmt::skip]\n#[cfg(all(test, {count_cfg}))]\n#[test]\nfn emitted_count() {{\nlet names = [\n{count}];\nassert_eq!(schema().map(|s|s.types.len()), Ok(names.len()));\n}}\n"));
    files.insert("src/lib.rs".into(), lib.into_bytes());
    files.insert("Cargo.toml".into(), cargo.into_bytes());
    files.insert("p0-subset.toml".into(), format!("roots = [{}]\n", roots.join(", ")).into_bytes());
    files.insert(".gitattributes".into(), b"* -text\n".to_vec());
    Ok(files)
}
fn valid(name: &str) -> bool {
    !name.is_empty()
        && name != "Self"
        && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
}
