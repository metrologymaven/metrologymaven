//! Explicit, public, versioned K-field allow-list. No field description copied from a standard.
use super::*;
pub const TABLE: &str = include_str!("aqdef-kset@1.toml");
pub const NOTICE: &str = "not Q-DAS certified";
pub struct Row {
    pub level: String,
    pub kind: String,
    pub max: usize,
    pub maps_to: String,
    pub description: String,
    pub source: String,
}
pub struct Table {
    pub fields: BTreeMap<String, Row>,
    profiles: BTreeMap<String, BTreeSet<String>>,
    piweb_support: String,
    dfq_import: String,
}
fn good_url(s: &str) -> bool {
    s.starts_with("https://") && s.len() > 12 && !s.contains(char::is_whitespace)
}
pub fn load(text: &str) -> Result<Table> {
    let doc = text.parse::<toml::Table>().map_err(|_| "kset_invalid")?;
    let get = |k: &str| doc.get(k).and_then(toml::Value::as_str).unwrap_or("").to_owned();
    let mut fields = BTreeMap::new();
    for (k, row) in doc.get("field").and_then(toml::Value::as_table).ok_or("kset_invalid")? {
        if k.len() != 5 || !k.starts_with('K') || !k.bytes().skip(1).all(|b| b.is_ascii_digit()) {
            return Err("kset_invalid".into());
        }
        let field = |key: &str| row.get(key).and_then(toml::Value::as_str).unwrap_or("").to_owned();
        let source = field("source");
        if !good_url(&source) {
            return Err("kfield_source_missing".into());
        }
        let max = row
            .get("max_len")
            .and_then(toml::Value::as_integer)
            .filter(|n| (1..=65535).contains(n))
            .ok_or("kset_invalid")? as usize;
        let r = Row {
            level: field("level"),
            kind: field("type"),
            max,
            maps_to: field("maps_to"),
            description: field("description"),
            source,
        };
        if !matches!(r.level.as_str(), "part" | "char" | "value")
            || !matches!(r.kind.as_str(), "text" | "int" | "decimal")
            || r.maps_to.is_empty()
            || r.description.is_empty()
        {
            return Err("kset_invalid".into());
        }
        fields.insert(k.clone(), r);
    }
    let mut profiles = BTreeMap::new();
    for key in ["default", "piweb"] {
        let mut profile = BTreeSet::new();
        for id in doc.get(key).and_then(toml::Value::as_array).ok_or("kfield_profile_unknown")? {
            let id = id.as_str().ok_or("kfield_profile_unknown")?;
            if !fields.contains_key(id) || !profile.insert(id.to_string()) {
                return Err("kfield_profile_unknown".into());
            }
        }
        profiles.insert(key.to_string(), profile);
    }
    if get("version") != "aqdef-kset@1"
        || Digest::from_bytes(fid_canon::digest_bytes(text.replace("\r\n", "\n").as_bytes()).0).as_str()
            != include_str!("aqdef-kset.lock").trim()
    {
        return Err("kset_version_not_bumped".into());
    }
    Ok(Table { fields, profiles, piweb_support: get("piweb_support"), dfq_import: get("dfq_import") })
}
impl Table {
    pub fn profile(&self, name: &str) -> Result<&BTreeSet<String>> {
        self.profiles.get(name).ok_or_else(|| "kfield_profile_unknown".into())
    }
    pub fn piweb_available(&self) -> bool {
        good_url(&self.piweb_support)
            && good_url(&self.dfq_import)
            && self.profile("piweb").is_ok_and(|p| {
                !p.is_empty() && p.iter().all(|k| self.fields.get(k).is_some_and(|r| good_url(&r.source)))
            })
    }
    pub fn docs(&self) -> String {
        let mut out=format!("# AQDEF subset 1\n\nMetrology Maven is {NOTICE}. This profile uses UTF-8 combined DFQ files with indexed K-lines. Decimal lengths are local limits.\n\n[ZEISS describes QDAS support]({}). [Users report importing DFQ files]({}). PiWeb import not verified by the vendor. If references are missing, use a format plugin for PiWeb.\n\n| Field | Meaning | Level | Type | Limit | Mapping | Profiles |\n|---|---|---|---|---|---|---|\n",self.piweb_support,self.dfq_import);
        for (k, r) in &self.fields {
            let profiles = self
                .profiles
                .iter()
                .filter(|(_, p)| p.contains(k))
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "| [{k}]({}) | {} | {} | {} | {} | {} | {profiles} |\n",
                r.source, r.description, r.level, r.kind, r.max, r.maps_to
            ))
        }
        out
    }
}
