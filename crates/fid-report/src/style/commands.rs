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
