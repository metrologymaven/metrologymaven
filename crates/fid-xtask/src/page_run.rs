//! `cargo xtask page-run`: does what a page for users tells them to do, with the `fid` on the `PATH`, and
//! compares every answer with the one on the page. `docs/cli/first-report.md` is such a page; the package
//! smoke tests run it with an installed package on each system.
//!
//! What the fenced blocks of a page mean, by their info string:
//!
//! - `sh`: one command, for the shell a user has (`sh`, on Windows PowerShell:
//!   Windows PowerShell 5.1, or with `--shell pwsh` PowerShell 7). Or `export NAME=value`; then
//!   a `powershell` block with the same variable and value has to follow.
//! - `text`: the answer to the command before it. Every command needs one. `…` stands for any text within a
//!   line. `<name>` stands for an ID: the first time it takes the ID that is there, later it has to be the
//!   same one. A command may use the names of the answers before it.
//!   The answer may have more lines than the page shows; they are printed. A warning or an error among them
//!   is an error of the page.
//! - `json <file>`, `csv <file>`: a file that the user saves in `incoming` of the folder.
//! - `json settings`: the settings file of the computer. Only `--settings` writes it (as administrator, and
//!   only if there is none), to the path that the table of the page names for this system.
//!
//! A line "On Windows, write `a` in place of `b`." changes the file before it, on Windows.
//!
//! `<folder>` is the folder of `--folder`. Any other block is an error, so nothing goes untested unseen.
//! Exit 0: the page is right; 1: it is not; 2: bad usage or input.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub const USAGE: &str = "usage: cargo xtask page-run --page <md> --folder <dir> [--settings | --shell powershell|pwsh]";

/// Any text within a line, in the answers of a page.
const ANY: char = '…';

/// What a page tells its reader to do, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A command, its line on the page, and its answer.
    Run {
        line: usize,
        command: String,
        answer: String,
    },
    Export {
        name: String,
        value: String,
    },
    /// `windows` is what Windows has in its place, when the page says so.
    File {
        name: String,
        text: String,
        windows: Option<String>,
    },
    Settings {
        text: String,
    },
}

/// The steps of a page, or what is wrong with it.
pub fn parse(page: &str) -> Result<Vec<Step>, String> {
    let mut blocks: Vec<(usize, String, String)> = Vec::new();
    let mut open: Option<(usize, String, String)> = None;
    // Block number, what Windows has, what it has it in place of.
    let mut changes: BTreeMap<usize, (&str, &str)> = BTreeMap::new();
    for (i, line) in page.lines().enumerate() {
        match (&mut open, line.strip_prefix("```")) {
            (None, Some(info)) => open = Some((i + 1, info.trim().to_string(), String::new())),
            (Some(_), Some("")) => blocks.extend(open.take()),
            (Some((_, _, text)), _) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, None) => {
                if let Some(rest) = line.strip_prefix("On Windows, write `") {
                    let change = rest.strip_suffix("`.").and_then(|r| r.split_once("` in place of `"));
                    let change = change.ok_or_else(|| format!("line {}: not a change for Windows", i + 1))?;
                    if changes.insert(blocks.len(), change).is_some() {
                        return Err(format!("line {}: a second change of the same file", i + 1));
                    }
                }
            }
        }
    }
    if let Some((line, ..)) = open {
        return Err(format!("line {line}: the block has no end"));
    }
    let mut steps = Vec::new();
    let total = blocks.len();
    let mut blocks = blocks.into_iter().peekable();
    while let Some((line, info, text)) = blocks.next() {
        let change = changes.remove(&(total - blocks.len()));
        let at = |what: &str| format!("line {line}: {what}");
        let mut answer = |kind: &str| blocks.next_if(|(_, info, _)| info == kind).map(|(_, _, text)| text);
        steps.push(match info.split_once(' ').unwrap_or((&info, "")) {
            ("sh", "") => {
                let command = text.trim();
                if command.is_empty() || command.contains('\n') {
                    return Err(at("a `sh` block has one command"));
                }
                if let Some((name, value)) = command.strip_prefix("export ").and_then(|c| c.split_once('=')) {
                    let same = format!("$env:{name} = \"{value}\"");
                    if answer("powershell").is_none_or(|p| p.trim() != same) {
                        return Err(at(&format!("no `powershell` block with {same} follows")));
                    }
                    Step::Export { name: name.into(), value: value.into() }
                } else {
                    let answer = answer("text").ok_or_else(|| at("the command has no answer"))?;
                    Step::Run { line, command: command.into(), answer }
                }
            }
            ("json", "settings") => Step::Settings { text },
            ("json" | "csv", name) if crate::rel::sums::is_valid_name(name) => {
                let windows = match change {
                    None => None,
                    Some((new, old)) if text.matches(old).count() == 1 => Some(text.replace(old, new)),
                    Some((_, old)) => return Err(at(&format!("the file does not have {old} once"))),
                };
                steps.push(Step::File { name: name.into(), text, windows });
                continue;
            }
            _ => return Err(at(&format!("a block `{info}` has no meaning here"))),
        });
    }
    if !changes.is_empty() {
        return Err("a change for Windows does not follow a file".into());
    }
    if !steps.iter().any(|s| matches!(s, Step::Run { .. })) {
        return Err("the page has no command".into());
    }
    Ok(steps)
}

/// The path in the row `| <system> | `<path>` |` of a page.
pub fn settings_path(page: &str, system: &str) -> Option<String> {
    let row = page.lines().find_map(|l| l.strip_prefix(&format!("| {system} | `")))?;
    Some(row.strip_suffix("` |")?.to_string())
}

/// `text` with the IDs that are known in place of their names.
pub fn fill(text: &str, ids: &BTreeMap<String, String>) -> Result<String, String> {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, name, after)) = name_in(rest) {
        out.push_str(before);
        out.push_str(ids.get(name).ok_or_else(|| format!("<{name}> is not known yet"))?);
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

/// The first `<name>` in `text`: what is before it, the name, what is after it.
fn name_in(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    while let Some(start) = text.get(from..)?.find('<').map(|i| from + i) {
        let (before, rest) = (text.get(..start)?, text.get(start + 1..)?);
        if let Some((name, after)) = rest.split_once('>') {
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
                return Some((before, name, after));
            }
        }
        from = start + 1;
    }
    None
}

/// Whether `line` is what `pattern` says. The IDs it finds are added to `ids`.
pub fn matches(pattern: &str, line: &str, ids: &mut BTreeMap<String, String>) -> bool {
    // The part of the pattern before the next `…` or name has to be there as it is.
    let any = pattern.find(ANY);
    let name = name_in(pattern).filter(|(before, ..)| any.is_none_or(|a| before.len() < a));
    if let Some((before, name, after)) = name {
        let Some(rest) = line.strip_prefix(before) else { return false };
        let Some((id, rest)) = rest.split_at_checked(36).filter(|(id, _)| is_id(id)) else { return false };
        if ids.get(name).is_some_and(|known| known != id) {
            return false;
        }
        let mut more = ids.clone();
        more.insert(name.to_string(), id.to_string());
        let ok = matches(after, rest, &mut more);
        if ok {
            *ids = more;
        }
        return ok;
    }
    let Some((before, after)) = pattern.split_once(ANY) else { return pattern == line };
    let Some(rest) = line.strip_prefix(before) else { return false };
    if after.is_empty() {
        return true;
    }
    rest.char_indices().any(|(i, _)| matches(after, rest.get(i..).unwrap_or(""), ids))
}

fn is_id(s: &str) -> bool {
    s.bytes().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
    })
}

/// Whether every line of the page is in the answer, in the same order. Gives the lines that the answer has
/// besides: a program may say more than the page shows. A warning or an error has to be on the page.
pub fn check_answer<'a>(
    page: &str,
    answer: &'a str,
    ids: &mut BTreeMap<String, String>,
) -> Result<Vec<&'a str>, String> {
    let (mut got, mut more) = (answer.lines(), Vec::new());
    for want in page.lines() {
        let before = more.len();
        loop {
            match got.next() {
                Some(line) if matches(want, line, ids) => break,
                Some(line) => more.push(line),
                None => {
                    let line = more.get(before).copied().unwrap_or("(nothing)");
                    return Err(format!("the page says\n  {want}\nbut the answer is\n  {line}"));
                }
            }
        }
    }
    more.extend(got);
    let bad = |l: &&&str| ["warning", "error"].iter().any(|w| l.trim_start().to_ascii_lowercase().starts_with(w));
    match more.iter().find(bad) {
        Some(line) => Err(format!("the answer has a line that is not on the page:\n  {line}")),
        None => Ok(more),
    }
}

/// Does the steps of a page as its reader, in `folder`.
fn run(steps: &[Step], folder: &Path, windows_shell: &str) -> Result<usize, String> {
    let mut ids = BTreeMap::from([("folder".to_string(), slashes(folder))]);
    let mut env: Vec<(&str, &str)> = Vec::new();
    for dir in ["projects", "incoming"] {
        std::fs::create_dir_all(folder.join(dir)).map_err(|e| format!("{}: {e}", folder.join(dir).display()))?;
    }
    let mut count = 0;
    for step in steps {
        match step {
            Step::Settings { .. } => {}
            Step::Export { name, value } => env.push((name, value)),
            Step::File { name, text, windows } => {
                // As the editor of the system saves it.
                let text = match windows {
                    _ if !cfg!(windows) => text.clone(),
                    other => other.as_ref().unwrap_or(text).replace('\n', "\r\n"),
                };
                let path = folder.join("incoming").join(name);
                std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            Step::Run { line, command, answer } => {
                let at = |e: String| format!("line {line}: {command}\n{e}");
                let command = fill(command, &ids).map_err(at)?;
                let mut shell = if cfg!(windows) {
                    let mut c = Command::new(windows_shell);
                    c.args(["-NoProfile", "-NonInteractive", "-Command"]).arg(format!("{command}; exit $LASTEXITCODE"));
                    c
                } else {
                    let mut c = Command::new("sh");
                    c.args(["-c", &command]);
                    c
                };
                let o = shell.envs(env.iter().copied()).current_dir(folder).output().map_err(|e| at(e.to_string()))?;
                let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                if !o.status.success() {
                    return Err(at(format!("{}\n{out}{err}", o.status)));
                }
                let more = check_answer(answer, &out, &mut ids).map_err(at)?;
                println!("ok: {command}");
                for line in more {
                    println!("  not on the page: {line}");
                }
                count += 1;
            }
        }
    }
    Ok(count)
}

/// A path as the page says to write it.
fn slashes(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.into_owned()
    }
}

/// Writes the settings file of the page, where it says.
fn write_settings(page: &str, steps: &[Step], folder: &Path) -> Result<PathBuf, String> {
    let system = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "Linux",
    };
    let mut path = settings_path(page, system).ok_or("the page names no settings file for this system")?;
    if let Some(rest) = path.strip_prefix('%') {
        let (name, rest) = rest.split_once('%').ok_or("the path of the settings file is not one")?;
        path = format!("{}{rest}", std::env::var(name).map_err(|_| format!("%{name}% is not set"))?);
    }
    let text = steps.iter().find_map(|s| if let Step::Settings { text } = s { Some(text) } else { None });
    let text = fill(text.ok_or("the page has no settings")?, &BTreeMap::from([("folder".into(), slashes(folder))]))?;
    let path = PathBuf::from(path);
    if path.exists() {
        return Err(format!("{} is there already", path.display()));
    }
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(io)?;
    std::fs::write(&path, text).map_err(io)?;
    Ok(path)
}

pub fn cli(args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (page, folder, settings, shell) = match args.as_slice() {
        ["--page", page, "--folder", folder] => (*page, Path::new(folder), false, "powershell"),
        ["--page", page, "--folder", folder, "--settings"] => (*page, Path::new(folder), true, ""),
        ["--page", page, "--folder", folder, "--shell", shell @ ("powershell" | "pwsh")] if cfg!(windows) => {
            (*page, Path::new(folder), false, *shell)
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !folder.is_absolute() {
        eprintln!("page-run: --folder has to be a full path");
        return ExitCode::from(2);
    }
    let parsed = std::fs::read_to_string(page).map_err(|e| e.to_string()).and_then(|t| Ok((parse(&t)?, t)));
    let (steps, text) = match parsed {
        Ok(p) => p,
        Err(e) => {
            eprintln!("page-run: {page}: {e}");
            return ExitCode::from(2);
        }
    };
    let done = if settings {
        write_settings(&text, &steps, folder).map(|p| format!("wrote {}", p.display()))
    } else {
        run(&steps, folder, shell).map(|n| format!("{page}: {n} commands answer as the page says"))
    };
    match done {
        Ok(what) => {
            println!("{what}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("page-run: {page}: {e}");
            ExitCode::from(1)
        }
    }
}
