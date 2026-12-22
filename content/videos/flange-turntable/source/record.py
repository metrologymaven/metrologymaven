#!/usr/bin/env python3
"""Makes the whole video in one go, from the made-up part to a package that the site accepts.

    python3 record.py --bin DIR --encoder VIDEO_ENCODE --work DIR --part DIR --exports DIR
                      [--package DIR --frames 180 --fps 15 --width 1920 --height 1080 --supersample 2 --poster 45]

The --bin folder holds `fid`, `fid-outreach` and `examples/new_project`. --work, --part and --exports are the
folders that the machine settings (`bus.fs_roots`) name as `work` (export), `part` (import) and `exports`
(export); the last one has to be empty. Needs `dav1d`, numpy and
scipy. Without --package the package around this script is replaced; the captions, the page text and the
README stay as they are and have to be read against the new pictures.
"""
import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def run(*command, out=None):
    print("$", *[Path(command[0]).name, *command[1:4]], "...", flush=True)
    done = subprocess.run([str(c) for c in command], stdout=subprocess.PIPE, text=True)
    if out:
        Path(out).write_text(done.stdout, encoding="utf-8")
    if done.returncode:
        sys.exit(f"exit {done.returncode}: {done.stdout[-3000:]}")
    return done.stdout


def main():
    p = argparse.ArgumentParser()
    for name in ["bin", "encoder", "work", "part", "exports"]:
        p.add_argument("--" + name, type=Path, required=True)
    p.add_argument("--package", type=Path, default=HERE.parent)
    numbers = [("frames", 180), ("fps", 15), ("width", 1920), ("height", 1080), ("supersample", 2), ("poster", 45)]
    for name, value in numbers:
        p.add_argument("--" + name, type=int, default=value)
    a = p.parse_args()
    if a.frames % a.fps:
        sys.exit("whole seconds only")
    fid, outreach = a.bin / "fid", a.bin / "fid-outreach"
    # Nothing is reused: a new folder for this recording, and it is an error if it is there.
    job = a.work / "flange-recording"
    part, export, encoded = a.part, a.exports, job / "encoded"
    if any(export.iterdir()):
        sys.exit(f"{export} is not empty")
    for folder in [job, encoded]:
        folder.mkdir()
    python = [sys.executable, "-I"]
    run(sys.executable, "-B", HERE / "make_part.py", part)
    run(a.bin / "examples/new_project", job / "project")
    project, log = "root:work/flange-recording/project", job / "commands.jsonl"
    size = [x for name in ["frames", "width", "height", "supersample"] for x in (f"--{name}", getattr(a, name))]
    shown = run(*python, HERE / "run.py", "--fid", fid, "--project", project, "--part", "root:part", "--log", log, *size)
    shown = json.loads(shown[shown.index("{\n"):])
    run(sys.executable, "-B", HERE / "points.py", fid, project, shown["field"], out=job / "points.json")
    run(fid, "capture", "export-media", "--project", project, "--root", "exports", "--items", "all", "--json",
        out=job / "export.json")
    manifest = next(export.glob("*.animation.json"))
    # The independent check of the result comes before the slow encoding.
    print(run(sys.executable, "-B", HERE / "check.py", manifest, log, job / "points.json"))
    run(a.encoder, "encode", "--manifest", manifest, "--frames", export, "--fps", a.fps, "--out", encoded)
    print(run(sys.executable, "-B", HERE / "assemble.py", a.package, export, encoded, log, part, a.poster))
    shutil.copyfile(job / "points.json", a.package / "source/points.json")
    print(run(outreach, "video-edl", "--package", a.package, "--frames", export, "--compare", a.encoder))
    print(f"{a.package}: compare captions, page text and README with the new pictures, then build the site drafts")


if __name__ == "__main__":
    main()
