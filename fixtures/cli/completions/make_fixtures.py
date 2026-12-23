#!/usr/bin/env python3
"""Independent stdlib-Python fixture generator for AUTO.CLI.COMP.

Reads the golden CLI tree `fixtures/cli/min-classes.tree.json` (never runs Rust) and writes the
four completion scripts the `completions` surface must hold for it, without the generated
header (the surface fixtures of `fixtures/surfaces/make_fixtures.py` add it):

- `fixtures/cli/completions/min-classes/fid.bash`
- `fixtures/cli/completions/min-classes/_fid`
- `fixtures/cli/completions/min-classes/fid.fish`
- `fixtures/cli/completions/min-classes/fid.ps1`

The unit table is written out here from the spec, not read from the Rust code.

Usage:
  python3 fixtures/cli/completions/make_fixtures.py          # write fixtures
  python3 fixtures/cli/completions/make_fixtures.py --check  # fail if any committed fixture differs
Licence: CC-BY-4.0.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
TREE = ROOT / "fixtures" / "cli" / "min-classes.tree.json"
OUT = HERE / "min-classes"

RESERVED = ["--json", "--dry-run", "--major", "--help", "--params", "--project", "--app", "--confirm-human", "--damaged", "--version", "--si", "--show-ids"]
HOSTS = ["ctrl", "mcp"]
HELP_WORDS = ["--help", "--version", "help"]
UNITS = {
    "angle": ["arcmin", "arcsec", "deg", "gon", "rad"],
    "dimensionless": ["1"],
    "length": ["cm", "ft", "in", "m", "mm", "nm", "thou", "um"],
    "time": ["h", "min", "ms", "s"],
}
NUMBER_RE = r"^([+-]?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?)"
FISH_RE = r"^[+-]?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?"
PLAIN = re.compile(r"[A-Za-z0-9._+-]+")


def plain(w: str) -> str:
    if not PLAIN.fullmatch(w) or w[0] in "+.":
        raise SystemExit(f"word {w!r} would need quoting")
    return w


def value_of(p: dict):
    src = p["items"] if p["items"] is not None else p
    units = [u for u in UNITS.get(src.get("quantity_kind") or "", []) if u != "1"]
    if units:
        return ("units", units)
    if p["path_like"]:
        return ("files", None)
    if [t for t in src["accepts"] if t != "null"] == ["boolean"]:
        return ("words", ["false", "true"])
    choices = [c for c in p.get("choices", []) if PLAIN.fullmatch(c) and c[0] not in "+."]
    if choices:
        return ("words", choices)
    return ("free", None)


def model(tree: dict):
    cmds = []
    for dom_cmds in tree["domains"].values():
        for c in dom_cmds:
            majors = [m for m in c["majors"] if m["lifecycle"] not in ("hidden", "removed")]
            if not majors:
                continue
            dom, verb = plain(c["path"][1]), plain(c["path"][2])
            flags = set(RESERVED)
            values = {}
            for m in majors:
                for p in m["params"]:
                    flag = "--" + p["name"].replace("_", "-")
                    if flag in RESERVED:
                        continue
                    flags.add(plain(flag))
                    values[flag] = value_of(p)
            values["--major"] = ("words", [str(m["major"]) for m in majors])
            values["--params"] = ("words", ["-"])
            values["--project"] = ("files", None)
            for kind, words in values.values():
                for w in words or []:
                    plain(w)
            cmds.append({"dom": dom, "verb": verb, "flags": sorted(flags), "values": dict(sorted(values.items()))})
    cmds.sort(key=lambda c: (c["dom"], c["verb"]))
    verbs = {}
    for c in cmds:
        verbs.setdefault(c["dom"], []).append(c["verb"])
    firsts = sorted(set(verbs) | set(HOSTS) | set(HELP_WORDS))
    return firsts, dict(sorted(verbs.items())), cmds


def key(c) -> str:
    return f"{c['dom']} {c['verb']}"


def groups(c):
    one = [(f, v) for f, v in c["values"].items() if v[0] in ("units", "words")]
    files = [f for f, v in c["values"].items() if v[0] == "files"]
    free = [f for f, v in c["values"].items() if v[0] == "free"]
    return one, files, free


def alts(k: str, flags, sep: str) -> str:
    return sep.join(f"'{k} {f}'" for f in flags)


def bash(firsts, verbs, cmds) -> str:
    L = []
    L.append("# Completion of `fid` for bash. Load it with: source fid.bash")
    L.append("")
    L.append("_fid_quantity() {")
    L.append(f"    local re='{NUMBER_RE}' num u")
    L.append("    [[ $cur =~ $re ]] || return 0")
    L.append("    num=${BASH_REMATCH[1]}")
    L.append('    for u in "$@"; do')
    L.append('        if [[ $num$u == "$cur"* ]]; then COMPREPLY+=("$num$u"); fi')
    L.append("    done")
    L.append("}")
    L.append("")
    L.append("_fid_files() {")
    L.append("    compopt -o filenames 2>/dev/null")
    L.append("    local IFS=$'\\n'")
    L.append('    COMPREPLY=($(compgen -f -- "$cur"))')
    L.append("}")
    L.append("")
    L.append("_fid() {")
    L.append("    local cur=${COMP_WORDS[COMP_CWORD]} prev=")
    L.append("    COMPREPLY=()")
    L.append("    if (( COMP_CWORD > 0 )); then prev=${COMP_WORDS[COMP_CWORD-1]}; fi")
    L.append("    # bash splits `--flag=value` and `root:path` at `=` and `:` (COMP_WORDBREAKS).")
    L.append("    local eq=")
    L.append('    if [[ $prev == "=" ]] && (( COMP_CWORD > 3 )); then prev=${COMP_WORDS[COMP_CWORD-2]}; eq=1; fi')
    L.append('    if [[ $prev == ":" ]]; then return 0; fi')
    L.append("    if (( COMP_CWORD == 1 )); then")
    L.append(f"        COMPREPLY=($(compgen -W '{' '.join(firsts)}' -- \"$cur\"))")
    L.append("        return 0")
    L.append("    fi")
    L.append("    if (( COMP_CWORD == 2 )); then")
    L.append("        case ${COMP_WORDS[1]} in")
    for d, vs in verbs.items():
        L.append(f"            {d}) COMPREPLY=($(compgen -W '{' '.join(vs)}' -- \"$cur\")) ;;")
    L.append("        esac")
    L.append("        return 0")
    L.append("    fi")
    L.append('    case "${COMP_WORDS[1]} ${COMP_WORDS[2]} $prev" in')
    for c in cmds:
        k = key(c)
        one, files, free = groups(c)
        for f, (kind, words) in one:
            if kind == "units":
                L.append(f"        '{k} {f}') _fid_quantity {' '.join(words)}; return 0 ;;")
            else:
                L.append(f"        '{k} {f}') COMPREPLY=($(compgen -W '{' '.join(words)}' -- \"$cur\")); return 0 ;;")
        if files:
            L.append(f"        {alts(k, files, '|')}) _fid_files; return 0 ;;")
        if free:
            L.append(f"        {alts(k, free, '|')}) return 0 ;;")
    L.append("    esac")
    L.append("    if [[ -n $eq ]]; then return 0; fi")
    L.append('    case "${COMP_WORDS[1]} ${COMP_WORDS[2]}" in')
    for c in cmds:
        L.append(f"        '{key(c)}') COMPREPLY=($(compgen -W '{' '.join(c['flags'])}' -- \"$cur\")) ;;")
    L.append("    esac")
    L.append("    return 0")
    L.append("}")
    L.append("")
    L.append("complete -F _fid fid")
    return "\n".join(L) + "\n"


def zsh(firsts, verbs, cmds) -> str:
    L = []
    L.append("# Completion of `fid` for zsh. Load it after compinit with: source _fid")
    L.append("")
    L.append("_fid_quantity() {")
    L.append(f"    local re='{NUMBER_RE}' num u")
    L.append("    local -a c")
    L.append("    [[ $PREFIX =~ $re ]] || return 0")
    L.append("    num=$match[1]")
    L.append('    for u in "$@"; do c+=("$num$u"); done')
    L.append("    compadd -- $c")
    L.append("}")
    L.append("")
    L.append("_fid() {")
    L.append("    emulate -L zsh")
    L.append("    local prev=$words[CURRENT-1]")
    L.append("    if (( CURRENT == 2 )); then")
    L.append(f"        compadd -- {' '.join(firsts)}")
    L.append("        return")
    L.append("    fi")
    L.append("    if (( CURRENT == 3 )); then")
    L.append("        case $words[2] in")
    for d, vs in verbs.items():
        L.append(f"            ({d}) compadd -- {' '.join(vs)} ;;")
    L.append("        esac")
    L.append("        return")
    L.append("    fi")
    L.append('    case "$words[2] $words[3] $prev" in')
    for c in cmds:
        k = key(c)
        one, files, free = groups(c)
        for f, (kind, words) in one:
            if kind == "units":
                L.append(f"        ('{k} {f}') _fid_quantity {' '.join(words)}; return ;;")
            else:
                L.append(f"        ('{k} {f}') compadd -- {' '.join(words)}; return ;;")
        if files:
            L.append(f"        ({alts(k, files, '|')}) _files; return ;;")
        if free:
            L.append(f"        ({alts(k, free, '|')}) return ;;")
    L.append("    esac")
    L.append('    case "$words[2] $words[3]" in')
    for c in cmds:
        L.append(f"        ('{key(c)}') compadd -- {' '.join(c['flags'])} ;;")
    L.append("    esac")
    L.append("}")
    L.append("")
    L.append("compdef _fid fid")
    return "\n".join(L) + "\n"


def fish(firsts, verbs, cmds) -> str:
    L = []
    L.append("# Completion of `fid` for fish. Load it with: source fid.fish")
    L.append("")
    L.append("function __fid_at")
    L.append("    set -l t (commandline -opc)")
    L.append("    test (count $t) -eq $argv[1]; or return 1")
    L.append('    test (count $argv) -lt 2; or test "$t[2]" = "$argv[2]"')
    L.append("end")
    L.append("")
    L.append("function __fid_cmd")
    L.append("    set -l t (commandline -opc)")
    L.append('    test (count $t) -ge 3; and test "$t[2] $t[3]" = "$argv[1]"')
    L.append("end")
    L.append("")
    L.append("function __fid_quantity")
    L.append(f"    set -l num (string match -r -- '{FISH_RE}' (commandline -ct)); or return 0")
    L.append("    for u in $argv")
    L.append("        echo $num$u")
    L.append("    end")
    L.append("end")
    L.append("")
    L.append("complete -c fid -f")
    L.append(f"complete -c fid -n '__fid_at 1' -a '{' '.join(firsts)}'")
    for d, vs in verbs.items():
        L.append(f"complete -c fid -n '__fid_at 2 {d}' -a '{' '.join(vs)}'")
    for c in cmds:
        cond = f"-n '__fid_cmd \"{key(c)}\"'"
        for f in c["flags"]:
            v = c["values"].get(f)
            if v is None:
                tail = ""
            elif v[0] == "units":
                tail = f" -x -a '(__fid_quantity {' '.join(v[1])})'"
            elif v[0] == "words":
                tail = f" -x -a '{' '.join(v[1])}'"
            elif v[0] == "files":
                tail = " -r -F"
            else:
                tail = " -x"
            L.append(f"complete -c fid {cond} -l {f.lstrip('-')}{tail}")
    return "\n".join(L) + "\n"


def ps_list(words) -> str:
    return "@(" + ", ".join(f"'{w}'" for w in words) + ")"


def powershell(firsts, verbs, cmds) -> str:
    L = []
    L.append("# Completion of `fid` for PowerShell. Load it with: . ./fid.ps1")
    L.append("")
    L.append("Register-ArgumentCompleter -Native -CommandName fid, fid.exe -ScriptBlock {")
    L.append("    param($wordToComplete, $commandAst, $cursorPosition)")
    L.append(
        "    $before = @($commandAst.CommandElements | Where-Object { $_.Extent.EndOffset -lt $cursorPosition }"
        " | ForEach-Object { $_.Extent.Text })"
    )
    L.append("    $n = $before.Count")
    L.append("    $candidates = @()")
    L.append("    if ($n -eq 1) {")
    L.append(f"        $candidates = {ps_list(firsts)}")
    L.append("    } elseif ($n -eq 2) {")
    L.append("        switch -CaseSensitive ($before[1]) {")
    for d, vs in verbs.items():
        L.append(f"            '{d}' {{ $candidates = {ps_list(vs)} }}")
    L.append("        }")
    L.append("    } elseif ($n -ge 3) {")
    L.append("        $cmd = $before[1] + ' ' + $before[2]")
    L.append("        $units = $null")
    L.append("        $values = $null")
    L.append("        switch -CaseSensitive ($cmd + ' ' + $before[$n - 1]) {")
    for c in cmds:
        k = key(c)
        one, files, free = groups(c)
        for f, (kind, words) in one:
            var = "units" if kind == "units" else "values"
            L.append(f"            '{k} {f}' {{ ${var} = {ps_list(words)} }}")
        for f in files + free:
            L.append(f"            '{k} {f}' {{ return }}")
    L.append("        }")
    L.append("        if ($units) {")
    L.append(f"            if ($wordToComplete -cmatch '{NUMBER_RE}') {{")
    L.append("                $num = $Matches[1]")
    L.append("                $candidates = @($units | ForEach-Object { $num + $_ })")
    L.append("            }")
    L.append("        } elseif ($values) {")
    L.append("            $candidates = $values")
    L.append("        } else {")
    L.append("            switch -CaseSensitive ($cmd) {")
    for c in cmds:
        L.append(f"                '{key(c)}' {{ $candidates = {ps_list(c['flags'])} }}")
    L.append("            }")
    L.append("        }")
    L.append("    }")
    L.append(
        "    $candidates | Where-Object { $_.StartsWith($wordToComplete, [System.StringComparison]::Ordinal) }"
        " | ForEach-Object {"
    )
    L.append("        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)")
    L.append("    }")
    L.append("}")
    return "\n".join(L) + "\n"


def build() -> dict[Path, bytes]:
    tree = json.loads(TREE.read_text(encoding="utf-8"))
    m = model(tree)
    return {
        OUT / "fid.bash": bash(*m).encode("utf-8"),
        OUT / "_fid": zsh(*m).encode("utf-8"),
        OUT / "fid.fish": fish(*m).encode("utf-8"),
        OUT / "fid.ps1": powershell(*m).encode("utf-8"),
    }


def main() -> int:
    files = build()
    if "--check" in sys.argv[1:]:
        stale = [str(p.relative_to(ROOT)) for p, b in sorted(files.items()) if not p.is_file() or p.read_bytes() != b]
        if stale:
            print(f"FAIL: stale completion fixtures: {', '.join(stale)}")
            return 1
        print(f"cli/completions: {len(files)} files up to date")
        return 0
    for p, b in sorted(files.items()):
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b)
    print(f"cli/completions: wrote {len(files)} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
