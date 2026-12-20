//! CLI and MCP schema registrations. Report and block IDs are resolved by the host.
use super::set::{invalid, points, Error, Patch};
use fid_canon::CValue;
use fid_registry::CommandDef;
pub fn command_defs() -> Result<Vec<CommandDef>, fid_registry::DefError> {
    let CValue::Arr(v) =
        fid_canon::parse(include_bytes!("commands.json")).map_err(|_| fid_registry::DefError::Json("commands"))?
    else {
        return Err(fid_registry::DefError::Json("commands"));
    };
    v.into_iter().map(CommandDef::from_value).collect()
}
pub fn field(role: &str, field: &str, value: &str) -> Result<Patch, Error> {
    match field {
        "size" => Ok(Patch::Size(role.into(), points(value)?)),
        "symbol" => Ok(Patch::Symbol(role.into(), value.into())),
        "colour" if role.chars().any(char::is_uppercase) => Ok(Patch::OutcomeColour(role.into(), value.into())),
        "colour" => Ok(Patch::Colour(role.into(), value.into())),
        _ => Err(invalid(field)),
    }
}

use super::{
    ovr::{Edit, Styles},
    set::{save_style, StyleSet},
};
use crate::{
    doc::{
        model::{obj, parse_canonical_uuid},
        BlockId, Report, ReportId,
    },
    tmpl::{
        format::TemplateId,
        ver::{BuiltinRegistry, TemplateBackend},
    },
};
use std::collections::BTreeMap;

fn patches(p: &BTreeMap<String, CValue>) -> Result<Vec<Patch>, Error> {
    let mut changes = Vec::new();
    let role = || match p.get("role") {
        Some(CValue::Str(k)) => Ok(k.as_str()),
        _ => Err(invalid("role")),
    };
    for name in ["size", "colour", "symbol", "font"] {
        if let Some(v) = p.get(name) {
            changes.push(match (name, v) {
                ("font", CValue::Obj(_)) => Patch::Font(
                    role()?.into(),
                    serde_json::from_slice(&fid_canon::to_canonical_bytes(v).map_err(|_| invalid(name))?)
                        .map_err(|_| invalid(name))?,
                ),
                (_, CValue::Str(t)) => field(role()?, name, t)?,
                _ => return Err(invalid(name)),
            });
        }
    }
    Ok(changes)
}

/// Dispatch the five version-one commands against one selected report. The
/// caller owns the report's style journal and the project template backend.
/// An explicit report ID must match even when a block ID is also present.
pub fn execute(
    command: &str,
    params: &CValue,
    report: &Report,
    styles: &mut Styles,
    backend: &mut dyn TemplateBackend,
    builtins: &BuiltinRegistry,
) -> Result<CValue, Error> {
    let CValue::Obj(p) = params else { return Err(invalid("params")) };
    let allowed: &[&str] = match command {
        "report.set_style@1" => &["role", "size", "colour", "symbol", "font"],
        "report.show_style@1" => &["block"],
        "report.apply_style@1" => &["style"],
        "report.set_block_style@1" => &["block", "role", "size", "colour", "symbol", "clear", "dry_run"],
        "report.save_style@1" => &["template", "name"],
        _ => return Err(invalid("command")),
    };
    if p.keys().any(|k| k != "report" && !allowed.contains(&k.as_str())) {
        return Err(invalid("params"));
    }
    match p.get("report") {
        Some(v) if ReportId::from_value(v).ok() == Some(report.id()) => {}
        None if matches!(command, "report.set_block_style@1" | "report.save_style@1") => {}
        _ => return Err(Error::NotFound),
    }
    let block = || {
        let id = BlockId::from_value(p.get("block").ok_or_else(|| invalid("block"))?).map_err(|_| Error::NotFound)?;
        if !report.pages().iter().flat_map(|page| page.blocks()).any(|b| b.id() == id) {
            return Err(Error::NotFound);
        }
        Ok(id)
    };
    let style = match command {
        "report.set_style@1" => styles.set_style(patches(p)?)?.clone(),
        "report.show_style@1" if p.contains_key("block") => styles.effective_style(block()?)?,
        "report.show_style@1" => styles.show_style().clone(),
        "report.apply_style@1" => {
            let v = p.get("style").ok_or_else(|| invalid("style"))?;
            let bytes = fid_canon::to_canonical_bytes(v).map_err(|_| invalid("style"))?;
            styles.apply_style(StyleSet::decode(std::str::from_utf8(&bytes).map_err(|_| invalid("style"))?)?)?.clone()
        }
        "report.set_block_style@1" => {
            let dry = match p.get("dry_run") {
                None => false,
                Some(CValue::Bool(v)) => *v,
                _ => return Err(invalid("dry_run")),
            };
            let mut edits: Vec<Edit> = patches(p)?.into_iter().map(Edit::Set).collect();
            if let Some(clear) = p.get("clear") {
                let CValue::Str(path) = clear else { return Err(invalid("clear")) };
                if edits.iter().any(|e| matches!(e,Edit::Set(p) if p.path()==*path)) {
                    return Err(invalid("clear"));
                }
                edits.push(Edit::Clear(path.clone()));
            }
            styles.set_block_style(block()?, edits, dry)?
        }
        "report.save_style@1" => {
            let Some(CValue::Str(t)) = p.get("template") else { return Err(invalid("template")) };
            let id = parse_canonical_uuid(t).and_then(TemplateId::new).ok_or(Error::NotFound)?;
            let style = styles.show_style();
            let name = match p.get("name") {
                None => style.name.as_str(),
                Some(CValue::Str(n)) => n,
                _ => return Err(invalid("name")),
            };
            let saved = save_style(backend, builtins, id, name, style)?;
            return Ok(obj([("template", saved.to_value())]));
        }
        _ => return Err(invalid("command")),
    };
    Ok(obj([("style", fid_canon::parse(style.encode()?.as_bytes()).map_err(|_| invalid("style"))?)]))
}
