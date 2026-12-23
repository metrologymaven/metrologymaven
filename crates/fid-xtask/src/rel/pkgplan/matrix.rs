//! PLAT.MATRIX.FILE v1 is an input artefact. Match the producer's range
//! validation even for tiers and phases that will be filtered out.

use crate::plat_matrix_tiers::Tier;
use std::collections::BTreeMap;
use toml::{Table, Value};

type Version = [u32; 4];

fn version(text: &str) -> Result<Version, String> {
    let mut parts = [0; 4];
    for (i, field) in text.split('.').enumerate() {
        if field.len() > 10 || !field.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid OS version".into());
        }
        *parts.get_mut(i).ok_or("too many version components")? = field.parse().map_err(|_| "invalid OS version")?;
    }
    Ok(parts)
}

fn phase(name: &str) -> Result<usize, String> {
    ["P0", "P1a", "P1b", "P2", "P3", "P4", "later"]
        .iter()
        .position(|p| *p == name)
        .ok_or_else(|| "invalid phase".into())
}

/// The build target of a system and architecture.
pub(in crate::rel) fn target(os: &str, arch: &str) -> Result<String, String> {
    if !matches!(arch, "x86_64" | "aarch64") {
        return Err("invalid architecture".into());
    }
    let host = match os {
        "windows" => "pc-windows-msvc",
        "macos" => "apple-darwin",
        "ubuntu" | "debian" | "fedora" | "rhel" => "unknown-linux-gnu",
        _ => return Err("invalid OS".into()),
    };
    Ok(format!("{arch}-{host}"))
}

/// Different OS versions on the same architecture use the same file. Its
/// build obligation is the strongest of the currently effective tiers.
pub(super) fn platforms<'a>(doc: &'a Table, current: &str) -> Result<BTreeMap<(&'a str, &'a str), Tier>, String> {
    let current = phase(current)?;
    if doc.get("schema_version").and_then(Value::as_integer) != Some(1)
        || doc.keys().any(|k| !matches!(k.as_str(), "schema_version" | "row"))
    {
        return Err("unsupported matrix schema".into());
    }
    let rows = doc.get("row").and_then(Value::as_array).filter(|r| r.len() <= 10_000).ok_or("invalid matrix rows")?;
    let mut ranges = Vec::new();
    let mut tiers = BTreeMap::new();
    for row in rows {
        let r = row.as_table().ok_or("invalid matrix row")?;
        let field = |k: &str| r.get(k).and_then(Value::as_str).ok_or_else(|| format!("invalid matrix {k}"));
        if r.keys().any(|k| {
            !matches!(k.as_str(), "os" | "arch" | "version_min" | "version_max" | "tier" | "since_phase" | "notes")
        }) || field("notes")?.len() > 4096
        {
            return Err("invalid matrix fields".into());
        }
        let pair = (field("os")?, field("arch")?);
        target(pair.0, pair.1)?;
        let start = version(field("version_min")?)?;
        let end = r.get("version_max").map(|v| version(v.as_str().ok_or("invalid version_max")?)).transpose()?;
        if end.is_some_and(|v| v <= start) {
            return Err("empty version range".into());
        }
        ranges.push((pair, start, end));
        let name = field("tier")?;
        let tier = Tier::ALL.into_iter().find(|t| t.name() == name).ok_or("invalid tier")?;
        if phase(field("since_phase")?)? <= current && tier != Tier::Tier3 {
            let strongest = tiers.entry(pair).or_insert(tier);
            *strongest = tier.min(*strongest);
        }
    }
    ranges.sort();
    for ((a, _, end), (b, start, _)) in ranges.iter().zip(ranges.iter().skip(1)) {
        if a == b && end.is_none_or(|v| v > *start) {
            return Err("overlapping support matrix rows".into());
        }
    }
    Ok(tiers)
}
