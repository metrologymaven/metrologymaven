//! Shell completion scripts generated from the CLI tree. Spec node `AUTO.CLI.COMP`.
//!
//! [`scripts`] turns one [`CliTree`] into a completion script for bash, zsh, fish and
//! PowerShell. Every word a script offers comes from the tree or from the unit table of
//! [`crate::args::UNITS`]; the templates hold no command names (REQ-AUTO.CLI.COMP-001, -002).
//!
//! What is completed, the same in every shell:
//!
//! | Position | Offered |
//! |---|---|
//! | first word | the domains, the host subcommands `ctrl` and `mcp`, and `--help`, `--version`, `help` |
//! | second word | the verb-objects of that domain |
//! | after that | the flags of that command: the reserved flags and one per parameter |
//! | value of a quantity parameter | the typed number followed by each unit of its kind (`3` gives `3mm`, `3cm`, ...) |
//! | value of a boolean parameter | `true`, `false` |
//! | value of a parameter whose schema lists its texts | those texts, but none that a shell would need quoted |
//! | value of `--major` | the live majors of the command |
//! | value of a file (`path_like`) or `--project` | file names, from the shell |
//! | value of `--params` | `-` (standard input); a handle such as `@root:in/p.json` is typed |
//! | value of any other parameter | nothing |
//!
//! A major is offered when [`crate::dispatch::visible`] shows it to a human: one whose
//! lifecycle is `hidden` or `removed` is absent, and a command with no other major is not
//! offered (nor listed in [`covers`]). In bash, a value after `--flag=` is completed like one
//! after `--flag`; after a `:` nothing is offered. Flags are those of every live major, so a flag
//! that only an older major has is offered too (it needs `--major`). A number is read by the
//! grammar of the bus, `[+-]?\d+(\.\d+)?([eE][+-]?\d+)?`, as in `AUTO.CLI.ARGS`; a kind whose only
//! unit is `1` (`dimensionless`) offers none, because its unit may be left out.
//!
//! Every word must be made of `A-Z a-z 0-9 . _ + -` and must not start with `+` or `.`, so no
//! script quotes anything it offers; a tree with another word is refused (`emit_failed`).
//! The scripts are a pure function of the tree: two generations are byte-identical (AC-4).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::args::UNITS;
use crate::dispatch::{flag_of, has_flag, visible, RESERVED_FLAGS};
use crate::tree::{CliCommand, CliMajor, CliParam, CliTree, CliTreeError, RESERVED_HOST_SUBCOMMANDS};
use fid_surface::roots::PrincipalKind;
use fid_types::CommandId;

/// Surface name of the completion scripts: they are written to `<out>/completions/`.
pub const SURFACE: &str = "completions";
/// The bash script.
pub const BASH_FILE: &str = "fid.bash";
/// The zsh script (the name a `fpath` entry would have).
pub const ZSH_FILE: &str = "_fid";
/// The fish script.
pub const FISH_FILE: &str = "fid.fish";
/// The PowerShell script.
pub const POWERSHELL_FILE: &str = "fid.ps1";

/// First words that are not commands: help and version (`AUTO.CLI.TREE`).
const HELP_WORDS: [&str; 3] = ["--help", "--version", "help"];
/// The number a quantity starts with: the grammar of the bus (`AUTO.CLI.ARGS`).
const NUMBER_RE: &str = r"^([+-]?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?)";

/// One generated script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// File name inside the `completions` surface.
    pub file: &'static str,
    /// The script, without the generated header (the surface generator adds it).
    pub text: String,
}

/// What the value of a flag completes to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    /// The typed number followed by each unit.
    Units(Vec<String>),
    /// These words.
    Words(Vec<String>),
    /// File names.
    Files,
    /// Nothing: the value is free text, a number or JSON.
    Free,
}

/// One command as the scripts see it.
#[derive(Debug, Clone)]
struct Cmd {
    domain: String,
    verb: String,
    /// Every flag, sorted.
    flags: Vec<String>,
    /// The flags that take a value, and what it completes to.
    values: BTreeMap<String, Value>,
}

impl Cmd {
    fn key(&self) -> String {
        format!("{} {}", self.domain, self.verb)
    }
}

/// The words of the tree, ready for the templates.
struct Model {
    /// Domains with a live command, and the host subcommands, sorted.
    firsts: Vec<String>,
    /// Verb-objects per domain, sorted.
    verbs: BTreeMap<String, Vec<String>>,
    /// Commands sorted by domain and verb-object.
    cmds: Vec<Cmd>,
}

/// The four completion scripts of `tree`, in the order bash, zsh, fish, PowerShell
/// (REQ-AUTO.CLI.COMP-001).
pub fn scripts(tree: &CliTree) -> Result<Vec<Script>, CliTreeError> {
    let m = model(tree)?;
    Ok(vec![
        Script { file: BASH_FILE, text: bash(&m) },
        Script { file: ZSH_FILE, text: zsh(&m) },
        Script { file: FISH_FILE, text: fish(&m) },
        Script { file: POWERSHELL_FILE, text: powershell(&m) },
    ])
}

/// Whether `w` can be written in every shell without quotes.
fn plain(w: &str) -> bool {
    !w.is_empty()
        && !w.starts_with(['+', '.'])
        && w.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

fn check(w: &str, what: &str) -> Result<(), CliTreeError> {
    if plain(w) {
        Ok(())
    } else {
        Err(CliTreeError::Emit(format!(
            "{what} {w:?} cannot be completed: a completed word is made of A-Z a-z 0-9 . _ + -"
        )))
    }
}

fn live(m: &&CliMajor) -> bool {
    visible(m, PrincipalKind::Human)
}

/// The command majors the scripts offer: those [`crate::dispatch::visible`] shows to a human.
/// These make up the `completions` surface index.
pub fn covers(tree: &CliTree) -> Vec<CommandId> {
    tree.domains.values().flatten().flat_map(|c| c.majors.iter().filter(live)).map(|m| m.command_id.clone()).collect()
}

/// The units a quantity parameter completes to, or `None` when it is no quantity or its kind
/// has no unit to type.
fn units(p: &CliParam) -> Option<Vec<String>> {
    let kind = match &p.items {
        Some(items) => items.quantity_kind.as_deref(),
        None => p.quantity_kind.as_deref(),
    }?;
    let (_, list) = UNITS.iter().find(|(k, _)| *k == kind)?;
    let list: Vec<String> = list.iter().filter(|u| **u != "1").map(|u| (*u).to_string()).collect();
    (!list.is_empty()).then_some(list)
}

fn value_of(p: &CliParam) -> Value {
    if let Some(list) = units(p) {
        return Value::Units(list);
    }
    if p.path_like {
        return Value::Files;
    }
    let accepts = p.items.as_ref().map_or(p.accepts, |i| i.accepts);
    if accepts.without_null().names() == ["boolean"] {
        return Value::Words(vec!["false".to_string(), "true".to_string()]);
    }
    // A text that some shell would need quoted is not offered; `--help` lists it.
    let choices: Vec<String> = p.choices.iter().filter(|c| plain(c)).cloned().collect();
    if !choices.is_empty() {
        return Value::Words(choices);
    }
    Value::Free
}

fn cmd_of(c: &CliCommand) -> Result<Option<Cmd>, CliTreeError> {
    let majors: Vec<&CliMajor> = c.majors.iter().filter(live).collect();
    let (Some(domain), Some(verb)) = (c.path.get(1), c.verb()) else {
        return Err(CliTreeError::Emit(format!("{}: CLI path {:?} has no domain and verb", c.command_id, c.path)));
    };
    if majors.is_empty() {
        return Ok(None);
    }
    check(domain, "domain")?;
    check(verb, "verb-object")?;
    let mut values = BTreeMap::new();
    let mut flags: BTreeSet<String> = RESERVED_FLAGS.iter().map(|f| (*f).to_string()).collect();
    // Oldest first, so the newest major that declares a parameter decides its value.
    for m in &majors {
        for p in m.params.iter().filter(|p| has_flag(&p.name)) {
            let flag = flag_of(&p.name);
            check(&flag, "flag")?;
            flags.insert(flag.clone());
            values.insert(flag, value_of(p));
        }
    }
    let nums = majors.iter().map(|m| m.major.to_string()).collect();
    values.insert("--major".to_string(), Value::Words(nums));
    // `--params` reads `-` or a handle, never a path (`AUTO.CLI.ARGS`); `--project` takes a path.
    values.insert("--params".to_string(), Value::Words(vec!["-".to_string()]));
    values.insert("--project".to_string(), Value::Files);
    for v in values.values() {
        if let Value::Units(w) | Value::Words(w) = v {
            for word in w {
                check(word, "value")?;
            }
        }
    }
    Ok(Some(Cmd { domain: domain.clone(), verb: verb.to_string(), flags: flags.into_iter().collect(), values }))
}

fn model(tree: &CliTree) -> Result<Model, CliTreeError> {
    let mut cmds = Vec::new();
    for list in tree.domains.values() {
        for c in list {
            if let Some(cmd) = cmd_of(c)? {
                cmds.push(cmd);
            }
        }
    }
    cmds.sort_by(|a, b| (&a.domain, &a.verb).cmp(&(&b.domain, &b.verb)));
    let mut verbs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &cmds {
        verbs.entry(c.domain.clone()).or_default().push(c.verb.clone());
    }
    let mut firsts: BTreeSet<String> = verbs.keys().cloned().collect();
    firsts.extend(RESERVED_HOST_SUBCOMMANDS.iter().map(|s| (*s).to_string()));
    firsts.extend(HELP_WORDS.iter().map(|s| (*s).to_string()));
    Ok(Model { firsts: firsts.into_iter().collect(), verbs, cmds })
}

/// Value flags of `c` grouped by what they complete to, in a fixed order: units and words one
/// flag at a time, then all file flags, then all free flags.
fn groups(c: &Cmd) -> (Vec<(&str, &Value)>, Vec<&str>, Vec<&str>) {
    let mut one = Vec::new();
    let mut files = Vec::new();
    let mut free = Vec::new();
    for (flag, v) in &c.values {
        match v {
            Value::Units(_) | Value::Words(_) => one.push((flag.as_str(), v)),
            Value::Files => files.push(flag.as_str()),
            Value::Free => free.push(flag.as_str()),
        }
    }
    (one, files, free)
}

// ------------------------------------------------------------------ bash

fn bash(m: &Model) -> String {
    let mut s = String::new();
    s.push_str("# Completion of `fid` for bash. Load it with: source fid.bash\n\n");
    s.push_str("_fid_quantity() {\n");
    let _ = writeln!(s, "    local re='{NUMBER_RE}' num u");
    s.push_str("    [[ $cur =~ $re ]] || return 0\n");
    s.push_str("    num=${BASH_REMATCH[1]}\n");
    s.push_str("    for u in \"$@\"; do\n");
    s.push_str("        if [[ $num$u == \"$cur\"* ]]; then COMPREPLY+=(\"$num$u\"); fi\n");
    s.push_str("    done\n");
    s.push_str("}\n\n");
    s.push_str("_fid_files() {\n");
    s.push_str("    compopt -o filenames 2>/dev/null\n");
    s.push_str("    local IFS=$'\\n'\n");
    s.push_str("    COMPREPLY=($(compgen -f -- \"$cur\"))\n");
    s.push_str("}\n\n");
    s.push_str("_fid() {\n");
    s.push_str("    local cur=${COMP_WORDS[COMP_CWORD]} prev=\n");
    s.push_str("    COMPREPLY=()\n");
    s.push_str("    if (( COMP_CWORD > 0 )); then prev=${COMP_WORDS[COMP_CWORD-1]}; fi\n");
    s.push_str("    # bash splits `--flag=value` and `root:path` at `=` and `:` (COMP_WORDBREAKS).\n");
    s.push_str("    local eq=\n");
    s.push_str(
        "    if [[ $prev == \"=\" ]] && (( COMP_CWORD > 3 )); then prev=${COMP_WORDS[COMP_CWORD-2]}; eq=1; fi\n",
    );
    s.push_str("    if [[ $prev == \":\" ]]; then return 0; fi\n");
    s.push_str("    if (( COMP_CWORD == 1 )); then\n");
    let _ = writeln!(s, "        COMPREPLY=($(compgen -W '{}' -- \"$cur\"))", m.firsts.join(" "));
    s.push_str("        return 0\n    fi\n");
    s.push_str("    if (( COMP_CWORD == 2 )); then\n");
    s.push_str("        case ${COMP_WORDS[1]} in\n");
    for (d, vs) in &m.verbs {
        let _ = writeln!(s, "            {d}) COMPREPLY=($(compgen -W '{}' -- \"$cur\")) ;;", vs.join(" "));
    }
    s.push_str("        esac\n        return 0\n    fi\n");
    s.push_str("    case \"${COMP_WORDS[1]} ${COMP_WORDS[2]} $prev\" in\n");
    for c in &m.cmds {
        let k = c.key();
        let (one, files, free) = groups(c);
        for (flag, v) in one {
            match v {
                Value::Units(u) => {
                    let _ = writeln!(s, "        '{k} {flag}') _fid_quantity {}; return 0 ;;", u.join(" "));
                }
                Value::Words(w) => {
                    let _ = writeln!(
                        s,
                        "        '{k} {flag}') COMPREPLY=($(compgen -W '{}' -- \"$cur\")); return 0 ;;",
                        w.join(" ")
                    );
                }
                Value::Files | Value::Free => {}
            }
        }
        if !files.is_empty() {
            let _ = writeln!(s, "        {}) _fid_files; return 0 ;;", alts(&k, &files, "|"));
        }
        if !free.is_empty() {
            let _ = writeln!(s, "        {}) return 0 ;;", alts(&k, &free, "|"));
        }
    }
    s.push_str("    esac\n");
    s.push_str("    if [[ -n $eq ]]; then return 0; fi\n");
    s.push_str("    case \"${COMP_WORDS[1]} ${COMP_WORDS[2]}\" in\n");
    for c in &m.cmds {
        let _ = writeln!(s, "        '{}') COMPREPLY=($(compgen -W '{}' -- \"$cur\")) ;;", c.key(), c.flags.join(" "));
    }
    s.push_str("    esac\n    return 0\n}\n\n");
    s.push_str("complete -F _fid fid\n");
    s
}

/// `'k f1'|'k f2'` (bash, zsh) or `'k f1', 'k f2'` (PowerShell).
fn alts(key: &str, flags: &[&str], sep: &str) -> String {
    flags.iter().map(|f| format!("'{key} {f}'")).collect::<Vec<_>>().join(sep)
}

// ------------------------------------------------------------------ zsh

fn zsh(m: &Model) -> String {
    let mut s = String::new();
    s.push_str("# Completion of `fid` for zsh. Load it after compinit with: source _fid\n\n");
    s.push_str("_fid_quantity() {\n");
    let _ = writeln!(s, "    local re='{NUMBER_RE}' num u");
    s.push_str("    local -a c\n");
    s.push_str("    [[ $PREFIX =~ $re ]] || return 0\n");
    s.push_str("    num=$match[1]\n");
    s.push_str("    for u in \"$@\"; do c+=(\"$num$u\"); done\n");
    s.push_str("    compadd -- $c\n");
    s.push_str("}\n\n");
    s.push_str("_fid() {\n");
    s.push_str("    emulate -L zsh\n");
    s.push_str("    local prev=$words[CURRENT-1]\n");
    s.push_str("    if (( CURRENT == 2 )); then\n");
    let _ = writeln!(s, "        compadd -- {}", m.firsts.join(" "));
    s.push_str("        return\n    fi\n");
    s.push_str("    if (( CURRENT == 3 )); then\n");
    s.push_str("        case $words[2] in\n");
    for (d, vs) in &m.verbs {
        let _ = writeln!(s, "            ({d}) compadd -- {} ;;", vs.join(" "));
    }
    s.push_str("        esac\n        return\n    fi\n");
    s.push_str("    case \"$words[2] $words[3] $prev\" in\n");
    for c in &m.cmds {
        let k = c.key();
        let (one, files, free) = groups(c);
        for (flag, v) in one {
            match v {
                Value::Units(u) => {
                    let _ = writeln!(s, "        ('{k} {flag}') _fid_quantity {}; return ;;", u.join(" "));
                }
                Value::Words(w) => {
                    let _ = writeln!(s, "        ('{k} {flag}') compadd -- {}; return ;;", w.join(" "));
                }
                Value::Files | Value::Free => {}
            }
        }
        if !files.is_empty() {
            let _ = writeln!(s, "        ({}) _files; return ;;", alts(&k, &files, "|"));
        }
        if !free.is_empty() {
            let _ = writeln!(s, "        ({}) return ;;", alts(&k, &free, "|"));
        }
    }
    s.push_str("    esac\n");
    s.push_str("    case \"$words[2] $words[3]\" in\n");
    for c in &m.cmds {
        let _ = writeln!(s, "        ('{}') compadd -- {} ;;", c.key(), c.flags.join(" "));
    }
    s.push_str("    esac\n}\n\n");
    s.push_str("compdef _fid fid\n");
    s
}

// ------------------------------------------------------------------ fish

fn fish(m: &Model) -> String {
    let mut s = String::new();
    s.push_str("# Completion of `fid` for fish. Load it with: source fid.fish\n\n");
    s.push_str("function __fid_at\n");
    s.push_str("    set -l t (commandline -opc)\n");
    s.push_str("    test (count $t) -eq $argv[1]; or return 1\n");
    s.push_str("    test (count $argv) -lt 2; or test \"$t[2]\" = \"$argv[2]\"\n");
    s.push_str("end\n\n");
    s.push_str("function __fid_cmd\n");
    s.push_str("    set -l t (commandline -opc)\n");
    s.push_str("    test (count $t) -ge 3; and test \"$t[2] $t[3]\" = \"$argv[1]\"\n");
    s.push_str("end\n\n");
    s.push_str("function __fid_quantity\n");
    let fish_re = "^[+-]?[0-9]+(?:\\.[0-9]+)?(?:[eE][+-]?[0-9]+)?";
    let _ = writeln!(s, "    set -l num (string match -r -- '{fish_re}' (commandline -ct)); or return 0");
    s.push_str("    for u in $argv\n        echo $num$u\n    end\n");
    s.push_str("end\n\n");
    s.push_str("complete -c fid -f\n");
    let _ = writeln!(s, "complete -c fid -n '__fid_at 1' -a '{}'", m.firsts.join(" "));
    for (d, vs) in &m.verbs {
        let _ = writeln!(s, "complete -c fid -n '__fid_at 2 {d}' -a '{}'", vs.join(" "));
    }
    for c in &m.cmds {
        let cond = format!("-n '__fid_cmd \"{}\"'", c.key());
        for flag in &c.flags {
            let long = flag.trim_start_matches('-');
            let tail = match c.values.get(flag) {
                None => String::new(),
                Some(Value::Units(u)) => format!(" -x -a '(__fid_quantity {})'", u.join(" ")),
                Some(Value::Words(w)) => format!(" -x -a '{}'", w.join(" ")),
                Some(Value::Files) => " -r -F".to_string(),
                Some(Value::Free) => " -x".to_string(),
            };
            let _ = writeln!(s, "complete -c fid {cond} -l {long}{tail}");
        }
    }
    s
}

// ------------------------------------------------------------------ PowerShell

fn ps_list(words: &[String]) -> String {
    let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
    format!("@({})", quoted.join(", "))
}

fn powershell(m: &Model) -> String {
    let mut s = String::new();
    s.push_str("# Completion of `fid` for PowerShell. Load it with: . ./fid.ps1\n\n");
    s.push_str("Register-ArgumentCompleter -Native -CommandName fid, fid.exe -ScriptBlock {\n");
    s.push_str("    param($wordToComplete, $commandAst, $cursorPosition)\n");
    s.push_str("    $before = @($commandAst.CommandElements | Where-Object { $_.Extent.EndOffset -lt $cursorPosition } | ForEach-Object { $_.Extent.Text })\n");
    s.push_str("    $n = $before.Count\n");
    s.push_str("    $candidates = @()\n");
    s.push_str("    if ($n -eq 1) {\n");
    let _ = writeln!(s, "        $candidates = {}", ps_list(&m.firsts));
    s.push_str("    } elseif ($n -eq 2) {\n");
    s.push_str("        switch -CaseSensitive ($before[1]) {\n");
    for (d, vs) in &m.verbs {
        let _ = writeln!(s, "            '{d}' {{ $candidates = {} }}", ps_list(vs));
    }
    s.push_str("        }\n");
    s.push_str("    } elseif ($n -ge 3) {\n");
    s.push_str("        $cmd = $before[1] + ' ' + $before[2]\n");
    s.push_str("        $units = $null\n");
    s.push_str("        $values = $null\n");
    s.push_str("        switch -CaseSensitive ($cmd + ' ' + $before[$n - 1]) {\n");
    for c in &m.cmds {
        let k = c.key();
        let (one, files, free) = groups(c);
        for (flag, v) in one {
            match v {
                Value::Units(u) => {
                    let _ = writeln!(s, "            '{k} {flag}' {{ $units = {} }}", ps_list(u));
                }
                Value::Words(w) => {
                    let _ = writeln!(s, "            '{k} {flag}' {{ $values = {} }}", ps_list(w));
                }
                Value::Files | Value::Free => {}
            }
        }
        // A file or free value: nothing of ours, so PowerShell offers its paths.
        for flag in files.iter().chain(free.iter()) {
            let _ = writeln!(s, "            '{k} {flag}' {{ return }}");
        }
    }
    s.push_str("        }\n");
    s.push_str("        if ($units) {\n");
    let _ = writeln!(s, "            if ($wordToComplete -cmatch '{NUMBER_RE}') {{");
    s.push_str("                $num = $Matches[1]\n");
    s.push_str("                $candidates = @($units | ForEach-Object { $num + $_ })\n");
    s.push_str("            }\n");
    s.push_str("        } elseif ($values) {\n");
    s.push_str("            $candidates = $values\n");
    s.push_str("        } else {\n");
    s.push_str("            switch -CaseSensitive ($cmd) {\n");
    for c in &m.cmds {
        let _ = writeln!(s, "                '{}' {{ $candidates = {} }}", c.key(), ps_list(&c.flags));
    }
    s.push_str("            }\n");
    s.push_str("        }\n");
    s.push_str("    }\n");
    s.push_str("    $candidates | Where-Object { $_.StartsWith($wordToComplete, [System.StringComparison]::Ordinal) } | ForEach-Object {\n");
    s.push_str("        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n");
    s.push_str("    }\n");
    s.push_str("}\n");
    s
}
