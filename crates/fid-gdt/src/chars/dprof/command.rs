//! The definitions of `gdt.publish_defaults_profile@1` and `gdt.repoint_defaults_profile@1`, both W2.
use super::{MAX_FILE_PARAM_LEN, PUBLISH_COMMAND, REPOINT_COMMAND};
use crate::chars::dprof::store::MAX_REPOINT_CHARS;
use crate::rules::{definition, Shape};
use fid_canon::CValue;
use fid_registry::{CommandDef, DefError, FsEffect};

/// Who published a profile, in words.
pub const PUBLISHED_BY: &str = "published_by";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn object(required: &[&str], properties: CValue) -> CValue {
    obj([
        ("additionalProperties", CValue::Bool(false)),
        ("properties", properties),
        ("required", CValue::Arr(required.iter().map(|s| text(s)).collect())),
        ("type", text("object")),
    ])
}

fn said(kind: &str, description: &str) -> CValue {
    obj([("description", text(description)), ("type", text(kind))])
}

/// Both definitions.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let flag = || obj([("type", text("boolean"))]);
    let file = obj([
        ("description", text("The profile, a JSON file with exactly these fields: {\"schema\":\"fid.defaults-profile/1\",\"dialect\":\"asme\",\"edition\":\"y14.5-2018\",\"version\":\"1.0.0\",\"keys\":{\"dmt:asme/diameter/none@1\":\"ls_cylinder\",\"gdt.datum.label_pattern\":\"[A-Z]{1,3}\"}}. A key is that of a rule with several variants, and its value is the variant to use where none is named; gdt.show_rules lists both. The label pattern has to be there for plans with datums.")),
        ("maxLength", CValue::Num(MAX_FILE_PARAM_LEN as f64)),
        ("path_like", CValue::Bool(true)),
        ("type", text("string")),
        ("x-extensions", CValue::Arr(vec![text("json")])),
    ]);
    let mut publish = definition(Shape {
        id: PUBLISH_COMMAND,
        title: "Publish a defaults profile",
        description: "Takes a defaults profile from a file into the project: which variant of a rule is used where a check names none. It changes no characteristic: gdt.set_plan_spec gives it to the new ones of a plan and gdt.repoint_defaults_profile to those that are there. A version never changes; another content needs another version.",
        params: object(&["file"], obj([("file", file)])),
        result: object(
            &["defaults_profile", "dry_run", "interpretation", PUBLISHED_BY, "status"],
            obj([
                ("defaults_profile", said("string", "The name of the profile with its digest.")),
                ("dry_run", flag()),
                ("interpretation", obj([("enum", CValue::Arr(vec![text("provisional")])), ("type", text("string"))])),
                (PUBLISHED_BY, said("string", "Who published it: a person, a script, or an assistant, by the name that it gives itself. It does not mean that anybody reviewed it.")),
                ("status", obj([("enum", CValue::Arr(vec![text("created"), text("existing")])), ("type", text("string"))])),
            ]),
        ),
        class: "W2",
        also: &[],
    })?;
    publish.fs_effect = FsEffect::ReadRoot;
    let change = object(
        &["char", "new", "old"],
        obj([
            ("char", said("string", "The characteristic.")),
            ("new", said("string", "Its profile now.")),
            ("old", said("string", "Its profile before.")),
        ]),
    );
    let chars = obj([
        ("description", text("The characteristics, each by its ID or as <plan>/<ID>.")),
        ("items", obj([("maxLength", CValue::Num(256.0)), ("type", text("string"))])),
        ("maxItems", CValue::Num(MAX_REPOINT_CHARS as f64)),
        ("minItems", CValue::Num(1.0)),
        ("type", text("array")),
    ]);
    let to = obj([
        ("description", text("The defaults profile, such as dp:asme-y14.5-2018@1.0.0; the digest can be left out.")),
        ("maxLength", CValue::Num(256.0)),
        ("type", text("string")),
    ]);
    let repoint = definition(Shape {
        id: REPOINT_COMMAND,
        title: "Give characteristics another defaults profile",
        description: "Moves the named characteristics to another defaults profile of the same standard. Results that are there keep what they were made with; the next check uses the new profile.",
        params: object(&["chars", "to"], obj([("chars", chars), ("to", to)])),
        result: object(
            &["changes", "defaults_profile", "dry_run"],
            obj([
                ("changes", obj([("items", change), ("type", text("array"))])),
                ("defaults_profile", said("string", "The profile that they have now.")),
                ("dry_run", flag()),
            ]),
        ),
        class: "W2",
        also: &[],
    })?;
    Ok(vec![publish, repoint])
}
