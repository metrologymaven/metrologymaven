//! The commands that leave a result out of the reports of a project and put it back (`RPT.MODEL.BIND.OMIT`). The host
//! of a project runs them, since only it knows the results by their names.

use fid_canon::CValue;
use fid_registry::{fid_command, fid_commands, CommandDef, DefError, FidSchema};

/// `report.exclude_result@1`, also the type of its event.
pub const EXCLUDE_RESULT: &str = "report.exclude_result@1";
/// `report.include_result@1`, also the type of its event.
pub const INCLUDE_RESULT: &str = "report.include_result@1";
/// Most characters of a name or a reason.
const MAX_CHARS: u32 = 500;

/// Parameters of `report.exclude_result@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct ExcludeResultParams {
    #[fid(
        description = "The result by its name in the report or by its ID: a scan comparison (the name of its scan), a place on a scan, a distance or angle, or an imported value.",
        min_length = 1,
        max_length = MAX_CHARS
    )]
    pub result: String,
    #[fid(description = "Why it is left out. Every report says it.", min_length = 1, max_length = MAX_CHARS)]
    pub reason: Option<String>,
}

/// Parameters of `report.include_result@1`.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct IncludeResultParams {
    #[fid(description = "The result that was left out, by its name or its ID.", min_length = 1, max_length = MAX_CHARS)]
    pub result: String,
}

/// Result of both commands.
#[derive(FidSchema, Debug, Clone, PartialEq, Eq)]
pub struct OmitOutput {
    #[fid(description = "The ID of the result.")]
    pub result: String,
    #[fid(description = "Its name in the reports.")]
    pub name: String,
    #[fid(description = "The IDs of all results that are left out now.")]
    pub excluded: Vec<String>,
}

#[fid_command(
    id = "report.exclude_result",
    major = 1,
    title = "Leave result out of reports",
    description = "Leaves a result out of every report of the project from now on. Nothing is deleted: the first page of each report says what was left out, by whom and why, and whether it is outside its limits. report.include_result@1 puts it back.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [EXCLUDE_RESULT],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-23"),
    web = Available,
)]
fn exclude_result_decl(_: &mut (), params: ExcludeResultParams) -> Result<OmitOutput, DefError> {
    Ok(OmitOutput { result: params.result, name: String::new(), excluded: vec![] })
}

#[fid_command(
    id = "report.include_result",
    major = 1,
    title = "Put result back into reports",
    description = "Puts a result that report.exclude_result@1 left out back into the reports of the project.",
    side_effect = W2,
    mcp_projection = Exposed,
    determinism = D0,
    idempotency = None,
    fs_effect = None,
    undo = HeadMove,
    preconditions = [],
    effects = [INCLUDE_RESULT],
    algorithms = [],
    exposure = [Cli, Gui, Mcp],
    lifecycle(state = "active", since = "2026-12-23"),
    web = Available,
)]
fn include_result_decl(_: &mut (), params: IncludeResultParams) -> Result<OmitOutput, DefError> {
    Ok(OmitOutput { result: params.result, name: String::new(), excluded: vec![] })
}

fid_commands![exclude_result_decl, include_result_decl];

/// Registry definitions of `report.exclude_result@1` and `report.include_result@1`.
pub fn omit_command_defs() -> Result<Vec<CommandDef>, DefError> {
    let mut defs: Vec<CommandDef> = declarations().into_iter().map(|d| d.def).collect();
    for def in &mut defs {
        let mut example = vec![("result", "deviations of scan from housing.3mf")];
        if def.id == "report.exclude_result" {
            example.push(("reason", "compared with the wrong file"));
        }
        let example = example.into_iter().map(|(key, is)| (key.to_owned(), CValue::Str(is.to_owned()))).collect();
        if let CValue::Obj(schema) = &mut def.params_schema {
            schema.insert("examples".to_owned(), CValue::Arr(vec![CValue::Obj(example)]));
        }
    }
    Ok(defs)
}
