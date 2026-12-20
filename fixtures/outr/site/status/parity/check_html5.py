"""Round-trip every embedded report through HTML5 tree construction.

Run after cargo build --locked -p fid-outreach. Requires html5lib 1.1.
Pass a path to a different fid-outreach binary as the first argument if needed.
"""

import subprocess
import sys
import tempfile
from pathlib import Path

import html5lib

HERE = Path(__file__).resolve().parent
BINARY = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE.parents[4] / "target/debug/fid-outreach"
FIXTURE = HERE / "two-releases"


def verify(output):
    for release in sorted((FIXTURE / "inputs").iterdir()):
        folder = output / "status" / release.name
        page = html5lib.parse(
            (folder / "index.html").read_text(encoding="utf-8"),
            namespaceHTMLElements=False,
        )
        reports = {p.name: p.read_bytes() for p in release.glob("*.md")}
        for pre in page.findall('.//pre[@class="report"]'):
            name = pre.attrib["data-file"]
            data = reports.pop(name)
            if data != "".join(pre.itertext()).encode() or data != (folder / name).read_bytes():
                raise ValueError(f"{release.name}/{name} differs after HTML5 extraction")
            print(f"{release.name}/{name} matches")
        if reports:
            raise ValueError(f"Missing reports for {release.name}: {sorted(reports)}")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        out = Path(temp) / "site"
        subprocess.run(
            [BINARY, "site", "build", "--site", FIXTURE, "--out", out,
             "--revision", "abc123", "--revision-date", "2026-11-17"],
            check=True,
        )
        verify(out)
