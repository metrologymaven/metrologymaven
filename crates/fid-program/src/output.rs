//! The files a program writes (decision D-099).
//!
//! An export never replaces a file, so a program that names one fixed file runs once. In a file
//! that a step writes, `{run}` stands for the run ID and `{serial}` for the serial of the part. Only
//! a run replaces them, in the file parameters of a command: a step can read what an earlier one
//! wrote. A command that writes into a **folder** names the files itself.

use crate::fmt::{Arg, Program, StepKind, Uuid7};
use crate::interp::links::Elements;
use crate::refs::is_file;
use fid_bus::policy::fs::plain_segment;
use fid_canon::CValue;
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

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

/// A file that a step reads under a fixed handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub step: Uuid7,
    pub command: CommandRef,
    pub param: String,
    pub file: String,
}

/// Every file that a step of `program` reads under a fixed handle.
pub fn reads(program: &Program, manifest: &Manifest) -> Vec<Read> {
    let mut out = Vec::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { return };
        let key = CommandRef { id: command.clone(), major: *major };
        let Some(def) = manifest.commands.get(&key) else { return };
        let files = args.iter().filter(|(name, _)| def.fs_effect == FsEffect::ReadRoot && is_file(def, name));
        out.extend(files.filter_map(|(param, a)| match a {
            Arg::Literal(CValue::Str(file)) => {
                Some(Read { step: s.step_id, command: key.clone(), param: param.clone(), file: file.clone() })
            }
            _ => None,
        }));
    });
    out
}

/// The files that say how to read or judge others: a column map, a form, a list of cases. Only these
/// may be shared by every run. Every other file a command reads counts as the file of a part, also that
/// of a command nobody has thought of yet.
pub const AUXILIARY_FILES: [(&str, &str); 10] = [
    ("correlate.declare_study", "declaration"),
    ("import.results_csv", "map"),
    ("import.score_fidelity", "manifest"),
    ("migrate.generate_coverage", "corpus"),
    ("migrate.generate_coverage", "taxonomy"),
    ("migrate.import_form", "bindings"),
    ("migrate.import_form", "form"),
    ("rdl.run_selftest", "subset"),
    ("report.save_template", "file"),
    ("sign.set_profile", "params"),
];

/// Whether `param` of `command` is the file of a part: what was scanned, measured or timed. No two
/// runs share one.
pub fn is_part_file(command: &str, param: &str) -> bool {
    !AUXILIARY_FILES.contains(&(command, param))
}

/// The files that `program` shares and a step reads, with the digest each must have.
pub fn shared_files(program: &Program, elements: &Elements) -> BTreeMap<String, Digest> {
    let mut out = BTreeMap::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { args, .. } = &s.kind else { return };
        out.extend(args.values().filter_map(|a| match a {
            Arg::Literal(CValue::Str(file)) => elements.pins.get(file).map(|d| (file.clone(), *d)),
            _ => None,
        }));
    });
    out
}

/// Every file handle written into a call of a subroutine: the step and the parameter. Nobody sees
/// from the call whether the subroutine reads or writes the file, so no program may have one: the
/// file belongs in the step that uses it, or in a parameter of the program.
pub fn call_files(program: &Program) -> Vec<(Uuid7, String)> {
    let handles: BTreeSet<(&str, &str)> = program
        .subroutines
        .iter()
        .flat_map(|sub| sub.params.iter().map(move |p| (sub.name.as_str(), p)))
        .filter(|(_, p)| p.ty.split_whitespace().collect::<String>() == "element<data_handle>")
        .map(|(sub, p)| (sub, p.name.as_str()))
        .collect();
    let mut out = Vec::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Call { subroutine, args, .. } = &s.kind else { return };
        let literal = args.iter().filter(|(_, a)| matches!(a, Arg::Literal(v) if *v != CValue::Null));
        let files = literal.filter(|(name, _)| handles.contains(&(subroutine.as_str(), name.as_str())));
        out.extend(files.map(|(name, _)| (s.step_id, name.clone())));
    });
    out
}

/// Every word of the expressions and operator steps of `program`: a parameter that is not among them
/// is read by no step.
pub fn words(program: &Program) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    crate::check::each_step(program, &mut |s| {
        let mut texts: BTreeSet<String> =
            crate::edit::refactor::sources(&s.kind).into_iter().map(str::to_owned).collect();
        if let StepKind::Operator { descriptor } = &s.kind {
            crate::interp::links::texts(&CValue::Obj(descriptor.clone()), &mut texts);
        }
        for text in texts {
            let words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
            out.extend(words.filter(|w| !w.is_empty()).map(str::to_owned));
        }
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
