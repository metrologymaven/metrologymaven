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
    if !roots.is_empty() || roots.refusal().is_some() {
        roots.check_usable()?;
    }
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
             A to Z, digits, '.', '_' and '-', at most 128 with its ending. Some names, such as CON, mean a device on Windows",
            e.code()
        ))
    })
}

/// The refusal to replace `name` in the folder `root`.
pub(super) fn exists(root: &str, name: &str, flag: &str) -> BusError {
    BusError::Policy(
        PolicyReason::WouldOverwrite,
        Detail::new(&format!(
            "report.export_exists: root:{root} has a file {name} already. Give another name with --{flag}, or --overwrite to \
             replace it"
        )),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn without_a_folder_for_exports_the_refusal_says_who_adds_one() {
        let of = |roots: &str| Roots::from_value(&fid_canon::parse(roots.as_bytes()).unwrap()).unwrap();
        let one = |id: &str, more: &str| format!(r#"{{"id":"{id}","path":"/tmp/{id}"{more}}}"#);
        let import = one("in", r#","kind":"import""#);
        let only_csv = one("tables", r#","kind":"export","extensions":["csv"]"#);
        for roots in ["[]".to_owned(), format!("[{import}]"), format!("[{import},{only_csv}]")] {
            let e = root(&of(&roots), &["pdf"]).unwrap_err();
            let text = e.detail().as_untrusted_str();
            assert!(text.contains("root_not_found") && text.contains("administrator"), "{roots}: {text}");
        }
        let work = one("work", r#","kind":"export""#);
        assert_eq!(root(&of(&format!("[{import},{only_csv},{work}]")), &["pdf"]).unwrap(), "work");
    }
}
