"""Video pages (OUTR.CONTENT.VIDEO, OUTR.SITE), built from the packages under content/videos/.

A package is published only when its files belong together and everything a person has to do is
recorded in it: a review by somebody on the roster who is not the author, bound to the digest of the
whole package, and a replay of the journal on a release that exists as a tag of this repository. The
normal build leaves any other video out completely, so that deploying the site cannot publish it.
`SITE_DRAFTS=1 python site/build.py` shows such a video with a draft notice, for the review itself, in
a folder of its own that is never deployed. `fid-outreach video-package` checks the package as well.

A video that tools/video-encode made (it has an encoding.json) is compared with the small pictures of
its frames during the build: FID_OUTREACH and DAV1D name the two programs that do it. Without them, or
if they find anything, a video that is otherwise ready stops the build. No file takes the place of that
comparison.

`python site/videos.py SLUG` prints the digests that the reviewer records in caption-review.toml:

    reviewer = "their name on the roster"
    date = "YYYY-MM-DD"
    captions_sha256 = "..."
    transcript_sha256 = "..."
    package_sha256 = "..."

and what is still missing. `python site/videos.py --due` prints the videos that a build publishes; a deploy
without any does not need the two programs. replay.toml records the replay: release, journal_sha256 and
outcome = "IDENTICAL".

Everything is served from this site: no script, no third-party request, no autoplay.
"""
from __future__ import annotations

import hashlib
import html
import json
import os
import re
import subprocess
import sys
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VIDEOS = ROOT / "content" / "videos"
ROSTER = VIDEOS / "roster.txt"
DRAFTS = os.environ.get("SITE_DRAFTS") == "1"
MAX_MEDIA = 5_000_000
CHECKERS = ("FID_OUTREACH", "DAV1D")
# Whose tags are the releases.
REPOSITORY = ROOT
e = html.escape
SLUG = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def front(text: str) -> tuple[dict, str]:
    """The fields of the manifest and its text. One spelling of a field only, so that what is read
    here, what the package digest leaves out and what `fid-outreach` reads are the same."""
    _, head, body = text.split("---\n", 2)
    fields = {}
    for line in head.splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        key, colon, value = line.partition(":")
        if not colon or not re.fullmatch(r"[a-z][a-z0-9_]*", key) or key in fields:
            raise ValueError(f"not a manifest field: {line!r}")
        fields[key] = value.strip()
    return fields, body


class Number(str):
    """A JSON number as it is written. Journals are canonical, so nothing need be formatted again."""


def canonical(v) -> str:
    """RFC 8785 of a value read by `read_canonical`."""
    if isinstance(v, Number):
        return str(v)
    if isinstance(v, dict):
        keys = sorted(v, key=lambda k: k.encode("utf-16-be"))
        return "{" + ",".join(f"{json.dumps(k, ensure_ascii=False)}:{canonical(v[k])}" for k in keys) + "}"
    if isinstance(v, list):
        return "[" + ",".join(map(canonical, v)) + "]"
    return json.dumps(v, ensure_ascii=False)


def read_canonical(line: str) -> dict:
    out = json.loads(line, parse_int=Number, parse_float=Number)
    if canonical(out) != line:
        raise ValueError("a journal line is not canonical JSON")
    return out


def digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def journal_faults(entries: list[dict]) -> list[str]:
    """Recomputes the chain: every header against its hash, every link, and every value of a payload
    against the salted commitment in the header. `fid` does the same when it opens the project."""
    out = []
    before = "sha256:" + "0" * 64
    for i, x in enumerate(entries, 1):
        header = x["header"]
        if header["seq"] != str(i) or header["prev"] != before:
            out.append("The journal has a gap.")
        before = header["hash"]
        if digest(canonical({k: v for k, v in header.items() if k != "hash"}).encode()) != before:
            out.append(f"Entry {i} of the journal does not have the hash that it states.")
        if "payload" not in x:
            # Only a payload that is too large for the export may be left out, and it is named.
            left_out = x.get("payload_omitted")
            # Its size is not part of the hashed entry, so only imports are believed: what they bring
            # in is in the package as a file. Every other command has a small payload.
            imported = header.get("command", {}).get("id", "").startswith("import.")
            if not imported or not left_out or int(left_out["bytes"]) <= 1 << 20 or not re.fullmatch(
                    r"sha256:[0-9a-f]{64}", left_out["sha256"]):
                out.append(f"The payload of journal entry {i} is missing, and the entry does not say why.")
            continue
        payload = x["payload"]
        names = [("identity", header["principal"]["commit"])]
        if "command" in header:
            names += [(k, header["command"][f"{k}_commit"]) for k in ("args", "events")]
        for name, commit in names:
            if digest(bytes.fromhex(payload["salts"][name]) + canonical(payload[name]).encode()) != commit:
                out.append(f"The {name} of journal entry {i} are not the ones that its header commits to.")
    return out


def package_sha(root: Path) -> str:
    """Digest of all files with their names, except the two records that are written afterwards. The
    release line of the manifest is left out for the same reason."""
    out = hashlib.sha256()
    for f in members(root):
        name = f.relative_to(root).as_posix()
        if name in ("caption-review.toml", "replay.toml"):
            continue
        data = f.read_bytes()
        if name == "video.md":
            start, head, body = data.split(b"---\n", 2)
            head = re.sub(rb"(?m)^verified_release:.*\n", b"", head, count=1)
            data = b"---\n".join([start, head, body])
        out.update(f"{hashlib.sha256(data).hexdigest()}  {name}\n".encode())
    return out.hexdigest()


def members(root: Path) -> list[Path]:
    return sorted(p for p in root.rglob("*") if p.is_file() and "__pycache__" not in p.parts)


def inconsistent(root: Path, fields: dict) -> list[str]:
    """Where the files of the package contradict each other or the journal."""
    out = []
    if any(p.name == "__pycache__" or p.is_symlink() for p in root.rglob("*")):
        out.append("The package holds files that are not listed: __pycache__ or a link.")
    if not fields.get("author"):
        out.append("The manifest names no author, so nobody can tell whether the reviewer is another person.")

    def need(ok: bool, what: str) -> None:
        if not ok:
            out.append(what)

    journal = root / fields["journal"]
    need(sha(journal) == fields["journal_sha256"], "The journal is not the one the manifest names.")
    entries = [read_canonical(line) for line in journal.read_text(encoding="utf-8").splitlines()]
    out += journal_faults(entries)

    def events(command: str) -> list[dict]:
        return [ev["body"] for x in entries if x["header"].get("command", {}).get("id") == command
                for ev in x.get("payload", {}).get("events", [])]

    edit = tomllib.loads((root / "edit.toml").read_text(encoding="utf-8"))["op"]
    need(len(edit) == 1 and edit[0]["kind"] == "cut", "The edit list is more than one cut.")
    segment = edit[0]["segment"].removeprefix("sha256:")
    track = root / "viewtrack" / "animation.json"
    record = root / "encoding.json"
    outside = record.exists()  # encoded by tools/video-encode (D-073), not a segment of the journal
    need(sha(root / "media.webm") == segment, "The video is not the file that the edit list names.")
    if outside:
        need(not (root / "segments").exists(), "The package has a recorded segment and an encoded file.")
        out += encoding_faults(root, track, json.loads(record.read_text(encoding="utf-8")))
    else:
        record = root / "segments" / f"{segment}.segment.json"
        need(sha(root / "segments" / f"{segment}.webm") == segment, "The stored segment is damaged.")
        pair = {"segment": f"sha256:{segment}", "manifest": f"sha256:{sha(record)}"}
        recordings = [b["recording_id"] for b in events("capture.attach_segment")
                      if {k: b[k] for k in pair} == pair]
        need(len(recordings) == 1, "The journal does not attach this segment once.")

    shown = json.loads(track.read_text(encoding="utf-8"))
    # The very command that made this frame manifest must have made this segment, and no other one.
    made = [b for b in events("capture.render_animation") if b["manifest_digest"] == f"sha256:{sha(track)}"]
    need(len(made) == 1, "The journal does not name this frame manifest once.")
    if outside:
        # Otherwise the journal would tell of another video than the one that is shown.
        asked = [x["payload"]["args"] for x in entries if "payload" in x
                 and x["header"].get("command", {}).get("id") == "capture.render_animation"]
        need(not events("capture.attach_segment") and not any("video_fps" in a for a in asked),
             "The journal has a video of its own, and this file is not it.")
    if not outside:
        need(len(made) == 1 and [made[0].get("recording_id")] == recordings
             and [{k: s[k] for k in pair} for s in made[0]["segments"]] == [pair],
             "The journal does not say that this frame manifest and this segment are one recording.")
    need(f"sha256:{sha(root / 'poster.png')}" in {f["image"] for f in shown["frames"]},
         "The poster is not a frame of the video.")
    whole = about(track, record)
    need(edit[0]["start_s"] == 0 and abs(edit[0]["end_s"] - whole["frame_count"] / whole["fps"]) < 1e-9,
         "The edit list is not the whole segment.")
    need(json.loads((root / "about.json").read_text(encoding="utf-8")) == whole,
         "about.json does not say what the frame manifest says.")
    parts(fields, whole)
    return out


# What tools/video-encode is allowed to have been, and its limits, which are part of the claim (D-073).
ENCODER = {"name": "rav1e", "version": "0.8.1"}
LIMITS = {"limit_min_psnr_db": "40.00",
          "limit_blocks": {"brightness_8x8": "12.00", "brightness_4x4": "20.00", "colour_8x8": "8.00"}}


def decimal(v) -> float:
    """A number as the tool writes it: text with two decimals."""
    if not isinstance(v, str) or not re.fullmatch(r"\d{1,3}\.\d\d", v):
        raise ValueError("not a measured value")
    return float(v)


def encoding_faults(root: Path, track: Path, r: dict) -> list[str]:
    """Whether encoding.json is about this file and these frames. What it says of the comparison at the
    recording is a statement, since the frames are too large for the package: `not_compared` has the
    pictures decoded and compared now."""
    out = []
    media, shown = root / "media.webm", json.loads(track.read_text(encoding="utf-8"))
    listed = "\n".join(f["image"] for f in shown["frames"])
    if r["format"] != "video-encoding@3" or {k: r["encoder"][k] for k in ENCODER} != ENCODER:
        out.append("The encoding record is of another tool.")
    if r["output"] != {"sha256": f"sha256:{sha(media)}", "bytes": media.stat().st_size}:
        out.append("The encoding record is of another file.")
    small = root / "reference.png"
    if r["reference"] != {"sha256": f"sha256:{sha(small)}", "bytes": small.stat().st_size}:
        out.append("The small pictures of the frames are not those of the encoding record.")
    fps = r["input"]["fps"]
    if type(fps) is not int or not 1 <= fps <= 60:
        out.append("The encoding record has no frame rate.")
    if r["input"] != {"manifest": f"sha256:{sha(track)}", "frame_count": len(shown["frames"]),
                      "frames_sha256": digest(listed.encode()), "fps": fps}:
        out.append("The encoding record is of other frames.")
    c = r["compared"]
    if ({k: c[k] for k in LIMITS} != LIMITS or not c["decoder"].startswith("dav1d ")
            or decimal(c["min_psnr_db"]) < decimal(LIMITS["limit_min_psnr_db"])
            or c["worst_blocks"].keys() != LIMITS["limit_blocks"].keys()
            or any(decimal(c["worst_blocks"][k]) > decimal(v) for k, v in LIMITS["limit_blocks"].items())):
        out.append("The encoding record does not say that the video matches its frames.")
    return out


def about(track: Path, record: Path) -> dict:
    """What the page shows, taken from the frame manifest and the record of the encoded file: the
    segment manifest or encoding.json."""
    shown, r = json.loads(track.read_text(encoding="utf-8")), json.loads(record.read_text(encoding="utf-8"))
    if r["format"] == "video-encoding@3":
        fps, count = r["input"]["fps"], r["input"]["frame_count"]
    else:
        times = [int(t) for t in r["frame_mono_ns"]]
        fps, count = round((len(times) - 1) * 1e9 / (times[-1] - times[0])), len(times)
    if count != shown["frame_count"] or count < 2 or fps < 1:
        raise ValueError("the video does not hold every frame")
    out = {"fps": fps, "animation_sha256": sha(track),
           **{k: shown[k] for k in ["width", "height", "frame_count", "adapter"]}}
    result = ["legend", "field_digest", "colormap_digest"]
    if "parts" not in shown:
        return out | {k: shown[k] for k in result}
    at = 0
    for p in shown["parts"]:
        if p["first_frame"] != at or p["frame_count"] < 1:
            raise ValueError("the parts do not follow each other")
        at += p["frame_count"]
    if at != shown["frame_count"]:
        raise ValueError("the parts are not the whole sequence")
    return out | {"parts": [{k: p[k] for k in ["first_frame", "frame_count", *result]} for p in shown["parts"]]}


def parts(fields: dict, a: dict) -> list[tuple[str, dict]]:
    """The results that a video shows in turn, each with the title that the manifest gives it."""
    if "parts" not in a:
        return [("", a)]
    titles = [t.strip() for t in fields.get("part_titles", "").split("|")]
    if len(titles) != len(a["parts"]) or not all(titles):
        raise ValueError("part_titles does not name every part")
    return list(zip(titles, a["parts"]))


def released(tag: str) -> bool:
    """Whether the release exists here. Without git or its tags the answer is no."""
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", tag):
        return False
    try:
        return subprocess.run(["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}^{{commit}}"], cwd=REPOSITORY,
                              capture_output=True, timeout=30).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def missing(root: Path, fields: dict) -> list[str]:
    """What still keeps the package from being published, in words for the draft notice."""
    try:
        out = inconsistent(root, fields)
        for name in ["captions.vtt", "transcript.txt"]:
            sha(root / name)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError) as x:
        return [f"A file of the package is missing or cannot be read ({type(x).__name__})."]
    review = root / "caption-review.toml"
    roster = {n.casefold() for n in ROSTER.read_text(encoding="utf-8").split()} if ROSTER.exists() else set()
    if not review.exists():
        out.append("The captions and the transcript have not been reviewed by a person.")
    else:
        r = tomllib.loads(review.read_text(encoding="utf-8"))
        reviewer = str(r.get("reviewer", "")).strip().casefold()
        if reviewer not in roster or reviewer == fields.get("author", "").casefold():
            out.append("The caption reviewer is not on the roster, or is the author.")
        if (r.get("captions_sha256"), r.get("transcript_sha256")) != (
                sha(root / "captions.vtt"), sha(root / "transcript.txt")):
            out.append("The captions or the transcript changed after their review.")
        elif r.get("package_sha256") != package_sha(root):
            out.append("A file of the package changed after the review, or the review does not name them.")
    release = fields.get("verified_release", "")
    if not released(release):
        out.append("There is no release yet on which the recorded journal could be verified.")
    else:
        replay = root / "replay.toml"
        r = tomllib.loads(replay.read_text(encoding="utf-8")) if replay.exists() else {}
        if r != {"release": release, "journal_sha256": fields["journal_sha256"], "outcome": "IDENTICAL"}:
            out.append("No replay of this journal on that release is recorded.")
    return out


def not_compared(root: Path, fields: dict) -> str:
    """Has `fid-outreach` decode the video now and compare every picture with the small one of its frame
    (D-073). Says why the video cannot be shown, or nothing when every picture agreed."""
    outreach, decoder = (os.environ.get(name, "") for name in CHECKERS)
    if not outreach or not decoder:
        return f"The pictures of the video were not compared in this build: set {' and '.join(CHECKERS)}."
    before = package_sha(root)
    try:
        run = subprocess.run([outreach, "video-package", "--package", str(root), "--roster", str(ROSTER), "--author",
                              fields["author"], "--decoder", decoder, "--json"], capture_output=True, timeout=7200)
        report = json.loads(run.stdout or b"null")
    except (OSError, ValueError, subprocess.TimeoutExpired) as x:
        return f"The pictures of the video could not be compared ({type(x).__name__})."
    if (run.returncode != 0 or not isinstance(report, dict) or report.get("ok") is not True
            or report.get("findings") != [] or report.get("compared") != "reduced"):
        said = (run.stdout + run.stderr).decode("utf-8", "replace").strip()
        return f"The comparison of the video with its frames did not succeed: {said[:2000]}"
    if package_sha(root) != before:
        return "The package changed while its video was compared."
    return ""


def load() -> list[dict]:
    """The packages to show, by slug. A draft is among them only when drafts are asked for."""
    out = []
    for f in sorted(VIDEOS.glob("*/video.md")) if VIDEOS.exists() else []:
        root = f.parent
        if not SLUG.fullmatch(root.name):
            raise SystemExit(f"{root}: not a slug")
        fields, body = front(f.read_text(encoding="utf-8"))
        gaps = missing(root, fields)
        if gaps and not DRAFTS:
            print(f"video {root.name}: not published: {' '.join(gaps)}")
            continue
        if not gaps and (root / "encoding.json").exists():
            why = not_compared(root, fields)
            if why and not DRAFTS:
                # Everything else is there, so somebody means to publish it: say it aloud.
                raise SystemExit(f"video {root.name}: {why}")
            gaps = [why] if why else []
        if not fields.get("disclosure"):
            raise SystemExit(f"{f}: disclosure is missing: say what is made up and what is measured")
        media = root / "media.webm"
        if media.stat().st_size > MAX_MEDIA:
            raise SystemExit(f"{media}: over {MAX_MEDIA:,} bytes")
        about = json.loads((root / "about.json").read_text(encoding="utf-8"))
        out.append({"slug": root.name, "root": root, "fields": fields, "body": body, "gaps": gaps, "about": about})
    return out


def size(path: Path) -> str:
    n = path.stat().st_size
    return f"{n / 1e6:.1f} MB" if n >= 1e6 else f"{n / 1e3:.0f} kB" if n >= 1e3 else f"{n} bytes"


def paragraphs(text: str) -> str:
    """The body of video.md: paragraphs, `##` headings and `code`."""
    out = []
    for block in re.split(r"\n\s*\n", text.strip()):
        line = re.sub(r"`([^`]+)`", r"<code>\1</code>", e(" ".join(block.split()), quote=False))
        out.append(f"<h3>{line[3:]}</h3>" if line.startswith("## ") else f"<p>{line}</p>")
    return "".join(out)


def player(v: dict, preload: str = "metadata") -> str:
    """Attributes give the shape before anything loads, so the page does not jump."""
    base = f"/videos/{v['slug']}"
    a = v["about"]
    return (f'<video class="video" controls muted playsinline preload="{preload}" width="{a["width"]}" '
            f'height="{a["height"]}" poster="{base}/poster.png" aria-describedby="v-{v["slug"]}">'
            f'<source src="{base}/media.webm" type="video/webm; codecs=av01.0.08M.08">'
            f'<track kind="captions" default src="{base}/captions.vtt" srclang="en" label="English">'
            f'<p>This browser cannot play AV1 video. <a href="{base}/media.webm">Download it</a> or '
            f'<a href="{base}/transcript.txt">read the transcript</a>.</p></video>')


def draft_notice(v: dict) -> str:
    if not v["gaps"]:
        return ""
    items = "".join(f"<li>{e(g)}</li>" for g in v["gaps"])
    return f'<div class="notice"><p><b>Draft, not published.</b> This page is not in the normal build because:</p><ul>{items}</ul></div>'


def index(videos: list[dict], page, fcf, d) -> tuple[str, str]:
    cards = "".join(
        f'<article class="card"><h2 class="card-title"><a href="/videos/{v["slug"]}/">{e(v["fields"]["title"])}</a></h2>'
        f'<a href="/videos/{v["slug"]}/"><img class="video" src="/videos/{v["slug"]}/poster.png" width="{v["about"]["width"]}" '
        f'height="{v["about"]["height"]}" alt="{e(v["fields"]["alt"])}" loading="lazy"></a>'
        f'<p>{e(v["fields"]["summary"])}</p></article>' for v in videos)
    body = f"""
<section class="hero">{fcf("V", "VIDEOS")}
<h1>The software at work</h1>
<p class="lead">Every frame here was drawn by Metrology Maven's own renderer from a recorded result. The page of each video says who compressed the file, and has the journal and the files to run the inspection again.</p></section>
<section class="sheet"><div class="grid">{cards}</div></section>"""
    return page("/videos/", "Videos", "Videos rendered by the software itself, with the journal and files behind them.", body, d)


def made_by(root: Path) -> str:
    """Who compressed the frames, when it was not Metrology Maven, and how the file was checked."""
    record = root / "encoding.json"
    if not record.exists():
        return ""
    try:
        r = json.loads(record.read_text(encoding="utf-8"))
        name, version, worst = r["encoder"]["name"], r["encoder"]["version"], r["compared"]["min_psnr_db"]
        decimal(worst)
    except (ValueError, KeyError, TypeError):
        return ""  # Only a draft gets here. Its notice says what is wrong with the record.
    return (f'<p>Every frame comes from Metrology Maven. The video file was compressed with {e(name)} {e(version)}, a '
            "separate tool that is not part of the software. Compression changes a picture a little. According to the "
            "record of that tool (encoding.json in the ZIP), the finished file was decoded by another program and every "
            f"picture compared with its frame: {e(worst)} dB at worst, where at least 40 dB was asked for, and with "
            "limits for small details and colours as well.</p>")


def left_out(root: Path, fields: dict) -> str:
    """Says which entries of the journal are there without their data."""
    entries = [read_canonical(x) for x in (root / fields["journal"]).read_text(encoding="utf-8").splitlines()]
    names = [f'{x["header"]["seq"]} ({x["header"]["command"]["id"]})' for x in entries if "payload" not in x]
    if not names:
        return ""
    return (f'<p class="muted">The data of journal entries {e(", ".join(names))} is not in the file, because the export leaves out what is over 1 MiB. '
            "Its size and SHA-256 are in the file as the export wrote them; they are not covered by the hash of the entry.</p>")


def table(title: str, p: dict, fps: int) -> str:
    """The legend of one result as text: how many scan points are in each band."""
    def band(r: dict) -> str:
        if r["lower"] and r["upper"]:
            return f'{r["lower"]} to {r["upper"]}'
        return f'above {r["lower"]}' if r["lower"] else f'up to {r["upper"]}'

    rows = "".join(f'<tr><td>{e(band(r))}</td><td class="n">{int(r["count"]):,}</td></tr>' for r in p["legend"]["rows"])
    rows += f'<tr><td>no data</td><td class="n">{int(p["legend"]["no_data"]):,}</td></tr>'
    begin, end = p.get("first_frame", 0) / fps, (p.get("first_frame", 0) + p["frame_count"]) / fps
    head = f"<h3>{e(title)}, {begin:g} to {end:g} s</h3>" if title else ""
    return f"""{head}<div class="tbl"><table><thead><tr><th>Deviation ({e(p["legend"]["unit"])})</th><th>Scan points</th></tr></thead><tbody>{rows}</tbody></table></div>
<p class="muted">From the frame manifest of this video. Colours: palette <span class="mono">{e(p["legend"]["palette"])}</span>. Content <span class="mono digest">{e(p["legend"]["content"])}</span>: a digest of the measured points, their values and the colour map. The same result gives the same digest in any project. Result <span class="mono digest">{e(p["field_digest"])}</span>: the comparison in this very project.</p>"""


def detail(v: dict, page, fcf, d) -> tuple[str, str]:
    base = f"/videos/{v['slug']}"
    f, a, root = v["fields"], v["about"], v["root"]
    transcript = "".join(f"<p>{e(' '.join(p.split()))}</p>"
                         for p in re.split(r"\n\s*\n", (root / "transcript.txt").read_text(encoding="utf-8").strip()))
    tables = "".join(table(title, p, a["fps"]) for title, p in parts(f, a))
    files = "".join(f'<li><a href="{base}/{name}" download>{e(label)}</a> ({size(root / name)})</li>'
                    for name, label in [("media.webm", "Video, WebM (AV1)"), (f["journal"], "Journal, JSON lines"),
                                        ("captions.vtt", "Captions, WebVTT"), ("transcript.txt", "Transcript")])
    body = f"""
<section class="hero">{fcf("V", "VIDEO", f["example_project"].upper())}
<h1>{e(f["title"])}</h1>
<p class="lead" id="v-{v["slug"]}">{e(f["summary"])}</p>
{draft_notice(v)}
<figure>{player(v)}<figcaption class="muted">{a["frame_count"] / a["fps"]:.0f} seconds, no sound. {e(f["disclosure"])}</figcaption></figure>
<p class="muted">Nothing plays? The video is in the AV1 format, which some browsers cannot show, older versions of Safari among them. The <a href="{base}/poster.png">still picture</a>, the <a href="#transcript">transcript</a> and the table below say the same.</p></section>
<section class="sheet"><h2>What you see</h2>{paragraphs(v["body"])}</section>
<section class="sheet"><h2>Points in each band</h2>
{tables}</section>
<section class="sheet" id="transcript"><h2>Transcript</h2>{transcript}</section>
<section class="sheet"><h2>Files</h2><ul>{files}<li><a href="{base}/package.zip" download>Everything, as a ZIP</a> (@@PACKAGE_SIZE@@)</li></ul>
<p class="muted">The ZIP also holds the part and the scan, the commands that were run with their answers, {"the record of the encoding" if (root / "encoding.json").exists() else "the recorded segment"}, and the camera of every frame.</p>
{made_by(root)}
{left_out(root, f)}
<p class="muted">This site checks that these files belong together and that nothing in the journal was changed without changing its hashes. That a person reviewed the captions, and that the journal was replayed on a release, are statements typed into the package by the people who did it. The site cannot verify them. {"The record of the encoding is a statement as well. The ZIP also has a small picture of every frame, made by the same person in the same run. A video goes online only after every picture of it was decoded again and compared with them. That shows that the file and the small pictures belong together, and finds frames that are missing, added, exchanged or altered so that a small square of the picture (10 by 10 pixels at 1920 by 1080) changes its mean colour or its contrast by more than 3 of 255 steps. It does not show that the small pictures are those of the frames in the journal: that is stated by the record. " if (root / "encoding.json").exists() else ""}With the commands and files in the ZIP you can run the inspection again: the numbers come out the same, and so do the colours on the same graphics adapter and driver. The software draws new IDs, so digests that depend on them differ.</p></section>"""
    return page(f"{base}/", f["title"], f["summary"], body, d)


def slot(videos: list[dict], fcf) -> str:
    """The home page shows the newest video, and nothing at all when there is none."""
    if not videos:
        return ""
    v = videos[-1]
    return f"""<section class="sheet" aria-labelledby="video-h">
{fcf("V", "VIDEO", "SEE IT WORK")}
<h2 id="video-h">{e(v["fields"]["title"])}</h2>
{draft_notice(v)}
<figure>{player(v, "none")}<figcaption class="muted" id="v-{v["slug"]}">{e(v["fields"]["summary"])} <a href="/videos/{v["slug"]}/">How it was made, with the journal and files</a></figcaption></figure>
</section>
"""


def pages(videos: list[dict], page, fcf, d) -> list[tuple[str, str]]:
    return [index(videos, page, fcf, d)] + [detail(v, page, fcf, d) for v in videos] if videos else []


def package(root: Path, out: Path) -> None:
    """The whole package, in name order with fixed times, so the same files give the same ZIP."""
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for f in members(root):
            info = zipfile.ZipInfo(f"{root.name}/{f.relative_to(root).as_posix()}", (1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            z.writestr(info, f.read_bytes())


def stage(videos: list[dict], dist: Path) -> dict[str, str]:
    """Copies the served files and returns what the page needs to know about them."""
    sizes = {}
    for v in videos:
        out = dist / "videos" / v["slug"]
        for name in ["media.webm", "poster.png", "captions.vtt", "transcript.txt", v["fields"]["journal"]]:
            to = out / name
            to.parent.mkdir(parents=True, exist_ok=True)
            to.write_bytes((v["root"] / name).read_bytes())
        package(v["root"], out / "package.zip")
        sizes[f"/videos/{v['slug']}/"] = size(out / "package.zip")
    return sizes


def due() -> list[str]:
    """The videos that this build publishes once their pictures are compared: nothing else is missing."""
    out = []
    for f in sorted(VIDEOS.glob("*/video.md")) if VIDEOS.exists() else []:
        if not missing(f.parent, front(f.read_text(encoding="utf-8"))[0]):
            out.append(f.parent.name)
    return out


def main(slug: str) -> None:
    if slug == "--due":
        print("\n".join(due()))
        return
    root = VIDEOS / slug
    fields, _ = front((root / "video.md").read_text(encoding="utf-8"))
    print(f'captions_sha256 = "{sha(root / "captions.vtt")}"\ntranscript_sha256 = "{sha(root / "transcript.txt")}"\n'
          f'package_sha256 = "{package_sha(root)}"')
    for gap in missing(root, fields):
        print(f"missing: {gap}")


if __name__ == "__main__":
    main(*sys.argv[1:])
