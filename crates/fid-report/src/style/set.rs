//! Typed style edits. Only presentation state crosses this boundary.
use super::font::{FontError, FontRef};
use crate::doc::{Report, TemplateRef};
use crate::tmpl::{
    format::TemplateId,
    ver::{self, BuiltinRegistry, SaveSource, TemplateBackend, TemplateEvent, TemplateIndex},
};
use fid_types::Digest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid(String),
    NotFound,
    Font(FontError),
    Conflict,
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "report.style_invalid",
            Self::NotFound => "report.not_found",
            Self::Font(e) => e.code(),
            Self::Conflict => "conflict/head_moved",
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "{}: {why}", self.code()),
            Self::NotFound | Self::Font(_) | Self::Conflict => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for Error {}
pub(crate) fn invalid(s: &str) -> Error {
    Error::Invalid(s.into())
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub size: u32,
    pub colour: String,
    pub font: FontRef,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub colour: String,
    pub symbol: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableStyle {
    pub rule: String,
    pub header_fill: String,
    pub zebra: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleSet {
    pub name: String,
    pub format: String,
    pub provisional: bool,
    #[serde(with = "super::wire_digest")]
    pub digest: Digest,
    pub roles: BTreeMap<String, Role>,
    pub table: TableStyle,
    pub outcomes: BTreeMap<String, Outcome>,
    pub logo: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Patch {
    Size(String, u32),
    Colour(String, String),
    Font(String, FontRef),
    Symbol(String, String),
    OutcomeColour(String, String),
    Logo(Option<Digest>),
    Table(TableStyle),
}
impl Patch {
    pub fn path(&self) -> String {
        match self {
            Self::Size(k, _) => format!("{k}.size"),
            Self::Colour(k, _) => format!("{k}.colour"),
            Self::Font(k, _) => format!("{k}.font"),
            Self::Symbol(k, _) => format!("{k}.symbol"),
            Self::OutcomeColour(k, _) => format!("{k}.colour"),
            Self::Logo(_) => "logo".into(),
            Self::Table(_) => "table".into(),
        }
    }
}
fn token(s: &str) -> bool {
    let Some(t) = s.strip_prefix('{').and_then(|x| x.strip_suffix('}')) else { return false };
    t.len() < 128
        && t.contains('.')
        && t.split('.').all(|k| !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)))
}
fn colour(s: &str) -> bool {
    token(s) || s.strip_prefix('#').is_some_and(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn label(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 256 && !v.chars().any(fid_types::text::is_forbidden_char)
}
const ROLES: [&str; 8] =
    ["title", "heading", "body", "table_header", "table_body", "footnote", "balloon_number", "characteristic_id"];
const OUTCOMES: [&str; 4] = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE"];
pub fn points(t: &str) -> Result<u32, Error> {
    let t = t.strip_suffix("pt").ok_or_else(|| invalid("size"))?;
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if whole.is_empty()
        || whole.len() > 2
        || frac.len() > 2
        || t.ends_with('.')
        || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return Err(invalid("size"));
    }
    let n = format!("{whole}{frac:0<2}").parse::<u32>().map_err(|_| invalid("size"))?;
    if !(600..=7200).contains(&n) {
        return Err(invalid("size"));
    }
    Ok(n)
}
impl StyleSet {
    pub fn validate(&self) -> Result<(), Error> {
        if !label(&self.name) || self.format != "report-style@1" {
            return Err(invalid("name"));
        }
        if self.roles.len() != ROLES.len() || self.outcomes.len() != OUTCOMES.len() {
            return Err(invalid("roles"));
        }
        for role in ROLES {
            let r = self.roles.get(role).ok_or_else(|| invalid(role))?;
            if !(600..=7200).contains(&r.size) {
                return Err(invalid(&format!("{role}.size")));
            }
            if !colour(&r.colour) {
                return Err(invalid(&format!("{role}.colour")));
            }
            if !label(&r.font.family) || !label(&r.font.style) {
                return Err(invalid("font"));
            }
        }
        for k in OUTCOMES {
            let o = self.outcomes.get(k).ok_or_else(|| invalid(k))?;
            if !token(&o.colour) || !label(&o.symbol) {
                return Err(invalid(k));
            }
        }
        if !colour(&self.table.rule) || !colour(&self.table.header_fill) {
            return Err(invalid("table"));
        }
        if self.logo.as_ref().is_some_and(|s| !Digest::is_valid(s)) {
            return Err(invalid("logo"));
        }
        Ok(())
    }
    pub fn edited<'a>(&self, patches: impl IntoIterator<Item = &'a Patch>) -> Result<Self, Error> {
        let mut s = self.clone();
        for p in patches {
            match p {
                Patch::Size(k, n) => s.roles.get_mut(k).ok_or_else(|| invalid(k))?.size = *n,
                Patch::Font(k, f) => s.roles.get_mut(k).ok_or_else(|| invalid(k))?.font = f.clone(),
                Patch::Colour(k, c) => s.roles.get_mut(k).ok_or_else(|| invalid(k))?.colour = c.clone(),
                Patch::Symbol(k, t) => s.outcomes.get_mut(k).ok_or_else(|| invalid(k))?.symbol = t.clone(),
                Patch::OutcomeColour(k, c) => s.outcomes.get_mut(k).ok_or_else(|| invalid(k))?.colour = c.clone(),
                Patch::Logo(d) => s.logo = d.map(|v| v.to_string()),
                Patch::Table(t) => s.table = t.clone(),
            }
        }
        s.validate()?;
        Ok(s)
    }
    pub fn encode(&self) -> Result<String, Error> {
        self.validate()?;
        let b = serde_json::to_vec(self).map_err(|_| invalid("style"))?;
        // Integer sizes stay JSON integers in the embedded typed style.
        String::from_utf8(b).map_err(|_| invalid("style"))
    }
    pub fn decode(raw: &str) -> Result<Self, Error> {
        if raw.len() > 65536 {
            return Err(invalid("style"));
        }
        let s: Self = serde_json::from_str(raw).map_err(|_| invalid("style"))?;
        s.validate()?;
        Ok(s)
    }
}
/// Pin a new style to the next immutable project template version. The
/// unchanged layout stays in the existing CAS. The single save event contains
/// both the layout reference and the full validated presentation data.
pub fn save_style(
    backend: &mut dyn TemplateBackend,
    builtins: &BuiltinRegistry,
    template: TemplateId,
    name: &str,
    s: &StyleSet,
) -> Result<TemplateRef, Error> {
    if builtins.is_locked(&template) {
        return Err(invalid("locked"));
    }
    let mut saved = s.clone();
    saved.name = name.to_owned();
    let data = saved.encode()?;
    let ix =
        TemplateIndex::fold(&backend.template_events().map_err(|_| Error::NotFound)?).map_err(|_| Error::Conflict)?;
    let prev = ix.latest(&template).ok_or(Error::NotFound)?;
    let next = TemplateRef { version: ix.next_version(&template).map_err(|_| Error::Conflict)?, ..prev };
    let bytes = backend.object(&prev.digest).map_err(|_| Error::NotFound)?.ok_or(Error::NotFound)?;
    let source = SaveSource::Style { data };
    backend
        .commit_save(bytes, Some((prev.version, prev.digest)), TemplateEvent::Save { template: next, source })
        .map_err(|_| Error::Conflict)?;
    Ok(next)
}
pub fn inherited(backend: &dyn ver::TemplateBackend, r: &Report) -> Result<StyleSet, Error> {
    if let Some(reference) = r.template_ref() {
        return from_template(backend, reference);
    }
    super::defaults::built_in()
}
pub fn from_template(backend: &dyn TemplateBackend, reference: TemplateRef) -> Result<StyleSet, Error> {
    for event in backend.template_events().map_err(|_| Error::NotFound)? {
        if let TemplateEvent::Save { template, source: SaveSource::Style { data } } = event {
            if template == reference {
                return StyleSet::decode(&data);
            }
        }
    }
    super::defaults::built_in()
}
