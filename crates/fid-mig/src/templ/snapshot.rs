//! Immutable, journaled template versions. Reopen reconstructs the report
//! template from the validated map, without re-reading a local workbook.
use super::*;
use fid_types::PrincipalKind;
type Fields = BTreeMap<String, CValue>;
fn text<'a>(o: &'a Fields, k: &str) -> Result<&'a str> {
    match o.get(k) {
        Some(Str(s)) => Ok(s),
        _ => Err("template_store_invalid".into()),
    }
}
fn uuid(o: &Fields, key: &str) -> Result<Uuid> {
    Uuid::parse(text(o, key)?).map_err(|_| "template_store_invalid".into())
}
impl Version {
    pub fn reference(&self) -> String {
        let prefix = if matches!(self.branch, Branch::Working) { "working" } else { "proposed" };
        format!("{prefix}/{}@{}", self.template, self.version)
    }
}
impl Store {
    /// Snapshot contains the map and bounded text. No executable package parts.
    pub fn snapshot(&self, v: &Version) -> Result<CValue> {
        let d = self.draft(v)?;
        Ok(obj([
            ("template_version", s(v.reference())),
            ("template", s(v.template)),
            ("page", s(d.ids.page)),
            ("block", s(d.ids.block)),
            ("name", s(&d.name)),
            ("source", s(&d.source)),
            ("provenance", d.provenance.value()),
            ("form_map", d.form.json.clone()),
            ("form_map_digest", s(d.form.digest.as_str())),
            ("template_digest", s(digest(&d.template_bytes()?).as_str())),
        ]))
    }
    /// Only trusted, authenticated journal data is accepted by the host here.
    pub fn replay_snapshot(&mut self, value: &CValue) -> Result<Version> {
        let Obj(o) = value else { return Err("template_store_invalid".into()) };
        let Some(Obj(p)) = o.get("provenance") else { return Err("template_store_invalid".into()) };
        let form = map::restore(o.get("form_map").ok_or("template_store_invalid")?)?;
        if form.digest.as_str() != text(o, "form_map_digest")? {
            return Err("digest_mismatch".into());
        }
        let provenance = match text(p, "state")? {
            "human" => Provenance::Human,
            "proposed" if p.contains_key("script") => {
                Provenance::Proposed { by: text(p, "script")?.into(), session: None }
            }
            "proposed" => {
                Provenance::Proposed { by: text(p, "agent")?.into(), session: Some(text(p, "session")?.into()) }
            }
            "adopted" if text(p, "digest")? == form.digest.as_str() => {
                let kind = match p.get("kind") {
                    None => PrincipalKind::Human,
                    Some(_) => match text(p, "kind")? {
                        "agent" => PrincipalKind::Agent,
                        "script" => PrincipalKind::Script,
                        _ => return Err("template_store_invalid".into()),
                    },
                };
                Provenance::Adopted { by: text(p, "by")?.into(), kind, at: text(p, "at")?.into(), digest: form.digest }
            }
            _ => return Err("template_store_invalid".into()),
        };
        let cmd = if matches!(provenance, Provenance::Adopted { .. }) { adopt::COMMAND } else { map::COMMAND };
        let ids = Observations { template: uuid(o, "template")?, page: uuid(o, "page")?, block: uuid(o, "block")? };
        let draft = Draft { ids, name: text(o, "name")?.into(), source: text(o, "source")?.into(), form, provenance };
        if digest(&draft.template_bytes()?).as_str() != text(o, "template_digest")? {
            return Err("digest_mismatch".into());
        }
        let v = self.save(draft, cmd)?;
        if v.reference() != text(o, "template_version")? {
            return Err("template_store_invalid".into());
        }
        Ok(v)
    }
}
