#!/usr/bin/env python3
"""Fixtures of AUTO.MCP.SKILLS: `fixtures/manifest/guides.json` and the golden Skill.

The golden file is written here from the rules of the leaf, not by the Rust emitter. Stdlib only.
`--check` fails if a committed file differs. Project-authored, CC-BY-4.0.
"""

import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def canon(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def command(name, side_effect, projection, title):
    d = {
        "algorithms": [], "description": f"Fixture: {title}.", "determinism": "D0", "effects": [],
        "exposure": ["cli", "mcp", "python"], "fs_effect": "none", "human_only": False, "id": name,
        "idempotency": "natural", "lifecycle": {"state": "active"}, "major": 1, "mcp_projection": projection,
        "params_schema": {"properties": {}, "type": "object"}, "preconditions": [],
        "result_schema": {"type": "object"}, "side_effect": side_effect, "title": title,
        "undo": "not_undoable", "web": "available",
    }
    return {**d, "definition_digest": sha(canon(d))}


COMMANDS = [
    command("demo.fit_scan", "R1", "exposed", "Fit the scan to the CAD model"),
    command("demo.load_scan", "W2", "exposed", "Load a scan"),
    command("demo.move_axis", "M1", "never", "Move an axis"),
    command("demo.release_plan", "W3", "request_only", "Release a plan"),
    command("request.file_request", "W1", "exposed", "Leave a request"),
]
STEPS = [
    ("demo.load_scan@1", "Bring the scan into the project.", "Call"),
    ("demo.fit_scan@1", "Find the placement that fits it to the nominal model best.", "Call"),
    ("demo.release_plan@1", "Have the plan released once the fit is good.", "Call"),
    ("request.file_request@1", "Or leave the release for somebody else to decide.", "Leave a request with"),
]
SUMMARY = 'Align a "raw" scan to its CAD model, then release the plan.'
MANIFEST = canon({
    "commands": COMMANDS,
    "format": 1,
    "quantity_catalogue_digest": "sha256:" + "ab" * 32,
    "task_guides": [{
        "id": "demo.align_scan", "profile": "core", "summary": SUMMARY, "title": "Align a scan to CAD",
        "steps": [{"command": c, "purpose": p} for c, p, _ in STEPS],
    }],
})


def golden():
    digest = sha(MANIFEST)
    lines = [
        "---",
        "# generated, do not edit; HEADER",
        "name: demo-align-scan",
        "description: " + json.dumps(SUMMARY),
        "manifest_digest: " + digest,
        "---",
        "# Align a scan to CAD",
        "",
        SUMMARY,
        "",
        "## Steps",
        "",
        "These are tools of the server profile `core`. Look up their parameters with `tools_describe_tool`, "
        "and enable a tool that is not listed with `tools_enable_tools`.",
        "",
    ]
    for i, (c, purpose, how) in enumerate(STEPS, 1):
        lines.append(f"{i}. {how} `{c.replace('.', '_').removesuffix('@1')}`: {purpose}")
    lines += [
        "",
        "A request does nothing by itself: somebody decides on it. Do not repeat it, and do not act as if it had "
        "been approved.",
    ]
    return ("\n".join(lines) + "\n")


def header():
    # The header of AUTO.SURF.GEN, as comments of the front matter.
    return HEADER.format(digest=sha(MANIFEST))


HEADER = (
    "# generated, do not edit\n"
    "# manifest {digest}\n"
    "# generator fid-surface-gen 1\n"
)


def main():
    text = golden().replace("# generated, do not edit; HEADER\n", header())
    files = {
        ROOT / "fixtures/manifest/guides.json": MANIFEST,
        ROOT / "fixtures/mcp/skills/demo-align-scan/SKILL.md": text.encode(),
    }
    bad = 0
    for path, data in files.items():
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != data:
                print(f"stale: {path.relative_to(ROOT)}")
                bad += 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
