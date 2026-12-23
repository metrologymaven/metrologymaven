//! A change to one step of a program, typed as JSON (REQ-AUTO.CLI.ARGS-012). The call names the step and not its
//! command, and only the command says what its arguments mean. So the program is asked first, as for a name
//! ([`crate::names`]); then the rules for the flags of that command hold. That the step is still the one that was
//! asked for is what `expected_digest` of the call is for: the bus refuses it for a program that has changed.

use std::collections::{BTreeMap, BTreeSet};

use fid_canon::CValue;

/// The command that shows the steps of a program with their commands.
pub(crate) const SHOW: &str = "program.show@1";
/// The command that changes a step, and its parameters.
const UPDATE: (&str, &str, &str) = ("program.edit_update_step@1", "patch", "step");

/// Whether the parameter `name` of `cmd` is such a change.
pub(crate) fn is_one(cmd: &str, name: &str) -> bool {
    (cmd, name) == (UPDATE.0, UPDATE.1)
}

pub(crate) fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    if let CValue::Obj(o) = v {
        o.get(key)
    } else {
        None
    }
}

pub(crate) fn text(v: Option<&CValue>) -> Option<&str> {
    if let Some(CValue::Str(s)) = v {
        Some(s)
    } else {
        None
    }
}

/// The program and the step whose command has to be known, if the call has a typed change of arguments.
pub(crate) fn asks<'p>(cmd: &str, typed: &BTreeSet<String>, params: &'p CValue) -> Option<(&'p str, &'p str)> {
    if cmd != UPDATE.0 || !typed.contains(UPDATE.1) {
        return None;
    }
    member(member(params, UPDATE.1)?, "args")?;
    Some((text(member(params, "program"))?, text(member(params, UPDATE.2))?))
}

/// The steps on one page of [`SHOW`].
pub(crate) fn rows(result: &CValue) -> Option<&[CValue]> {
    if let Some(CValue::Arr(rows)) = member(result, "items") {
        Some(rows)
    } else {
        None
    }
}

/// What the `rows` say of `step`: its command, which is none for a step that runs no command.
pub(crate) fn command_of(rows: &[CValue], step: &str) -> Option<Option<String>> {
    let row = rows.iter().find(|row| text(member(row, "step_id")) == Some(step))?;
    Some(text(member(row, "command")).map(str::to_string))
}

/// Where the next page starts.
pub(crate) fn next(result: &CValue) -> Option<&CValue> {
    member(result, "next").filter(|next| matches!(next, CValue::Str(_)))
}

/// Checks the typed change in `params` by the rules for `command`, and puts the quantities in it as the bus takes
/// them.
pub(crate) fn check(
    cmd: &str,
    typed: &BTreeSet<String>,
    command: Option<&str>,
    schemas: &BTreeMap<String, CValue>,
    params: &mut CValue,
) -> Result<(), String> {
    let CValue::Obj(params) = params else { return Ok(()) };
    match params.get_mut(UPDATE.1) {
        Some(patch) if cmd == UPDATE.0 && typed.contains(UPDATE.1) => crate::written::steps(patch, command, schemas, 0),
        _ => Ok(()),
    }
}
