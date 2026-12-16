#!/usr/bin/env python3
"""Fixtures of spec node QUAL.THREAT.REG: registers, a small spec tree and a feed of advisories.

The expected summary and threat model are made here and not by the Rust code. `--check` compares the
files with what this script makes. Everything is synthetic. Standard library only.
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
AREAS = [
    ("mcp", "MCP servers and tools"),
    ("control_channel", "Control channel"),
    ("plugins_wasm", "Plugins and WASM components"),
    ("driver_hosts", "Driver hosts"),
    ("file_cad_import", "File and CAD import"),
    ("motion_approval", "Motion and its approval"),
    ("signing_keys", "Signing keys"),
    ("build_supply_chain", "Build and supply chain"),
    ("journal_admin_tamper", "Journal and local administrators"),
    ("export_controlled_data", "Export-controlled data"),
]
ISSUES = "https://github.com/metrologymaven/metrologymaven/issues/"
PREAMBLE = "# Threat model\n\nSynthetic text before the register.\n\n"


def spec_tree():
    """20 nodes with two requirements each, and one that only a code block has."""
    files = {}
    for n in range(20):
        node = ["SYN", f"SYN.N{n:02}", f"SYN.N{n:02}.SUB"][n % 3]
        node = node if node != "SYN" else f"SYN{n:02}"
        text = f"# {node}\n\n- **REQ-{node}-001** The system shall do one thing.\n"
        text += f"- **REQ-{node}-002** If it cannot, then the system shall say so.\n"
        if n == 0:
            text += "\n```markdown\n- **REQ-SYN00-003** Only an example.\n```\n"
            text += "\n  ```\n- **REQ-SYN00-005** Another one.\n  ```\n\nSee **REQ-SYN00-004**.\n"
        files["spec/" + node.replace(".", "/") + "/NODE.md"] = text
    return files


NODES = sorted(
    line.split("**")[1][4:-4]
    for text in spec_tree().values()
    for line in text.splitlines()
    if line.startswith("- **") and line.split("**")[1].endswith("-001")
)


def threats():
    out = []
    for n, (area, _) in enumerate(AREAS):
        node, other = NODES[2 * n], NODES[2 * n + 1]
        controls = [(f"Control {n}a.", node, [f"REQ-{node}-001", f"REQ-{node}-002"])]
        if n % 2:
            controls.append((f"Control {n}b.", other, [f"REQ-{other}-001"]))
        one = {
            "id": f"TM-{10 - n:03}",  # not in order
            "area": area,
            "boundary": f"Outside {n} to inside {n}",
            "vector": f"Somebody does thing {n}.",
            "residual": ["low", "medium", "low", "high"][n % 4],
            "owner": f"team {n}",
            "controls": controls,
        }
        if one["residual"] == "high":
            one["issue"] = f"{ISSUES}{100 + n}"
        out.append(one)
    out[4]["advisory"] = "FID-2027-0001"
    return out


def toml(list_):
    lines = ['schema = "qual-threat-register/1"']
    for t in list_:
        lines += ["", "[[threat]]"]
        for key, value in t.items():
            if key != "controls":
                lines.append(f"{key} = {json.dumps(value)}")
        for text, node, reqs in t["controls"]:
            lines += ["", "[[threat.controls]]", f"text = {json.dumps(text)}", f"node = {json.dumps(node)}"]
            lines.append(f"requirements = {json.dumps(reqs)}")
    return "\n".join(lines) + "\n"


def summary(register, list_):
    count = {level: sum(t["residual"] == level for t in list_) for level in ("low", "medium", "high")}
    doc = {
        "schema": "qual-threat-summary/1",
        "register_sha256": "sha256:" + hashlib.sha256(register.encode()).hexdigest(),
        "counts": count,
        "high_ids": sorted(t["id"] for t in list_ if t["residual"] == "high"),
    }
    return json.dumps(doc, sort_keys=True, separators=(",", ":"))


def model(list_):
    names = dict(AREAS)
    list_ = sorted(list_, key=lambda t: t["id"])
    out = PREAMBLE.rstrip("\n") + "\n\n## Register\n\n| ID | Area | Residual risk |\n|---|---|---|\n"
    out += "".join(f"| {t['id']} | {names[t['area']]} | {t['residual']} |\n" for t in list_)
    for t in list_:
        out += f"\n### {t['id']}: {names[t['area']]}\n\n"
        if t.get("embargoed"):
            out += f"- **Residual risk:** {t['residual']}\n- Details follow when a fix is published.\n"
            continue
        out += f"- **Boundary:** {t['boundary']}\n- **Threat:** {t['vector']}\n- **Controls:**\n"
        for text, _, reqs in t["controls"]:
            out += f"  - {text} ({', '.join(f'`{r}`' for r in reqs)})\n"
        out += f"- **Residual risk:** {t['residual']}\n- **Owner:** {t['owner']}\n"
        if "issue" in t:
            out += f"- **Issue:** <{t['issue']}>\n"
        if "advisory" in t:
            out += f"- **Advisory:** {t['advisory']}\n"
    return out


def files():
    out = {f"ok/{path}": text for path, text in spec_tree().items()}
    out["ok/feed.json"] = json.dumps(
        {"schema": "qual-advisory-feed/1", "advisories": [{"id": "FID-2027-0001"}, {"id": "FID-2027-0002"}]}, indent=1
    ) + "\n"
    out["ok/preamble.md"] = PREAMBLE
    ok = threats()
    register = toml(ok)
    out["ok/register.toml"] = register
    out["ok/expected-summary.json"] = summary(register, ok)
    out["ok/expected-model.md"] = model(ok)

    out["missing-area/register.toml"] = toml([t for t in threats() if t["area"] != "driver_hosts"])
    bad = threats()
    bad[2]["controls"][0] = ("Control 2a.", "CORE.BUS", ["REQ-CORE.BUS-999"])
    # A requirement that stands only in a code block of the spec is none.
    bad[5]["controls"][0] = ("Control 5a.", "SYN00", ["REQ-SYN00-001", "REQ-SYN00-003", "REQ-SYN00-005"])
    out["bad-req/register.toml"] = toml(bad)
    high = threats()
    del high[3]["issue"]
    out["high-no-issue/register.toml"] = toml(high)
    leak = threats()
    leak[6]["advisory"] = "FID-2027-0003"
    leak[6]["embargoed"] = False
    out["leak/register.toml"] = toml(leak)
    leak[6]["embargoed"] = True
    leak[6]["issue"] = f"{ISSUES}106"  # hidden like the rest
    out["embargoed/register.toml"] = toml(leak)
    out["embargoed/expected-model.md"] = model(leak)
    return out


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
