"""Makes the package `edl-encoded` and its frames, and tries the real comparison (OUTR.CONTENT.VIDEO.REC
AC-6 to AC-10). Needs `video-encode` built, `dav1d`, and for `check` a built `fid-outreach`:

    python3 make_encoded.py make  VIDEO_ENCODE
    python3 make_encoded.py check VIDEO_ENCODE FID_OUTREACH
"""
import hashlib, json, pathlib, shutil, struct, subprocess, sys, tempfile, zlib

HERE = pathlib.Path(__file__).parent
W, H, N, FPS = 160, 96, 24, 12


def sha(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def png(raw: bytes) -> bytes:
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    head = struct.pack(">IIBBBBB", W, H, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b""))


def picture(n: int) -> bytes:
    """A light block that goes round over a dark ground, and as many small marks as the frame's number."""
    rows = []
    for y in range(H):
        row = bytearray(b"\0")
        for x in range(W):
            on = 6 * n <= x < 6 * n + 18 and 40 <= y < 70
            mark = y in (8, 9, 10, 11) and x % 6 < 4 and x // 6 < n
            row += bytes((230, 150, 60, 255) if on else (240, 240, 240, 255) if mark else (24, 40 + y // 4, 70, 255))
        rows.append(bytes(row))
    return png(b"".join(rows))


def canonical(v) -> bytes:
    return json.dumps(v, sort_keys=True, separators=(",", ":")).encode()


def frames(folder: pathlib.Path, pictures: list) -> pathlib.Path:
    """The files that `fid capture export-media` writes for a frame sequence. Returns the manifest."""
    folder.mkdir(parents=True)
    manifest = canonical({"format": "capture-animation@1", "width": W, "height": H, "frame_count": len(pictures),
                          "frames": [{"image": sha(p)} for p in pictures]})
    stem = sha(manifest)[7:23]
    for i, p in enumerate(pictures):
        (folder / f"{stem}-{i:04}.png").write_bytes(p)
    path = folder / f"{stem}.animation.json"
    path.write_bytes(manifest)
    return path


def encode(tool: str, manifest: pathlib.Path, out: pathlib.Path) -> None:
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run([tool, "encode", "--manifest", manifest, "--frames", manifest.parent, "--fps", str(FPS),
                    "--out", out], check=True, stdout=subprocess.DEVNULL)


def edit(package: pathlib.Path) -> None:
    media = sha((package / "media.webm").read_bytes())
    (package / "edit.toml").write_text(
        f'version = 1\n\n[[op]]\nkind = "cut"\nsegment = "{media}"\nstart_s = 0\nend_s = {N // FPS}\n')


def make(tool: str) -> None:
    package, folder = HERE / "edl-encoded", HERE / "edl-encoded-frames"
    for p in (package, folder):
        shutil.rmtree(p, ignore_errors=True)
    manifest = frames(folder, [picture(n) for n in range(N)])
    for name in ("journal", "viewtrack"):
        (package / name).mkdir(parents=True)
    shutil.move(manifest, package / "viewtrack/animation.json")
    data = (package / "viewtrack/animation.json").read_bytes()
    (package / "journal/entries.jsonl").write_bytes(
        canonical({"command": "capture.render_animation@1", "manifest_digest": sha(data)}) + b"\n")
    subprocess.run([tool, "encode", "--manifest", package / "viewtrack/animation.json", "--frames", folder,
                    "--fps", str(FPS), "--out", package], check=True, stdout=subprocess.DEVNULL)
    edit(package)


def check(tool: str, outreach: str) -> None:
    right = [picture(n) for n in range(N)]
    cases = {
        "the right frames": right,
        "one left out": right[:9] + right[10:],
        "one added": right + [picture(3)],
        "one repeated in place of its neighbour": right[:9] + [right[8]] + right[10:],
        "two exchanged": right[:9] + [right[10], right[9]] + right[11:],
    }
    start = right[12].index(b"IDAT") + 4
    colour = bytearray(zlib.decompressobj().decompress(right[12][start:]))
    stride, at = 4 * W + 1, 6 * 12
    for y in range(40, 70):
        for x in range(at, at + 18):
            colour[y * stride + 1 + 4 * x:y * stride + 4 + 4 * x] = bytes((60, 150, 230))
    cases["another colour in one region"] = right[:12] + [png(bytes(colour))] + right[13:]
    failed = False
    for name, pictures in cases.items():
        with tempfile.TemporaryDirectory() as t:
            t = pathlib.Path(t)
            package = t / "package"
            shutil.copytree(HERE / "edl-encoded", package)
            theirs = json.loads((package / "encoding.json").read_bytes())
            reference = (package / "reference.png").read_bytes()
            for f in ("media.webm", "encoding.json", "reference.png"):
                (package / f).unlink()
            encode(tool, frames(t / "frames", pictures), package)
            # The lie: a record that says this file was made from the journaled frames.
            record = json.loads((package / "encoding.json").read_bytes())
            record["input"], record["reference"] = theirs["input"], theirs["reference"]
            (package / "reference.png").write_bytes(reference)
            (package / "encoding.json").write_bytes(canonical(record))
            edit(package)
            whole = ["--frames", HERE / "edl-encoded-frames", "--compare", tool]
            for level, how in [("full", whole), ("reduced", ["--decoder", shutil.which("dav1d")])]:
                run = subprocess.run([outreach, "video-edl", "--package", package, *how, "--json"],
                                     capture_output=True, text=True)
                said = json.loads(run.stdout)
                codes = [f["code"] for f in said["findings"]]
                good = (said.get("compared"), codes) == ((level, []) if pictures is right else (None, ["picture_mismatch"]))
                failed |= not good
                print("ok  " if good else "BAD ", level, name, codes, run.stderr.strip())
    sys.exit(failed)


{"make": make, "check": check}[sys.argv[1]](*[str(pathlib.Path(a).resolve()) for a in sys.argv[2:]])
