//! RPT.FORMS.ROWS uses the same request for CLI and registry calls. Generation
//! reads a pinned snapshot and returns the resolved document, with no record event.

use super::{generate_fai, FaiSource, RowsError};
use crate::hdr::FaiId;
use fid_canon::CValue;
use fid_project::Uuid;
use fid_registry::{decl::rt::number, CommandDef, DefError};
use fid_report::bind::r#gen::{RESOLVED_REPORT_SCHEMA, RESOLVED_REPORT_SCHEMA_VERSION};
use fid_report::bind::JournalHead;
use fid_types::Digest;
use std::collections::BTreeMap;

pub const GENERATE_FAI: &str = "report.generate_fai@1";
pub const CLI_GENERATE_FAI: &str = "generate-fai";
pub const MCP_GENERATE_FAI: &str = "report_generate_fai";

const FAI_ID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";
const UUID: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerateFaiParams {
    pub fai: FaiId,
    pub run: Uuid,
    /// When omitted, generation takes the source's current head.
    pub head: Option<JournalHead>,
}

impl GenerateFaiParams {
    pub fn from_value(value: &CValue) -> Result<Self, RowsError> {
        let CValue::Obj(fields) = value else { return Err(RowsError::BadParams("expected an object")) };
        if fields.len() > 3 || fields.keys().any(|k| !matches!(k.as_str(), "fai" | "run" | "head")) {
            return Err(RowsError::BadParams("unknown parameter"));
        }
        let uuid_text = |key: &'static str| match fields.get(key) {
            Some(CValue::Str(s)) if s.len() == 36 => Ok(s.as_str()),
            _ => Err(RowsError::BadParams(key)),
        };
        let fai = FaiId::parse(uuid_text("fai")?).map_err(|_| RowsError::BadParams("fai"))?;
        let raw = uuid_text("run")?;
        let run = Uuid::parse(raw).map_err(|_| RowsError::BadParams("run"))?;
        if run.to_string() != raw {
            return Err(RowsError::BadParams("run"));
        }
        let head = match fields.get("head") {
            None => None,
            Some(CValue::Str(s)) => Some(JournalHead::parse(s).ok_or(RowsError::BadParams("head"))?),
            Some(_) => return Err(RowsError::BadParams("head")),
        };
        Ok(Self { fai, run, head })
    }
}

/// Accept the full command line or the arguments remaining after command dispatch.
pub fn parse_cli(args: &[String]) -> Result<GenerateFaiParams, RowsError> {
    // At most three command words, three option/value pairs and --json.
    // The head digest is the longest valid argument.
    let longest = Digest::TOMBSTONE.as_str().len();
    if args.len() > 10 || args.iter().any(|s| s.len() > longest) {
        return Err(RowsError::BadParams("argument limit"));
    }
    let args = match args {
        [a, b, c, rest @ ..] if a == "fid" && b == "report" && c == CLI_GENERATE_FAI => rest,
        [b, c, rest @ ..] if b == "report" && c == CLI_GENERATE_FAI => rest,
        [c, rest @ ..] if c == CLI_GENERATE_FAI => rest,
        _ => args,
    };
    let mut fields = BTreeMap::new();
    let mut json = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let key = match flag.as_str() {
            "--fai" => "fai",
            "--run" => "run",
            "--head" => "head",
            "--json" if !json => {
                json = true;
                continue;
            }
            _ => return Err(RowsError::BadParams("unknown or repeated option")),
        };
        let value = args.next().ok_or(RowsError::BadParams(key))?;
        if fields.insert(key.to_owned(), CValue::Str(value.clone())).is_some() {
            return Err(RowsError::BadParams("repeated option"));
        }
    }
    GenerateFaiParams::from_value(&CValue::Obj(fields))
}

/// Dispatch the registry command or its generated MCP tool name.
pub fn execute(command: &str, params: &CValue, source: &dyn FaiSource) -> Result<CValue, RowsError> {
    if !matches!(command, GENERATE_FAI | MCP_GENERATE_FAI) {
        return Err(RowsError::BadParams("unknown command"));
    }
    Ok(generate_fai(&GenerateFaiParams::from_value(params)?, source)?.to_value())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn strings(items: &[&str]) -> CValue {
    CValue::Arr(items.iter().map(|s| text(s)).collect())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn closed<const N: usize>(items: [(&str, CValue); N], optional: &[&str]) -> CValue {
    let required = items.iter().map(|(k, _)| *k).filter(|k| !optional.contains(k)).collect::<Vec<_>>();
    obj([
        ("type", text("object")),
        ("required", strings(&required)),
        ("properties", obj(items)),
        ("additionalProperties", CValue::Bool(false)),
    ])
}

fn pattern(regex: &str, description: &str) -> CValue {
    obj([("type", text("string")), ("pattern", text(regex)), ("description", text(description))])
}

fn result_schema() -> CValue {
    let array = |items| obj([("type", text("array")), ("items", items)]);
    let object = || obj([("type", text("object"))]);
    let fixed = |s: &str| obj([("type", text("string")), ("const", text(s))]);
    let page = closed([("id", pattern(UUID, "Resolved page ID.")), ("blocks", array(object()))], &[]);
    closed(
        [
            ("digest", pattern(Digest::PATTERN, "Content digest of the resolved draft.")),
            ("pages", array(page)),
            ("provenance", object()),
            ("schema", fixed(RESOLVED_REPORT_SCHEMA)),
            ("schema_version", fixed(&RESOLVED_REPORT_SCHEMA_VERSION.to_string())),
            ("warnings", array(object())),
        ],
        &[],
    )
}

/// R1 reads the selected run and makes no changes to the Record Journal.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let params = closed(
        [
            ("fai", pattern(FAI_ID, "FAI record ID (UUIDv7).")),
            ("run", pattern(UUID, "Inspection run ID (UUID).")),
            ("head", pattern(Digest::PATTERN, "Journal head. Defaults to the current head.")),
        ],
        &["head"],
    );
    Ok(vec![CommandDef::from_value(obj([
        ("id", text(GENERATE_FAI.trim_end_matches("@1"))),
        ("major", number(1)),
        ("title", text("Generate draft FAI")),
        ("description", text("Resolve the three FAI forms for one run at the selected journal head.")),
        ("params_schema", params),
        ("result_schema", result_schema()),
        ("side_effect", text("R1")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", strings(&[])),
        ("effects", strings(&[])),
        ("algorithms", strings(&[])),
        ("exposure", strings(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-14"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_registry::{tool_name, SideEffect};

    const FAI: &str = "019a9f20-0001-7000-8000-00000000000a";
    const RUN: &str = "019a9f20-0001-7000-8000-00000000000b";

    #[test]
    fn registry_and_cli_agree_on_the_draft_request() {
        let defs = command_defs().unwrap();
        assert_eq!(defs.len(), 1);
        let def = &defs[0];
        assert_eq!(format!("{}@{}", def.id, def.major), GENERATE_FAI);
        assert_eq!(tool_name(&def.id, def.major), MCP_GENERATE_FAI);
        assert_eq!(def.side_effect, SideEffect::R1);
        assert_eq!(def.determinism.as_str(), "D0");
        assert!(def.effects.is_empty());
        let head = Digest::from_bytes([9; 32]);
        let args = ["fid", "report", "generate-fai", "--fai", FAI, "--run", RUN, "--head", head.as_str(), "--json"];
        let cli = parse_cli(&args.map(str::to_owned)).unwrap();
        let wire = obj([("fai", text(FAI)), ("run", text(RUN)), ("head", text(head.as_str()))]);
        assert_eq!(cli, GenerateFaiParams::from_value(&wire).unwrap());
        assert_eq!(cli.head, Some(JournalHead::new(head)));
        let bare = ["--run", RUN, "--fai", FAI].map(str::to_owned);
        assert_eq!(parse_cli(&bare).unwrap().head, None);
    }

    #[test]
    fn ambiguous_and_malformed_requests_are_rejected() {
        let parse = |args: &[&str]| parse_cli(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert!(parse(&["--run", RUN]).is_err());
        assert!(parse(&["--run", RUN, "--fai", FAI, "--run", RUN]).is_err());
        assert!(parse(&["--run", RUN, "--fai", FAI, "--json", "--json"]).is_err());
        assert!(parse(&["--run", RUN, "--fai", FAI, "--head"]).is_err());
        assert!(parse(&["--run", RUN, "--fai", FAI, "--head", "latest"]).is_err());
        assert!(parse(&["--run", &RUN.to_uppercase(), "--fai", FAI]).is_err());
        assert!(parse(&["--run", RUN, "--fai", &"a".repeat(72)]).is_err());
        let extra = obj([("fai", text(FAI)), ("run", text(RUN)), ("save", CValue::Bool(true))]);
        assert!(GenerateFaiParams::from_value(&extra).is_err());
    }
}
