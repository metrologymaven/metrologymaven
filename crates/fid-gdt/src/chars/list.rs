//! `gdt.list_characteristics@1`: the characteristics and datums of a project, each with what was
//! changed last ([`super::changes`]).

use super::changes;
use crate::rules::{definition, Shape};
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError};

pub const LIST_CHARACTERISTICS_COMMAND: &str = "gdt.list_characteristics@1";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

/// Every member is required.
fn whole(properties: Vec<(&str, CValue)>) -> CValue {
    let names = properties.iter().map(|(k, _)| text(k)).collect();
    closed(properties, names)
}

fn closed(properties: Vec<(&str, CValue)>, required: Vec<CValue>) -> CValue {
    CValue::Obj(
        [
            ("additionalProperties", CValue::Bool(false)),
            ("properties", CValue::Obj(properties.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
            ("required", CValue::Arr(required)),
            ("type", text("object")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    )
}

fn of(t: &str, d: &str) -> CValue {
    CValue::Obj([("description", text(d)), ("type", text(t))].map(|(k, v)| (k.to_owned(), v)).into())
}

fn list(items: CValue, d: &str) -> CValue {
    let members = [("description", text(d)), ("items", items), ("type", text("array"))];
    CValue::Obj(members.map(|(k, v)| (k.to_owned(), v)).into())
}

/// The schema of `notice`, which every command gives that shows more than one thing.
pub fn notice_schema() -> CValue {
    let line = CValue::Obj([("type".to_owned(), text("string"))].into());
    list(line, "What a person should look at first, in words.")
}

/// The registry definition of [`LIST_CHARACTERISTICS_COMMAND`] (R0, CLI and MCP).
pub fn command_def() -> Result<CommandDef, DefError> {
    let bounded = |d: &str| {
        let CValue::Obj(mut o) = of("string", d) else { return CValue::Null };
        o.insert("maxLength".to_owned(), CValue::Num(128.0));
        o.insert("minLength".to_owned(), CValue::Num(1.0));
        CValue::Obj(o)
    };
    let params = vec![("char", bounded("Only this characteristic.")), ("plan", bounded("Only those of this plan."))];
    let characteristic = whole(vec![
        ("changes", changes::schema()),
        ("char", of("string", "The ID of the characteristic.")),
        ("characteristic", of("object", "The characteristic as it is now.")),
        ("name", of("string", "The characteristic as <plan>/<ID>.")),
        ("plan", of("string", "The plan it is in.")),
    ]);
    let datum = whole(vec![
        ("changes", changes::schema()),
        ("datum", of("object", "The datum as it is now.")),
        ("label", of("string", "Its label.")),
        ("plan", of("string", "The plan it is in.")),
    ]);
    definition(Shape {
        id: LIST_CHARACTERISTICS_COMMAND,
        title: "List characteristics",
        description: "Lists the characteristics and datums of the project as everybody sees them, and says for each who changed it last and whether a person has confirmed the change.",
        params: closed(params, Vec::new()),
        result: whole(vec![
            ("characteristics", list(characteristic, "The characteristics, by plan and ID.")),
            ("datums", list(datum, "The datums, by plan and label.")),
            ("notice", notice_schema()),
        ]),
        class: "R0",
        human_only: false,
    })
}
