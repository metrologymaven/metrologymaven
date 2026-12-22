//! Registry schemas and JSON dispatch for the catalog commands on the command line. No agent has them (D-083, item 12): the
//! catalog holds the results of every project of the user.
use crate::{
    index::Status,
    query::{CatalogQuery, QueryError},
    register::{Commands, Error, Registration},
};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_project::{ObservationSource, Uuid};
use fid_registry::CommandDef;
use serde_json::{json, Value};

pub fn definitions() -> Result<Vec<CommandDef>, fid_registry::DefError> {
    let CValue::Arr(v) =
        fid_canon::parse(include_bytes!("commands.json")).map_err(|_| fid_registry::DefError::Json("commands"))?
    else {
        return Err(fid_registry::DefError::Json("commands"));
    };
    let defs = v.into_iter().map(CommandDef::from_value).collect::<Result<_, _>>()?;
    fid_registry::explain(defs, include_bytes!("help.json"))
}

fn invalid() -> Error {
    QueryError::Invalid("params").into()
}
fn parse_id(s: &str) -> Result<Uuid, Error> {
    s.parse().map_err(|_| invalid())
}
fn filters(mut value: Value) -> Result<CatalogQuery, Error> {
    let obj = value.as_object_mut().ok_or_else(invalid)?;
    let mut top = json!({});
    for key in ["sort", "cursor", "page_size"] {
        if let Some(v) = obj.remove(key) {
            top[key] = v
        }
    }
    if obj.contains_key("characteristic") {
        return Err(invalid());
    }
    if let Some(v) = obj.remove("char") {
        obj.insert("characteristic".into(), v);
    }
    top["filters"] = value;
    Ok(CatalogQuery::parse(&serde_json::to_vec(&top).map_err(|_| invalid())?)?)
}
impl Commands<'_> {
    pub fn dispatch(
        &mut self,
        command: &str,
        raw: &[u8],
        principal: Principal,
        source: &mut dyn ObservationSource,
    ) -> Result<Value, Error> {
        if raw.len() > 65536 {
            return Err(invalid());
        }
        let mut value: Value =
            serde_json::from_slice(&fid_canon::canonicalize(raw).map_err(|_| invalid())?).map_err(|_| invalid())?;
        let obj = value.as_object_mut().ok_or_else(invalid)?;
        let required = |s: &str| obj.get(s).and_then(Value::as_str).ok_or_else(invalid);
        match command {
            crate::register::REGISTER if obj.len() == 1 => {
                let r = self.register(principal, required("project")?)?;
                let id = match r {
                    Registration::Registered(id) | Registration::AlreadyRegistered(id) => id,
                };
                Ok(json!({"project_id":id.to_string(),"status":r.status()}))
            }
            crate::register::UNREGISTER if obj.len() == 1 => {
                Ok(json!({"removed_entries":self.unregister(parse_id(required("project_id")?)?)?}))
            }
            crate::index::COMMAND if obj.is_empty() || obj.len() == 1 && obj.contains_key("project") => {
                let only = if obj.is_empty() { None } else { Some(parse_id(required("project")?)?) };
                let rows=self.reindex(only)?.into_iter().map(|r|json!({"project_id":r.project_id.to_string(),"added":r.added,"updated":r.updated,"status":match r.status{Status::Available=>"AVAILABLE",_=>"UNAVAILABLE"},"reason":match r.status{Status::HeadMismatch=>"head_mismatch",Status::Unavailable=>"unavailable",Status::Available=>""}})).collect::<Vec<_>>();
                Ok(json!({"per_project":rows}))
            }
            crate::query::COMMAND => {
                let page = self.query(&filters(value)?)?;
                let mut entries = vec![];
                for e in &page.entries {
                    let tags = self.catalog.tags(&e.project_id, &e.record_id)?;
                    let v = crate::check::indexed_value(self.catalog, e, &tags)?;
                    let b = fid_canon::to_canonical_bytes(&v).map_err(|_| invalid())?;
                    entries.push(serde_json::from_slice::<Value>(&b).map_err(|_| invalid())?);
                }
                Ok(json!({"entries":entries,"next":page.next}))
            }
            crate::saved::COMMAND => {
                let name = required("name")?.to_owned();
                let id = if obj.contains_key("id") { Some(parse_id(required("id")?)?) } else { None };
                obj.remove("id");
                obj.remove("name");
                let v = self.save(id, &name, &filters(value)?, source)?;
                Ok(json!({"id":v.id.to_string(),"version":v.version,"digest":v.digest.as_str()}))
            }
            _ => Err(invalid()),
        }
    }
}
