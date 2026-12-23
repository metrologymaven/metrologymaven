//! The files a program writes (decision D-099).
//!
//! An export never replaces a file, so a program that names one fixed file runs once. In a file
//! that a step writes, `{run}` stands for the run ID and `{serial}` for the serial of the part. Only
//! a run replaces them, in the file parameters of a command: a step can read what an earlier one
//! wrote. A command that writes into a **folder** names the files itself. The report exports take the
//! folder and the name in two parameters ([`APART`]): there the name has the placeholder.

use crate::fmt::{Arg, Program, Step, StepKind, Uuid7};
use crate::interp::links::Elements;
use crate::refs::is_file;
use fid_bus::policy::fs::plain_segment;
use fid_canon::CValue;
use fid_registry::{CommandDef, CommandRef, FsEffect, Manifest};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// A command that takes the folder of its file and the name of it in two parameters.
struct Apart {
    command: &'static str,
    folder: &'static str,
    name: &'static str,
    /// What the command puts behind the name. An export of tables writes one more file for each table; this
    /// one is there in every case.
    ending: &'static str,
}

const fn apart(command: &'static str, name: &'static str, ending: &'static str) -> Apart {
    Apart { command, folder: "root", name, ending }
}

/// What an export of tables puts behind the name of the file that it writes in every case.
const TABLES_ENDING: &str = "-meta.json";
const APART: [Apart; 4] = [
    apart("report.export_csv", "base", TABLES_ENDING),
    apart("report.export_html", "name", ""),
    apart("report.export_pdf", "name", ""),
    apart("report.export_spreadsheet", "name", ""),
];
/// The longest name that such a command takes, in bytes: `fid_report_out::MAX_EXPORT_NAME_BYTES`.
const MAX_APART_BYTES: usize = 128;
/// The longest name of a file on common disks, in bytes.
const MAX_NAME_BYTES: usize = 255;

fn apart_of(command: &str) -> Option<&'static Apart> {
    APART.iter().find(|a| a.command == command)
}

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

/// Whether `name` of `def` gives a file that the command writes its name: the file itself, or its name in
/// a folder.
pub fn names_output(def: &CommandDef, name: &str) -> bool {
    writes_file(def, name) || apart_of(&def.id).is_some_and(|a| a.name == name)
}

/// Whether argument `name` of `def` can have a placeholder: a file, or the name of one.
pub fn takes_placeholder(def: &CommandDef, name: &str) -> bool {
    is_file(def, name) || names_output(def, name)
}

/// Whether `name` of `def` is a file it writes, and not a folder: a file has its extensions declared.
pub fn writes_file(def: &CommandDef, name: &str) -> bool {
    if apart_of(&def.id).is_some_and(|a| a.folder == name) {
        return false;
    }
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
    before_extension(file, RUN)
}

/// What stands in the names of the files of a run that measures a part again, whose names may be taken
/// (decision D-125).
pub fn again(run: &str) -> String {
    format!("resumed-{}", run.rsplit('-').next().unwrap_or(run))
}

/// `value`, the parameter `param` of a call of `def`, as the run `run` writes it that leaves the names of an
/// earlier one alone; `None` if it names no file that the command writes, or one that no other run has.
pub fn other_name(def: &CommandDef, param: &str, value: &str, run: &str) -> Option<String> {
    if !names_output(def, param) || value.contains(RUN) {
        return None;
    }
    let bare = apart_of(&def.id).is_some_and(|a| a.name == param && !a.ending.is_empty());
    Some(if bare { format!("{value}-{}", again(run)) } else { before_extension(value, &again(run)) })
}

fn before_extension(file: &str, what: &str) -> String {
    let name = file.rfind('/').map_or(0, |i| i.saturating_add(1));
    let dot = file.rfind('.').filter(|d| *d > name).unwrap_or(file.len());
    let (stem, ext) = file.split_at_checked(dot).unwrap_or((file, ""));
    format!("{stem}-{what}{ext}")
}

/// A file that a call writes under a fixed handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The parameter that has its name.
    pub param: String,
    /// The parameter that the file policy judges it by.
    pub judged: String,
    pub file: String,
    /// The longest name the command takes, in bytes.
    pub longest: usize,
    /// Whether the command writes numbered tables beside the file ([`tables_beside`]).
    pub tables: bool,
}

impl Output {
    /// The file that the run `run` writes in its place, as [`other_name`] has it.
    pub fn other(&self, run: &str) -> String {
        if self.file.contains(RUN) {
            return self.file.clone();
        }
        match self.file.strip_suffix(TABLES_ENDING).filter(|_| self.tables) {
            Some(base) => format!("{base}-{}{TABLES_ENDING}", again(run)),
            None => before_extension(&self.file, &again(run)),
        }
    }
}

/// Whether `file` is what an export of tables writes in every case, with its tables beside it.
pub fn is_tables(file: &str) -> bool {
    file.ends_with(TABLES_ENDING)
}

/// The names that the tables beside `file` can have. How many there are shows only when the report is written,
/// so a run looks for all of them before it starts.
pub fn tables_beside(file: &str) -> impl Iterator<Item = String> + '_ {
    /// `fid_report_out::sheet::csv::MAX_TABLES`.
    const MAX_TABLES: usize = 200;
    let base = file.strip_suffix(TABLES_ENDING).unwrap_or(file);
    (1..=MAX_TABLES).map(move |n| format!("{base}-{n:02}.csv"))
}

/// The files that a call of `def` with `args` writes under fixed handles.
pub fn outputs(def: &CommandDef, args: &BTreeMap<String, Arg>) -> Vec<Output> {
    let fixed = |name: &str| match args.get(name) {
        Some(Arg::Literal(CValue::Str(s))) => Some(s.as_str()),
        _ => None,
    };
    if let Some(a) = apart_of(&def.id) {
        let (Some(folder), Some(name)) = (fixed(a.folder), fixed(a.name)) else { return Vec::new() };
        // `root:out` and `root://out` are one folder, and only the first is the start of a file.
        let folder = folder.strip_prefix("root:").unwrap_or(folder).trim_start_matches('/');
        let file = format!("root:{folder}/{name}{}", a.ending);
        let (param, judged) = (a.name.to_owned(), a.folder.to_owned());
        return vec![Output { param, judged, file, longest: MAX_APART_BYTES, tables: !a.ending.is_empty() }];
    }
    let files = args.keys().filter(|name| writes_file(def, name));
    let output = |name: &String| {
        let file = fixed(name)?.to_owned();
        Some(Output { param: name.clone(), judged: name.clone(), file, longest: MAX_NAME_BYTES, tables: false })
    };
    files.filter_map(output).collect()
}

/// The one file that a call of `def` writes into a folder under a name given apart; `None` for a command that
/// names files itself.
pub fn one_file(def: &CommandDef, args: &BTreeMap<String, CValue>) -> Option<String> {
    let a = apart_of(&def.id).filter(|a| a.ending.is_empty())?;
    let text = |name: &str| if let Some(CValue::Str(s)) = args.get(name) { Some(s.clone()) } else { None };
    let args = [a.folder, a.name].map(|k| Some((k.to_owned(), Arg::Literal(CValue::Str(text(k)?)))));
    let args = args.into_iter().collect::<Option<BTreeMap<_, _>>>()?;
    outputs(def, &args).pop().map(|o| o.file)
}

/// The exports of a report after which something can still fail or change (decision D-125): the file would
/// look finished, whatever became of the run. After the first export of a report there may only be others.
pub fn reports_not_last(program: &Program) -> BTreeSet<Uuid7> {
    let mut out = BTreeSet::new();
    last_steps(&program.main, &mut out);
    for sub in &program.subroutines {
        exports_in(&sub.body, &mut out);
    }
    out
}

fn is_report_export(step: &Step) -> bool {
    matches!(&step.kind, StepKind::Invoke { command, .. } if apart_of(command).is_some())
}

/// Every export of a report in `steps`, however deep.
fn exports_in(steps: &[Step], out: &mut BTreeSet<Uuid7>) {
    for step in steps {
        match &step.kind {
            _ if is_report_export(step) => {
                out.insert(step.step_id);
            }
            StepKind::If { branches, else_body } => {
                branches.iter().for_each(|b| exports_in(&b.body, out));
                exports_in(else_body, out);
            }
            StepKind::Loop { body, .. } => exports_in(body, out),
            _ => {}
        }
    }
}

fn last_steps(steps: &[Step], out: &mut BTreeSet<Uuid7>) {
    /// Whether nothing but reports comes of `step`.
    fn quiet(step: &Step) -> bool {
        match &step.kind {
            StepKind::Invoke { command, .. } => apart_of(command).is_some(),
            StepKind::If { branches, else_body } => branches.iter().flat_map(|b| &b.body).chain(else_body).all(quiet),
            StepKind::Comment { .. } | StepKind::Label { .. } | StepKind::Return { .. } => true,
            _ => false,
        }
    }
    let loud = steps.iter().rposition(|s| !quiet(s)).unwrap_or(0);
    for (i, step) in steps.iter().enumerate() {
        match &step.kind {
            // The last step that does more may still end with reports itself.
            StepKind::If { branches, else_body } if i >= loud => {
                branches.iter().for_each(|b| last_steps(&b.body, out));
                last_steps(else_body, out);
            }
            StepKind::Loop { .. } => exports_in(std::slice::from_ref(step), out),
            _ if i < loud => exports_in(std::slice::from_ref(step), out),
            _ => {}
        }
    }
}

/// `args` as they are in a run: some run ID and serial stand for the placeholders in the name of a file,
/// which the schema of the command does not know.
pub(crate) fn as_in_a_run(def: &CommandDef, args: &BTreeMap<String, Arg>) -> BTreeMap<String, Arg> {
    const SOME_RUN: &str = "00000000-0000-7000-8000-000000000000";
    let mut out = args.clone();
    let name = apart_of(&def.id).and_then(|a| out.get_mut(a.name));
    if let Some(Arg::Literal(CValue::Str(name))) = name {
        *name = name.replace(RUN, SOME_RUN).replace(SERIAL, "S");
    }
    out
}

/// `program` with the value of a parameter in place of an argument that is nothing but the parameter, if the
/// argument is the name or the folder of a file that the command writes. `value` gives the text of a parameter in a
/// run. So the names of the files are known before it starts, whoever chose them. A name that a step computes is not.
pub fn with_names(program: &Program, manifest: &Manifest, value: &dyn Fn(&str) -> Option<String>) -> Program {
    fn walk(steps: &mut [Step], manifest: &Manifest, value: &dyn Fn(&str) -> Option<String>) {
        for step in steps {
            match &mut step.kind {
                StepKind::Invoke { command, major, args, .. } => {
                    let key = CommandRef { id: command.clone(), major: *major };
                    let Some(def) = manifest.commands.get(&key) else { continue };
                    let folder = apart_of(&def.id).map(|a| a.folder);
                    for (name, arg) in args.iter_mut() {
                        if !(names_output(def, name) || folder == Some(name.as_str())) {
                            continue;
                        }
                        let given = if let Arg::Expr(e) = &*arg { value(e.trim()) } else { None };
                        if let Some(text) = given {
                            *arg = Arg::Literal(CValue::Str(text));
                        }
                    }
                }
                StepKind::If { branches, else_body } => {
                    branches.iter_mut().for_each(|b| walk(&mut b.body, manifest, value));
                    walk(else_body, manifest, value);
                }
                StepKind::Loop { body, .. } => walk(body, manifest, value),
                _ => {}
            }
        }
    }
    let mut out = program.clone();
    walk(&mut out.main, manifest, value);
    for sub in &mut out.subroutines {
        // Inside, a parameter of the subroutine hides one of the program.
        let own: BTreeSet<String> = sub.params.iter().map(|p| p.name.clone()).collect();
        walk(&mut sub.body, manifest, &|name| value(name).filter(|_| !own.contains(name)));
    }
    out
}

/// Every file that a step of `program` writes under a fixed handle.
pub fn written(program: &Program, manifest: &Manifest) -> Vec<(CommandRef, Output)> {
    let mut out = Vec::new();
    crate::check::each_step(program, &mut |s| {
        let StepKind::Invoke { command, major, args, .. } = &s.kind else { return };
        let key = CommandRef { id: command.clone(), major: *major };
        let Some(def) = manifest.commands.get(&key) else { return };
        out.extend(outputs(def, args).into_iter().map(|o| (key.clone(), o)));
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
pub const AUXILIARY_FILES: [(&str, &str); 9] = [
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
        found |= args.iter().any(|(k, a)| takes_placeholder(def, k) && serial(a));
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmt::Branch;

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

    /// The other name goes before the ending that an export puts behind it, and a name that no other run has stays.
    #[test]
    fn names_of_a_part_that_is_measured_again() {
        let run = "0190d000-0000-7000-8000-00000000abcd";
        for (file, tables, want) in [
            ("root:w/A.html", false, "root:w/A-resumed-00000000abcd.html"),
            ("root:w/A-meta.json", true, "root:w/A-resumed-00000000abcd-meta.json"),
            ("root:w/A-meta.json", false, "root:w/A-meta-resumed-00000000abcd.json"),
            ("root:w/A-{run}.html", false, "root:w/A-{run}.html"),
        ] {
            let output =
                Output { param: "f".into(), judged: "f".into(), file: file.into(), longest: MAX_NAME_BYTES, tables };
            assert_eq!(output.other(run), want);
        }
    }

    /// A report is written when nothing can fail any more but another export of a report.
    #[test]
    fn a_report_comes_last() {
        let step = |n: u8, kind: StepKind| Step { step_id: Uuid7::from_parts(1, [n; 10]), kind };
        let call = |n: u8, command: &str| {
            step(n, StepKind::Invoke { command: command.into(), major: 1, args: BTreeMap::new(), bind: None })
        };
        let (pdf, csv) = (|n| call(n, "report.export_pdf"), |n| call(n, "report.export_csv"));
        let fit = |n| call(n, "fit.ls_plane");
        let when = |n, body: Vec<Step>, else_body: Vec<Step>| {
            step(n, StepKind::If { branches: vec![Branch { cond: "true".into(), body }], else_body })
        };
        let comment = |n| step(n, StepKind::Comment { text: "c".into() });
        let again = |n, body| {
            let mode = crate::fmt::LoopMode::While { cond: "true".into() };
            step(n, StepKind::Loop { mode, max_iterations: 2, body })
        };
        for (steps, wrong) in [
            (vec![fit(1), pdf(2), comment(3), csv(4)], vec![]),
            (vec![fit(1), when(2, vec![pdf(3)], vec![]), csv(4)], vec![]),
            (vec![when(1, vec![fit(2), pdf(3)], vec![fit(4)]), csv(5)], vec![]),
            (vec![fit(1), pdf(2), step(3, StepKind::Label { name: "end".into() })], vec![]),
            (vec![pdf(1), call(2, "report.generate_report")], vec![1]),
            (vec![pdf(1), step(2, StepKind::Jump { label: "a".into(), cond: None })], vec![1]),
            (vec![pdf(1), fit(2), csv(3)], vec![1]),
            (vec![when(1, vec![pdf(2), fit(3)], vec![csv(4)]), pdf(5)], vec![2]),
            (vec![when(1, vec![pdf(2)], vec![]), fit(3)], vec![2]),
            (vec![again(1, vec![pdf(2)])], vec![2]),
            (vec![fit(1), pdf(2), again(3, vec![fit(4)])], vec![2]),
        ] {
            let mut found = BTreeSet::new();
            last_steps(&steps, &mut found);
            let wrong: BTreeSet<Uuid7> = wrong.into_iter().map(|n| Uuid7::from_parts(1, [n; 10])).collect();
            assert_eq!(found, wrong, "{steps:?}");
        }
    }
}
