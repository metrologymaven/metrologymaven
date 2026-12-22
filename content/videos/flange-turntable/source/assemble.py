#!/usr/bin/env python3
"""Puts the exported frames' manifest, the encoded file and the journal into a package.

    python3 assemble.py PACKAGE EXPORT_DIR ENCODED_DIR COMMANDS_LOG PART_DIR POSTER_FRAME

EXPORT_DIR is what `fid capture export-media` wrote, ENCODED_DIR what `tools/video-encode encode` made of
it. Files are copied, never changed. Writes the edit list, about.json and the journal digest.
"""
import hashlib
import json
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[3] / "site"))
import videos  # noqa: E402  the page shows exactly what this module reads out of the manifest


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def one(folder, pattern):
    hits = sorted(folder.glob(pattern))
    if len(hits) != 1:
        sys.exit(f"{pattern}: {len(hits)} files, expected 1")
    return hits[0]


def main(package, export, encoded, log, parts, poster):
    root, export, encoded, parts = Path(package), Path(export), Path(encoded), Path(parts)
    animation, journal = one(export, "*.animation.json"), one(export, "journal-*.jsonl")
    for name in ["segments", "journal", "viewtrack"]:
        shutil.rmtree(root / name, ignore_errors=True)
    for name in ["journal", "viewtrack", "source"]:
        (root / name).mkdir(exist_ok=True)
    for name in ["media.webm", "encoding.json", "reference.png"]:
        shutil.copyfile(encoded / name, root / name)
    shutil.copyfile(animation, root / "viewtrack" / "animation.json")
    shutil.copyfile(journal, root / "journal" / "entries.jsonl")
    stem = animation.name.split(".")[0]
    shutil.copyfile(export / f"{stem}-{int(poster):04}.png", root / "poster.png")
    shutil.copyfile(log, root / "source" / "commands.jsonl")
    for name in ["nominal.3mf", "scan.3mf", "truth.json"]:
        shutil.copyfile(parts / name, root / "source" / name)

    about = videos.about(root / "viewtrack" / "animation.json", root / "encoding.json")
    (root / "about.json").write_text(json.dumps(about, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    (root / "edit.toml").write_text(
        f'version = 1\n\n[[op]]\nkind = "cut"\nsegment = "sha256:{sha(root / "media.webm")}"\nstart_s = 0\n'
        f"end_s = {about['frame_count'] / about['fps']:g}\n", encoding="utf-8")
    manifest = root / "video.md"
    lines = manifest.read_text(encoding="utf-8").splitlines(keepends=True)
    lines = [f"journal_sha256: {sha(root / 'journal' / 'entries.jsonl')}\n" if x.startswith("journal_sha256:") else x
             for x in lines]
    manifest.write_text("".join(lines), encoding="utf-8")
    size = (root / "media.webm").stat().st_size
    print(f"{size:,} bytes (at most {videos.MAX_MEDIA:,}), {about['frame_count']} frames at {about['fps']} per second")
    if size > videos.MAX_MEDIA:
        sys.exit("too large for the site: use fewer pictures or a smaller window, not a lower quality")


if __name__ == "__main__":
    main(*sys.argv[1:])
