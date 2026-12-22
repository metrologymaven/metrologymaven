#!/usr/bin/env python3
"""Puts the exported media of one animation and the journal into this package.

    python3 assemble.py EXPORT_DIR COMMANDS_LOG PART_DIR POSTER_FRAME

EXPORT_DIR is what `fid capture export-media` wrote. Files are copied, never changed: the published
video is the recorded segment itself. Writes the edit list, about.json and the journal digest.
"""
import hashlib
import json
import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def one(folder, pattern):
    hits = sorted(folder.glob(pattern))
    if len(hits) != 1:
        sys.exit(f"{pattern}: {len(hits)} files, expected 1")
    return hits[0]


def main(export, log, parts, poster):
    export, parts = Path(export), Path(parts)
    segment, record = one(export, "*.webm"), one(export, "*.segment.json")
    animation, journal = one(export, "*.animation.json"), one(export, "journal-*.jsonl")
    if sha(segment) != segment.stem:
        sys.exit("the segment does not match its name")
    for name in ["segments", "journal", "viewtrack"]:
        shutil.rmtree(ROOT / name, ignore_errors=True)
        (ROOT / name).mkdir()
    shutil.copyfile(segment, ROOT / "segments" / segment.name)
    shutil.copyfile(record, ROOT / "segments" / record.name)
    shutil.copyfile(segment, ROOT / "media.webm")
    shutil.copyfile(animation, ROOT / "viewtrack" / "animation.json")
    shutil.copyfile(journal, ROOT / "journal" / "entries.jsonl")
    stem = animation.name.split(".")[0]
    shutil.copyfile(export / f"{stem}-{int(poster):04}.png", ROOT / "poster.png")
    shutil.copyfile(log, HERE / "commands.jsonl")
    for name in ["nominal.3mf", "scan.3mf", "truth.json"]:
        shutil.copyfile(parts / name, HERE / name)

    about = json.loads(animation.read_text(encoding="utf-8"))
    times = [int(t) for t in json.loads(record.read_text(encoding="utf-8"))["frame_mono_ns"]]
    if len(times) != about["frame_count"]:
        sys.exit("the segment does not hold every frame")
    fps = round((len(times) - 1) * 1e9 / (times[-1] - times[0]))
    keys = ["width", "height", "frame_count", "legend", "field_digest", "colormap_digest", "adapter"]
    shown = {"fps": fps, "animation_sha256": sha(animation), **{k: about[k] for k in keys}}
    (ROOT / "about.json").write_text(json.dumps(shown, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    (ROOT / "edit.toml").write_text(
        f'version = 1\n\n[[op]]\nkind = "cut"\nsegment = "sha256:{segment.stem}"\nstart_s = 0\n'
        f"end_s = {len(times) / fps:g}\n", encoding="utf-8")
    manifest = ROOT / "video.md"
    lines = manifest.read_text(encoding="utf-8").splitlines(keepends=True)
    lines = [f"journal_sha256: {sha(ROOT / 'journal' / 'entries.jsonl')}\n" if x.startswith("journal_sha256:") else x
             for x in lines]
    manifest.write_text("".join(lines), encoding="utf-8")
    print(f"{(ROOT / 'media.webm').stat().st_size:,} bytes, {len(times)} frames at {fps} per second")


if __name__ == "__main__":
    main(*sys.argv[1:])
