//! Acceptance tests for spec node `AUTO.CLI.COMP`: the completion scripts generated from the
//! CLI tree. AC-1 (the four files with their header) runs the surface generator, so it lives in
//! `crates/fid-surface-gen/tests/completions.rs`. AC-2 and AC-3 load the bash script in bash
//! (Linux), and the PowerShell script in Windows PowerShell (Windows).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use fid_cli::completion::{covers, scripts, Script, BASH_FILE, FISH_FILE, POWERSHELL_FILE, ZSH_FILE};
use fid_cli::{emit, parse_tree, CliTree};
use fid_surface::project;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> Vec<u8> {
    fs::read(repo_root().join(rel)).unwrap()
}

fn tree_of(manifest: &str) -> CliTree {
    fid_cli::tree::build(&project(&read(manifest)).unwrap()).unwrap().0
}

fn script<'a>(all: &'a [Script], file: &str) -> &'a str {
    &all.iter().find(|s| s.file == file).unwrap().text
}

/// The scripts of `min-classes.json` are the ones the independent Python generator writes
/// (`fixtures/cli/completions/make_fixtures.py`), byte for byte.
#[test]
fn scripts_match_the_independent_fixtures() {
    let all = scripts(&tree_of("fixtures/manifest/min-classes.json")).unwrap();
    let files: Vec<&str> = all.iter().map(|s| s.file).collect();
    assert_eq!(files, [BASH_FILE, ZSH_FILE, FISH_FILE, POWERSHELL_FILE]);
    for s in &all {
        let want = read(&format!("fixtures/cli/completions/min-classes/{}", s.file));
        assert_eq!(s.text.as_bytes(), want.as_slice(), "{}", s.file);
    }
}

/// AC-4: two generations are byte-identical, and the scripts of the tree as written to
/// `cli-tree.json` and read back are the same: they come from the tree alone (REQ-001).
#[test]
fn ac4_generation_is_deterministic_and_from_the_tree() {
    let proj = project(&read("fixtures/manifest/min-classes.json")).unwrap();
    let built = fid_cli::tree::build(&proj).unwrap().0;
    let reread = parse_tree(&emit(&proj).unwrap().bytes).unwrap();
    let a = scripts(&built).unwrap();
    assert_eq!(a, scripts(&built).unwrap());
    assert_eq!(a, scripts(&reread).unwrap());
}

/// REQ-002: every command path of the tree is offered, in every shell, and a command whose only
/// major is removed or hidden is not.
#[test]
fn every_live_path_is_offered_and_no_other() {
    let mut tree = tree_of("fixtures/manifest/min-classes.json");
    let mut paths = Vec::new();
    for cmds in tree.domains.values() {
        for c in cmds {
            paths.push((c.path[1].clone(), c.path[2].clone()));
        }
    }
    let all = scripts(&tree).unwrap();
    for (d, v) in &paths {
        let key = format!("'{d} {v}')");
        assert!(script(&all, BASH_FILE).contains(&key), "bash {key}");
        assert!(script(&all, ZSH_FILE).contains(&format!("('{d} {v}')")), "zsh {key}");
        assert!(script(&all, FISH_FILE).contains(&format!("__fid_cmd \"{d} {v}\"")), "fish {key}");
        assert!(script(&all, POWERSHELL_FILE).contains(&format!("'{d} {v}' {{ $candidates")), "ps {key}");
    }

    // `trust sign-record` has one major: removed, it disappears, and its domain with it.
    let trust = tree.domains.get_mut("trust").unwrap();
    assert_eq!(trust.len(), 1);
    trust[0].majors[0].lifecycle = Some("removed".to_string());
    // `align adopt-alignment` hidden: the domain stays, for its other verbs.
    let align = tree.domains.get_mut("align").unwrap();
    align.iter_mut().find(|c| c.path[2] == "adopt-alignment").unwrap().majors[0].lifecycle = Some("hidden".to_string());
    let all = scripts(&tree).unwrap();
    for s in &all {
        assert!(!s.text.contains("sign-record"), "{}", s.file);
        assert!(!s.text.contains("adopt-alignment"), "{}", s.file);
        assert!(s.text.contains("run-bestfit"), "{}", s.file);
    }
    assert!(!script(&all, BASH_FILE).contains(" trust "), "the domain of no live command is gone");
    // Nothing takes the removed command's place.
    assert!(script(&all, BASH_FILE).contains(
        "COMPREPLY=($(compgen -W '--help --version align ctrl egress help mcp motion plugin probe program project rpt sim' -- \"$cur\"))"
    ));
    let keys = script(&all, POWERSHELL_FILE).lines().filter(|l| l.contains("{ $candidates = @('--")).count();
    assert_eq!(keys, paths.len() - 2);
    // The index lists exactly the majors offered.
    let covered: Vec<String> = covers(&tree).iter().map(|c| c.as_str().to_string()).collect();
    assert!(!covered.iter().any(|c| c.starts_with("trust.sign_record") || c.starts_with("align.adopt_alignment")));
    assert!(covered.contains(&"align.run_bestfit@2".to_string()));
}

/// Every word of the program's own registry can be completed: generation would otherwise fail
/// for every surface.
#[test]
fn the_workspace_manifest_generates() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let workspace = fid_registry_build::build_workspace(&catalogue).unwrap().bytes;
    let tree = fid_cli::tree::build(&project(&workspace).unwrap()).unwrap().0;
    let all = scripts(&tree).unwrap();
    assert_eq!(all.len(), 4);
    assert!(!covers(&tree).is_empty());
}

/// A kind whose only unit is `1` offers no unit, since it may be left out; a parameter named like
/// a reserved flag has no flag of its own, so no value rule either (`AUTO.CLI.DISPATCH`).
#[test]
fn dimensionless_and_reserved_names() {
    let mut tree = tree_of("fixtures/manifest/min-classes.json");
    let cmd = tree.domains.get_mut("align").unwrap().iter_mut().find(|c| c.path[2] == "set-datum").unwrap();
    let params = &mut cmd.majors[0].params;
    params.iter_mut().find(|p| p.name == "angle").unwrap().quantity_kind = Some("dimensionless".to_string());
    params.iter_mut().find(|p| p.name == "offset").unwrap().name = "dry_run".to_string();
    let all = scripts(&tree).unwrap();
    let bash = script(&all, BASH_FILE);
    assert!(!bash.contains("'align set-datum --angle') _fid_quantity"), "{bash}");
    let free = bash.lines().find(|l| l.contains("'align set-datum --angle'")).unwrap();
    assert!(free.ends_with(") return 0 ;;"), "{free}");
    assert!(!bash.contains("'align set-datum --dry-run'"), "a reserved flag takes no value");
    assert!(!script(&all, FISH_FILE).contains("-l dry-run -x"));
}

/// REQ-003 and AC-3 without a shell: the quantity flags of `demo set-offset` offer the units of
/// their kind, an array of lengths too; a kind without units (`mass`) and the free parameters
/// offer nothing; a boolean offers `false true`; a file parameter offers files.
#[test]
fn values_follow_the_declaration() {
    let all = scripts(&tree_of("fixtures/manifest/cli-args.json")).unwrap();
    let bash = script(&all, BASH_FILE);
    let length = "cm ft in m mm nm thou um";
    for flag in ["--offset", "--corner"] {
        assert!(bash.contains(&format!("'demo set-offset {flag}') _fid_quantity {length}; return 0 ;;")), "{flag}");
    }
    assert!(bash.contains("'demo set-offset --deep') COMPREPLY=($(compgen -W 'false true' -- \"$cur\"))"));
    let files = bash.lines().find(|l| l.contains("_fid_files; return 0")).unwrap();
    for flag in ["--file", "--other-file", "--project"] {
        assert!(files.contains(&format!("'demo set-offset {flag}'")), "{flag}");
    }
    // The texts that the schema of the parameter lists.
    assert!(bash.contains("'demo set-offset --mode') COMPREPLY=($(compgen -W 'fast exact' -- \"$cur\")); return 0 ;;"));
    // `--params` takes `-` or a handle, never a path.
    assert!(!files.contains("--params"));
    assert!(bash.contains("'demo set-offset --params') COMPREPLY=($(compgen -W '-' -- \"$cur\")); return 0 ;;"));
    let free = bash.lines().find(|l| l.ends_with(") return 0 ;;")).unwrap();
    for flag in ["--load", "--label", "--count", "--ratio", "--share"] {
        assert!(free.contains(&format!("'demo set-offset {flag}'")), "{flag}");
    }
    let fish = script(&all, FISH_FILE);
    assert!(fish.contains(&format!("-l offset -x -a '(__fid_quantity {length})'")));
    assert!(fish.contains("-l file -r -F"));
    assert!(fish.contains("-l load -x\n"));
}

/// A word a shell would have to quote is refused at generation, not written.
#[test]
fn a_word_that_needs_quoting_is_refused() {
    let mut tree = tree_of("fixtures/manifest/min-classes.json");
    let cmds = tree.domains.get_mut("align").unwrap();
    cmds[0].path[2] = "adopt alignment".to_string();
    let err = scripts(&tree).unwrap_err().to_string();
    assert!(err.contains("\"adopt alignment\" cannot be completed"), "{err}");

    let mut tree = tree_of("fixtures/manifest/min-classes.json");
    let cmds = tree.domains.get_mut("align").unwrap();
    cmds[0].path[1] = "$(x)".to_string();
    assert!(scripts(&tree).is_err());

    // A word starting with `+` or `.` would be read as an option or a hidden file by some shell.
    for bad in [".hidden", "+x"] {
        let mut tree = tree_of("fixtures/manifest/min-classes.json");
        tree.domains.get_mut("align").unwrap()[0].path[2] = bad.to_string();
        assert!(scripts(&tree).is_err(), "{bad}");
    }
}

#[cfg(target_os = "linux")]
fn bash_complete(script: &str, words: &[&str]) -> Vec<String> {
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    // One file per call: the tests run in parallel, as threads of one process (`cargo test`) or as
    // processes (`cargo nextest`).
    static N: AtomicUsize = AtomicUsize::new(0);
    let name = format!("fid-comp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(BASH_FILE);
    fs::write(&file, script).unwrap();
    let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
    let line = format!(
        "source '{}'; COMP_WORDS=({}); COMP_CWORD={}; _fid; printf '%s\\n' \"${{COMPREPLY[@]}}\"",
        file.display(),
        quoted.join(" "),
        words.len() - 1
    );
    let out = Command::new("bash").args(["--norc", "--noprofile", "-c", &line]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    fs::remove_dir_all(&dir).unwrap();
    String::from_utf8(out.stdout).unwrap().lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// AC-2: in bash, completing `fid al` offers exactly the fixture's domains starting with `al`.
#[cfg(target_os = "linux")]
#[test]
fn ac2_bash_completes_the_domains() {
    let tree = tree_of("fixtures/manifest/min-classes.json");
    let all = scripts(&tree).unwrap();
    let want: Vec<String> = tree.domains.keys().filter(|d| d.starts_with("al")).cloned().collect();
    assert_eq!(bash_complete(script(&all, BASH_FILE), &["fid", "al"]), want);
    let verbs = bash_complete(script(&all, BASH_FILE), &["fid", "align", ""]);
    assert_eq!(verbs, ["adopt-alignment", "run-bestfit", "set-datum"]);
}

/// AC-3: in bash, `fid demo set-offset --offset 3` offers the declared length units.
#[cfg(target_os = "linux")]
#[test]
fn ac3_bash_offers_the_length_units() {
    let all = scripts(&tree_of("fixtures/manifest/cli-args.json")).unwrap();
    let got = bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--offset", "3"]);
    assert_eq!(got, ["3cm", "3ft", "3in", "3m", "3mm", "3nm", "3thou", "3um"]);
    let got = bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--offset", "-2.5e1m"]);
    assert_eq!(got, ["-2.5e1m", "-2.5e1mm"]);
    assert!(bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--offset", ""]).is_empty());
    assert!(bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--load", "3"]).is_empty());
    // `--offset=3`: bash splits at `=`; the value is still completed, and nothing after a free one.
    let got = bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--offset", "=", "3"]);
    assert_eq!(got.len(), 8);
    assert!(bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--note", "=", ""]).is_empty());
    assert!(
        bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--project", "root", ":", ""]).is_empty()
    );
    assert_eq!(bash_complete(script(&all, BASH_FILE), &["fid", "demo", "set-offset", "--params", ""]), ["-"]);
}

/// A parameter whose schema lists its texts completes to those that no shell has to quote.
#[cfg(target_os = "linux")]
#[test]
fn bash_offers_the_listed_texts() {
    let mut tree = tree_of("fixtures/manifest/cli-args.json");
    let mode = ["fid", "demo", "set-offset", "--mode", ""];
    assert_eq!(bash_complete(script(&scripts(&tree).unwrap(), BASH_FILE), &mode), ["fast", "exact"]);
    let command = &mut tree.domains.get_mut("demo").unwrap()[0];
    let param = command.majors[0].params.iter_mut().find(|p| p.name == "mode").unwrap();
    param.choices = ["fast", "$(x)", "a b", ".b", ""].map(String::from).to_vec();
    assert_eq!(bash_complete(script(&scripts(&tree).unwrap(), BASH_FILE), &mode), ["fast"]);
}

/// The budget of the Design: with 5,000 commands, bash answers within 100 ms. The best of ten counts, because
/// the machine may be doing other work.
#[cfg(target_os = "linux")]
#[test]
fn bash_answers_within_the_budget() {
    let mut tree = tree_of("fixtures/manifest/cli-args.json");
    let one = tree.find("demo", "set-offset").unwrap().clone();
    for domain in 0..50 {
        let name = format!("d{domain:02}");
        let commands = (0..100).map(|n| {
            let mut command = one.clone();
            command.path = vec!["fid".to_string(), name.clone(), format!("set-offset-{n:02}")];
            command
        });
        tree.domains.insert(name.clone(), commands.collect());
    }
    let mut script = script(&scripts(&tree).unwrap(), BASH_FILE).replace("_fid() {", "_slow() {");
    // What `bash_complete` calls: the function ten times, and then the best time in microseconds.
    script.push_str(
        "_fid() {\n    local best=9999999 i t\n    for i in 1 2 3 4 5 6 7 8 9 10; do\n        \
         t=${EPOCHREALTIME/[.,]/}; _slow; t=$(( ${EPOCHREALTIME/[.,]/} - t ))\n        \
         (( t < best )) && best=$t\n    done\n    COMPREPLY=($best \"${COMPREPLY[@]}\")\n}\n",
    );
    for (words, offered) in [
        (&["fid", "d49", "set-offset-99", "--offset", "3"][..], "3mm"),
        (&["fid", "d49", "set-offset-99", "--"], "--offset"),
        (&["fid", "d49", "set-offset-9"], "set-offset-99"),
        (&["fid", "d4"], "d49"),
    ] {
        let found = bash_complete(&script, words);
        assert!(found.iter().any(|w| w == offered), "{words:?}: {found:?}");
        let micros: u64 = found[0].parse().unwrap();
        println!("{words:?}: {micros} us");
        assert!(micros < 100_000, "{words:?} took {micros} us");
    }
}

/// AC-2 and AC-3 in Windows PowerShell, through its own `TabExpansion2`.
#[cfg(windows)]
#[test]
fn powershell_completes_domains_and_units() {
    use std::process::Command;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fid-comp-ps");
    fs::create_dir_all(&dir).unwrap();
    let run = |manifest: &str, line: &str| -> Vec<String> {
        let all = scripts(&tree_of(manifest)).unwrap();
        let file = dir.join(POWERSHELL_FILE);
        fs::write(&file, script(&all, POWERSHELL_FILE)).unwrap();
        let cmd = format!(
            ". '{}'; $r = TabExpansion2 -inputScript '{line}' -cursorColumn {}; \
             $r.CompletionMatches | ForEach-Object {{ $_.CompletionText }}",
            file.display(),
            line.len()
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &cmd])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    };
    assert_eq!(run("fixtures/manifest/min-classes.json", "fid al"), ["align"]);
    assert_eq!(
        run("fixtures/manifest/cli-args.json", "fid demo set-offset --offset 3"),
        ["3cm", "3ft", "3in", "3m", "3mm", "3nm", "3thou", "3um"]
    );
}
