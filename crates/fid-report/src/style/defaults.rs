//! UX source or explicitly provisional print style. No runtime path lookups.
use super::{font, set::*};
use fid_types::Digest;
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize)]
struct InputRole {
    font: String,
    style: String,
    size: u32,
    colour: String,
}
#[derive(Deserialize)]
struct File {
    format: String,
    provisional: bool,
    digest: String,
    roles: BTreeMap<String, InputRole>,
    table: TableStyle,
    outcomes: BTreeMap<String, Outcome>,
}
pub fn built_in() -> Result<StyleSet, Error> {
    load(include_bytes!(concat!(env!("OUT_DIR"), "/report-style.json")))
}

/// The implicit starting style of journal edits written before UX.REPORT.STYLE.
pub fn legacy_provisional() -> Result<StyleSet, Error> {
    load(include_bytes!(concat!(env!("OUT_DIR"), "/report-style-legacy.json")))
}

fn load(bytes: &[u8]) -> Result<StyleSet, Error> {
    let f: File = serde_json::from_slice(bytes).map_err(|_| invalid("artifact"))?;
    let mut roles = BTreeMap::new();
    for (id, r) in f.roles {
        roles.insert(
            id,
            Role { size: r.size, colour: r.colour, font: font::reference(&r.font, &r.style).map_err(Error::Font)? },
        );
    }
    let s = StyleSet {
        name: "default".into(),
        roles,
        table: f.table,
        outcomes: f.outcomes,
        logo: None,
        provisional: f.provisional,
        format: f.format,
        digest: Digest::parse(&f.digest).map_err(|_| invalid("digest"))?,
    };
    s.validate()?;
    Ok(s)
}
