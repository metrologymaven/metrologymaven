//! The files a program writes (decision D-099).
//!
//! An export never replaces a file, so a program that names one fixed file runs once. In a file
//! that a step writes, `{run}` stands for the run ID and `{serial}` for the serial of the part. Only
//! a run replaces them, in the file parameters of a command: a step can read what an earlier one
//! wrote. A command that writes into a **folder** names the files itself.

use crate::fmt::{Arg, Program, StepKind};
use crate::refs::is_file;
use fid_bus::policy::fs::plain_segment;
use fid_canon::CValue;
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};

/// The placeholder of the run ID.
pub const RUN: &str = "{run}";
/// The placeholder of the serial.
pub const SERIAL: &str = "{serial}";
/// Longest serial, in bytes.
pub const MAX_SERIAL_BYTES: usize = 64;

/// Whether `s` can be a serial: it becomes part of a file name.
pub fn is_serial(s: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let ends = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric());
    (1..=MAX_SERIAL_BYTES).contains(&s.len())
        && s.bytes().all(plain)
        && ends(s.bytes().next())
        && ends(s.bytes().next_back())
        && !s.contains("..")
        && plain_segment(s)
}

/// Whether `name` of `def` is a file it writes, and not a folder: a file has its extensions declared.
pub fn writes_file(def: &CommandDef, name: &str) -> bool {
    let CValue::Obj(schema) = &def.params_schema else { return false };
    let Some(CValue::Obj(props)) = schema.get("properties") else { return false };
    let extensions = matches!(props.get(name), Some(CValue::Obj(p)) if p.contains_key("x-extensions"));
    def.fs_effect == FsEffect::WriteRoot && is_file(def, name) && extensions
}

pub fn has_placeholder(file: &str) -> bool {
    file.contains(RUN) || file.contains(SERIAL)
}

/// `file` with the placeholders replaced; `None` when it wants a serial and there is none.
pub fn resolve(file: &str, run: &str, serial: Option<&str>) -> Option<String> {
    let named = file.replace(RUN, run);
    match serial {
        Some(s) => Some(named.replace(SERIAL, s)),
        None => (!named.contains(SERIAL)).then_some(named),
    }
}

/// `file` with `-{run}` before its extension, or at its end when it has none.
pub fn per_run(file: &str) -> String {
    let name = file.rfind('/').map_or(0, |i| i.saturating_add(1));
    let dot = file.rfind('.').filter(|d| *d > name).unwrap_or(file.len());
    let (stem, ext) = file.split_at_checked(dot).unwrap_or((file, ""));
    format!("{stem}-{RUN}{ext}")
}

/// Every file that a step of `program` writes under a fixed handle: command, major, parameter and
/// handle.
pub fn written(program: &Program, manifest: &Manifest) -> Vec<(CommandRef, String, String)> {
    let mut out = Vec::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { return };
        let key = CommandRef { id: command.clone(), major: *major };
        let Some(def) = manifest.commands.get(&key) else { return };
        for (name, a) in args.iter().filter(|(name, _)| writes_file(def, name)) {
            if let Arg::Literal(CValue::Str(file)) = a {
                out.push((key.clone(), name.clone(), file.clone()));
            }
        }
    });
    out
}

/// Every file that a step of `program` reads under a fixed handle.
pub fn read_literals(program: &Program, manifest: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { return };
        let Some(def) = manifest.commands.get(&CommandRef { id: command.clone(), major: *major }) else { return };
        let read = args.iter().filter(|(name, _)| def.fs_effect == FsEffect::ReadRoot && is_file(def, name));
        out.extend(read.filter_map(|(_, a)| match a {
            Arg::Literal(CValue::Str(file)) => Some(file.clone()),
            _ => None,
        }));
    });
    out
}

/// Whether a file that `program` names wants the serial.
pub fn wants_serial(program: &Program, manifest: &Manifest) -> bool {
    let mut found = false;
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { return };
        let Some(def) = manifest.commands.get(&CommandRef { id: command.clone(), major: *major }) else { return };
        let serial = |a: &Arg| match a {
            Arg::Literal(CValue::Str(v)) => v.contains(SERIAL),
            Arg::Literal(_) => false,
            Arg::Expr(e) => e.contains(SERIAL),
        };
        found |= args.iter().any(|(k, a)| is_file(def, k) && serial(a));
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_written_files() {
        for (file, want) in [
            ("root:work/out.3mf", "root:work/out-{run}.3mf"),
            ("root:work/a.b/out", "root:work/a.b/out-{run}"),
            ("root:work/.hidden", "root:work/.hidden-{run}"),
            ("root:work/a.tar.gz", "root:work/a.tar-{run}.gz"),
        ] {
            assert_eq!(per_run(file), want);
        }
        let file = "root:w/{serial}-{run}.dfq";
        assert_eq!(resolve(file, "R", Some("S")).as_deref(), Some("root:w/S-R.dfq"));
        assert_eq!(resolve(file, "R", None), None);
        assert_eq!(resolve("root:w/{run}.dfq", "R", None).as_deref(), Some("root:w/R.dfq"));
        for bad in
            ["", "../x", "a/b", ".x", "x.", "-x", "x_", "a..b", "a b", "{run}", "CON", "nul.1", "Com1", &"x".repeat(65)]
        {
            assert!(!is_serial(bad), "{bad}");
        }
        assert!(is_serial("SN-7_a.1"));
    }
}
