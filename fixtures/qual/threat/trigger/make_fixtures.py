#!/usr/bin/env python3
"""Fixtures of spec node QUAL.THREAT.TRIGGER: manifests, changed files, events and issues.

Each case states by hand what the check prints and its exit code. `--check` compares the files with
what this script makes. Everything is synthetic. Standard library only.
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ISSUES = "https://github.com/metrologymaven/metrologymaven/issues/"
ASK = "threat trigger: change security/threat/register.toml, or link an open issue with the label threat-model\n"


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def definition(name, major, side_effect):
    closed = {"type": "object", "additionalProperties": False, "properties": {}}
    return {
        "id": name,
        "major": major,
        "title": f"Demo {name}",
        "description": "Demo command for the fixtures of the threat trigger.",
        "params_schema": closed,
        "result_schema": closed,
        "side_effect": side_effect,
        "mcp_projection": {"W3": "request_only", "X1": "request_only"}.get(
            side_effect, "never" if side_effect in ("M1", "S1", "A0") else "exposed"
        ),
        "determinism": "D0",
        "idempotency": "natural",
        "fs_effect": "none",
        "undo": "head_move",
        "preconditions": [],
        "effects": [],
        "algorithms": [],
        "exposure": ["cli"],
        "lifecycle": {"state": "active", "since": "2026-01-01"},
        "human_only": False,
        "network": "none",
        "web": "available",
        "cli_bare": False,
    }


def manifest(*commands):
    entries = []
    for command in sorted(commands):
        d = definition(*command)
        entries.append({**d, "definition_digest": "sha256:" + hashlib.sha256(canon(d).encode()).hexdigest()})
    return {"format": 1, "quantity_catalogue_digest": "sha256:" + "ab" * 32, "commands": entries}


BASE = [("demo.show", 1, "R0"), ("demo.send", 1, "X1"), ("demo.edit", 1, "W2"), ("demo.push", 1, "X1")]
LISTENERS = 'schema = "qual-listeners/1"\n\n[[listener]]\ncrate = "fid-listed"\nwhy = "Synthetic."\n'
APIS = "# Names of functions that open a listening socket.\nTcpListener::bind\n\nUdpSocket::bind\n"
CALL = "pub fn open() {\n    let _ = std::net::TcpListener::bind(\"127.0.0.1:0\");\n}\n"
NO_CALL = "// TcpListener::bind is not used here.\npub fn open() {}\n"


def case(commands, changed, want, body="No link.", issues=(), files=None):
    """The files of one case. `want`: exit code and output."""
    out = {
        "base-manifest.json": canon(manifest(*BASE)),
        "head-manifest.json": canon(manifest(*commands)),
        "changed.txt": "".join(f"{c}\n" for c in changed),
        "event.json": canon({"action": "opened", "pull_request": {"body": body, "number": 9}}),
        "issues.json": canon(
            [{"number": n, "state": s, "title": "Demo", "labels": [{"name": x} for x in labels]} for n, s, labels in issues]
        ),
        "expected.json": canon({"exit": want[0], "printed": want[1]}),
        "tree/security/listeners.toml": LISTENERS,
        "tree/security/listener-apis.txt": APIS,
    }
    out.update({f"tree/{name}": text for name, text in (files or {}).items()})
    return out


def cases():
    new = BASE + [("demo.upload", 1, "X1")]
    upload = "command demo.upload@1: new, class X1\n"
    source = ["crates/fid-demo/src/lib.rs"]
    answered = (0, upload + "threat trigger: ok, 1 to answer\n")
    quiet = (0, "threat trigger: ok, 0 to answer\n")
    files = {
        "crates/fid-demo/src/lib.rs": CALL,
        "crates/fid-demo/src/quiet.rs": NO_CALL,
        "crates/fid-demo/tests/open.rs": CALL,
        "crates/fid-listed/src/lib.rs": CALL,
        # Another crate, although its name starts like that of the listed one.
        "crates/fid-listed-more/src/lib.rs": CALL,
        "vendor/fid-dep/src/lib.rs": CALL,
    }
    listener = (
        "listener fid-demo: crates/fid-demo/src/lib.rs calls TcpListener::bind\n"
        "listener fid-dep: vendor/fid-dep/src/lib.rs calls TcpListener::bind\n"
        "listener fid-listed-more: crates/fid-listed-more/src/lib.rs calls TcpListener::bind\n"
    )
    labels = [(41, "open", ["bug"]), (42, "open", ["bug", "Threat-Model"]), (44, "closed", ["threat-model"])]
    hidden = "<!-- #42 -->\n> #42\n\n```\n#42\n```\nSee `#42`."
    plain = {"crates/fid-demo/src/lib.rs": NO_CALL}
    return {
        # The last file is not the register of this repository.
        "new-x1": case(new, source + ["other/security/threat/register.toml"], (1, upload + ASK), files=plain),
        "new-x1-register": case(new, source + ["security/threat/register.toml"], answered, files=plain),
        "new-x1-issue": case(new, source, answered, f"Answers {ISSUES}42.", labels, files=plain),
        # 41 has another label, and 43 is not among the issues.
        "new-x1-other-issue": case(new, source, (1, upload + ASK), "See #41 and #43.", labels, files=plain),
        "new-x1-closed-issue": case(new, source, (1, upload + ASK), "See #44.", labels, files=plain),
        "new-x1-hidden-issue": case(new, source, (1, upload + ASK), hidden, labels, files=plain),
        "new-classes": case(
            # A new major, and commands with another class. One that goes down to R0 asks nothing.
            [("demo.show", 1, "A0"), ("demo.send", 1, "R0"), ("demo.send", 2, "S1"), ("demo.edit", 1, "W3"), ("demo.move", 1, "M1"), ("demo.push", 1, "W3")],
            source,
            (
                1,
                "command demo.edit@1: class W3, was W2\ncommand demo.move@1: new, class M1\n"
                "command demo.push@1: class W3, was X1\ncommand demo.send@2: new, class S1\n"
                "command demo.show@1: class A0, was R0\n" + ASK,
            ),
            files=plain,
        ),
        "listener": case(BASE, sorted(files) + ["crates/fid-gone/src/lib.rs"], (1, listener + ASK), files=files),
        "lists": case(
            BASE,
            [
                "security/listeners.toml",
                "security/listener-apis.txt",
                "security/threat/boundaries.toml",
                "crates/fid-xtask/src/qual/threat/trigger.rs",
            ],
            (
                1,
                "listener security/listener-apis.txt changes\nlistener security/listeners.toml changes\n"
                "boundary security/threat/boundaries.toml changes\n"
                "check crates/fid-xtask/src/qual/threat/trigger.rs changes\n" + ASK,
            ),
        ),
        "w2-only": case(BASE + [("demo.group", 1, "W2")], source, quiet, files=plain),
    }


def files():
    return {f"{name}/{file}": text for name, made in cases().items() for file, text in made.items()}


def main():
    made = files()
    if "--check" in sys.argv[1:]:
        there = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file()} - {Path(__file__).name}
        wrong = sorted(there ^ set(made))
        wrong += [n for n, t in made.items() if n in there and (HERE / n).read_bytes() != t.encode()]
        print("\n".join(f"differs: {n}" for n in wrong) or "ok")
        return 1 if wrong else 0
    for name, text in made.items():
        path = HERE / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
