//! What an export does with a parameter that the caller left out: the report changed last, the only folder for
//! exports, and a file name from the title of the report. Where there is no single answer, the refusal says
//! what to type (spec node `RPT.OUTPUT.META`).

use crate::interop::bad;
use fid_bus::error::{BusError, Detail, PolicyReason};
use fid_bus::policy::fs::{Ext, RootKind, Roots};
use fid_report_out::names;
use std::collections::BTreeSet;

/// The ID of the only folder where files with `extensions` may be written.
pub(super) fn root(roots: &Roots, extensions: &[&str]) -> Result<String, BusError> {
    roots.check_usable()?;
    let takes = |own: &BTreeSet<Ext>| extensions.iter().all(|e| Ext::new(e).is_some_and(|e| own.contains(&e)));
    let fits = roots.iter().filter(|r| r.kind() == RootKind::Export && r.extensions().is_none_or(takes));
    let ids: Vec<&str> = fits.map(|r| r.id().as_str()).collect();
    match ids[..] {
        [one] => Ok(one.to_owned()),
        [] => Err(bad(format!(
            "root_not_found: this computer has no approved folder where {} files may be written. An administrator adds \
             one with the kind \"export\" to the setting bus.fs_roots",
            extensions.join(" and ")
        ))),
        [first, ..] => Err(bad(format!(
            "root_not_found: there is more than one approved folder for exports: {}. Say which one, for example \
             --root root:{first}",
            ids.iter().map(|id| format!("root:{id}")).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// The name without its extension that a person gave.
pub(super) fn given<'a>(name: &'a str, extension: &str) -> Result<&'a str, BusError> {
    names::given(name, extension).map_err(|e| {
        bad(format!(
            "{}: the name of this file ends with .{extension}, which is added if it is left out, and has only letters \
             A to Z, digits, '.', '_' and '-'. Some names, such as CON, mean a device on Windows",
            e.code()
        ))
    })
}

/// The refusal to replace `name` in the folder `root`.
pub(super) fn exists(root: &str, name: &str) -> BusError {
    BusError::Policy(
        PolicyReason::WouldOverwrite,
        Detail::new(&format!(
            "report.export_exists: root:{root} has a file {name} already. Give another name, or --overwrite to replace it"
        )),
    )
}
