"""Video pages (OUTR.CONTENT.VIDEO, OUTR.SITE), built from the packages under content/videos/.

A package is published only when everything a person has to do is recorded in it: a caption review by
somebody on the roster who is not the author, with the digests of the reviewed files, and a verified
release. Until then the normal build leaves the video out completely, so that deploying the site can
never publish an unreviewed one. `SITE_DRAFTS=1 python site/build.py` shows such a video with a
draft notice, for the review itself. This mirrors `fid-outreach video-package`, which stays the check
of record.

Everything is served from this site: no script, no third-party request, no autoplay.
"""
from __future__ import annotations

import hashlib
import html
import json
import os
import re
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VIDEOS = ROOT / "content" / "videos"
ROSTER = VIDEOS / "roster.txt"
DRAFTS = os.environ.get("SITE_DRAFTS") == "1"
MAX_MEDIA = 5_000_000
e = html.escape
SLUG = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def front(text: str) -> tuple[dict, str]:
    _, head, body = text.split("---\n", 2)
    fields = {}
    for line in head.splitlines():
        if line.strip() and not line.startswith("#"):
            key, _, value = line.partition(":")
            fields[key.strip()] = value.strip()
    return fields, body


def missing(root: Path, fields: dict) -> list[str]:
    """What still keeps the package from being published, in words for the draft notice."""
    out = []
    review = root / "caption-review.toml"
    roster = set(ROSTER.read_text(encoding="utf-8").split()) if ROSTER.exists() else set()
    if not review.exists():
        out.append("The captions and the transcript have not been reviewed by a person.")
    else:
        r = tomllib.loads(review.read_text(encoding="utf-8"))
        if r.get("reviewer") not in roster or r.get("reviewer") == fields.get("author"):
            out.append("The caption reviewer is not on the roster, or is the author.")
        if (r.get("captions_sha256"), r.get("transcript_sha256")) != (
                sha(root / "captions.vtt"), sha(root / "transcript.txt")):
            out.append("The captions or the transcript changed after their review.")
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", fields.get("verified_release", "")):
        out.append("There is no release yet on which the recorded journal could be verified.")
    if sha(root / fields["journal"]) != fields["journal_sha256"]:
        out.append("The journal is not the one the manifest names.")
    return out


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
<p class="lead">Every frame here was drawn by the platform's own renderer from a recorded result. Next to each video are its journal and all of its files, so you can run it again.</p></section>
<section class="sheet"><div class="grid">{cards}</div></section>"""
    return page("/videos/", "Videos", "Videos rendered by the software itself, with the journal and files behind them.", body, d)


def detail(v: dict, page, fcf, d) -> tuple[str, str]:
    base = f"/videos/{v['slug']}"
    f, a, root = v["fields"], v["about"], v["root"]
    transcript = "".join(f"<p>{e(' '.join(p.split()))}</p>"
                         for p in re.split(r"\n\s*\n", (root / "transcript.txt").read_text(encoding="utf-8").strip()))
    rows = "".join(
        f'<tr><td>{e((r["lower"] or "below") + " to " + r["upper"] if r["lower"] and r["upper"] else ("above " + r["lower"] if r["lower"] else "below " + r["upper"]))}</td>'
        f'<td class="n">{int(r["count"]):,}</td></tr>' for r in a["legend"]["rows"])
    files = "".join(f'<li><a href="{base}/{name}" download>{e(label)}</a> ({size(root / name)})</li>'
                    for name, label in [("media.webm", "Video, WebM (AV1)"), (f["journal"], "Journal, JSON lines"),
                                        ("captions.vtt", "Captions, WebVTT"), ("transcript.txt", "Transcript")])
    body = f"""
<section class="hero">{fcf("V", "VIDEO", f["example_project"].upper())}
<h1>{e(f["title"])}</h1>
<p class="lead" id="v-{v["slug"]}">{e(f["summary"])}</p>
{draft_notice(v)}
<figure>{player(v)}<figcaption class="muted">{a["frame_count"] / a["fps"]:.0f} seconds, no sound. Synthetic part and scan with known errors.</figcaption></figure></section>
<section class="sheet"><h2>What you see</h2>{paragraphs(v["body"])}</section>
<section class="sheet"><h2>Points in each band</h2>
<div class="tbl"><table><thead><tr><th>Deviation ({e(a["legend"]["unit"])})</th><th>Scan points</th></tr></thead><tbody>{rows}</tbody></table></div>
<p class="muted">From the frame manifest of this video. Result <span class="mono digest">{e(a["field_digest"])}</span>.</p></section>
<section class="sheet"><h2>Transcript</h2>{transcript}</section>
<section class="sheet"><h2>Files</h2><ul>{files}<li><a href="{base}/package.zip" download>Everything, as a ZIP</a> (@@PACKAGE_SIZE@@)</li></ul>
<p class="muted">The ZIP also holds the part and the scan, the commands that were run with their answers, the recorded segment, and the camera of every frame.</p></section>"""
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
        for f in sorted(p for p in root.rglob("*") if p.is_file() and "__pycache__" not in p.parts):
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
