"""Video pages of the site (site/videos.py): the publication gate, the page rules and the package.

Uses the packages under content/videos/ as they are, and a copy of one with a made-up review for the
rules that need a published video. Nothing is written into the repository.
"""
from __future__ import annotations

import hashlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "site"))
import videos  # noqa: E402

SLUG = "flange-turntable"


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def plain_page(path, title, desc, body, _d):
    return path, body


class Videos(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.saved = videos.VIDEOS, videos.ROSTER, videos.DRAFTS
        self.addCleanup(lambda: (setattr(videos, "VIDEOS", self.saved[0]), setattr(videos, "ROSTER", self.saved[1]),
                                 setattr(videos, "DRAFTS", self.saved[2])))
        shutil.copytree(videos.VIDEOS, self.tmp / "videos")
        videos.VIDEOS, videos.ROSTER, videos.DRAFTS = self.tmp / "videos", self.tmp / "videos/roster.txt", False
        self.root = videos.VIDEOS / SLUG

    def review(self, reviewer="reviewer-a", release="v0.1.0") -> None:
        videos.ROSTER.write_text("reviewer-a\nclaude-code\n", encoding="utf-8")
        (self.root / "caption-review.toml").write_text(
            f'reviewer = "{reviewer}"\ndate = "2026-12-22"\ncaptions_sha256 = "{sha(self.root / "captions.vtt")}"\n'
            f'transcript_sha256 = "{sha(self.root / "transcript.txt")}"\n', encoding="utf-8")
        manifest = self.root / "video.md"
        text = re.sub(r"^verified_release:.*\n", "", manifest.read_text(encoding="utf-8"), flags=re.M)
        if release:
            text = text.replace("kind: video\n", f"kind: video\nverified_release: {release}\n")
        manifest.write_text(text, encoding="utf-8")

    def gaps(self) -> list[str]:
        videos.DRAFTS = True
        try:
            return videos.load()[0]["gaps"]
        finally:
            videos.DRAFTS = False

    def test_nothing_is_published_without_a_review_by_another_person_and_a_release(self) -> None:
        (self.root / "caption-review.toml").unlink(missing_ok=True)
        self.assertEqual(videos.load(), [])
        self.review(release="")
        self.assertEqual(videos.load(), [])
        self.review(reviewer="claude-code")
        self.assertEqual(videos.load(), [], "the author cannot review")
        self.review(reviewer="nobody")
        self.assertEqual(videos.load(), [], "not on the roster")
        self.review()
        self.assertEqual([v["slug"] for v in videos.load()], [SLUG])
        with (self.root / "captions.vtt").open("a", encoding="utf-8") as f:
            f.write("\n")
        self.assertEqual(videos.load(), [], "changed after the review")
        self.assertIn("changed after", self.gaps()[0])

    def test_home_slot_and_pages_exist_only_for_shown_videos(self) -> None:
        fcf = lambda *a: ""  # noqa: E731
        self.assertEqual(videos.slot([], fcf), "")
        self.assertEqual(videos.pages([], plain_page, fcf, {}), [])
        videos.DRAFTS = True
        (self.root / "caption-review.toml").unlink(missing_ok=True)
        shown = videos.load()
        pages = dict(videos.pages(shown, plain_page, fcf, {}))
        self.assertEqual(sorted(pages), ["/videos/", f"/videos/{SLUG}/"])
        self.assertIn("Draft, not published", pages[f"/videos/{SLUG}/"])
        self.assertIn("Draft, not published", videos.slot(shown, fcf))

    def test_player_is_local_captioned_and_quiet(self) -> None:
        self.review()
        fcf = lambda *a: ""  # noqa: E731
        shown = videos.load()
        for text in [videos.slot(shown, fcf), *dict(videos.pages(shown, plain_page, fcf, {})).values()]:
            self.assertNotIn("Draft", text)
            for url in re.findall(r'(?:src|poster|href)="([^"]+)"', text):
                self.assertTrue(url.startswith("/videos/"), url)
            self.assertNotRegex(text, r"autoplay|<script|style=|https?://")
        page = dict(videos.pages(shown, plain_page, fcf, {}))[f"/videos/{SLUG}/"]
        for part in [" controls ", " muted ", 'poster="', 'kind="captions" default', "Transcript", "Synthetic part",
                     "entries.jsonl", "package.zip"]:
            self.assertIn(part, page)

    def test_staged_files_are_the_package_and_the_zip_repeats(self) -> None:
        self.review()
        shown = videos.load()
        sizes = videos.stage(shown, self.tmp / "a")
        videos.stage(shown, self.tmp / "b")
        out = self.tmp / "a/videos" / SLUG
        self.assertIn(f"/videos/{SLUG}/", sizes)
        self.assertEqual(sha(out / "package.zip"), sha(self.tmp / "b/videos" / SLUG / "package.zip"))
        with zipfile.ZipFile(out / "package.zip") as z:
            names = {n.removeprefix(f"{SLUG}/") for n in z.namelist()}
        self.assertEqual(names, {p.relative_to(self.root).as_posix() for p in self.root.rglob("*")
                                 if p.is_file() and "__pycache__" not in p.parts})

    def test_the_published_file_is_the_recorded_segment(self) -> None:
        cut = tomllib.loads((self.root / "edit.toml").read_text(encoding="utf-8"))["op"]
        self.assertEqual([c["kind"] for c in cut], ["cut"])
        digest = cut[0]["segment"].removeprefix("sha256:")
        self.assertEqual(sha(self.root / "media.webm"), digest)
        self.assertEqual(sha(self.root / "segments" / f"{digest}.webm"), digest)
        self.assertLess((self.root / "media.webm").stat().st_size, videos.MAX_MEDIA)

    def test_the_site_worker_answers_byte_ranges_of_a_video_only(self) -> None:
        node = shutil.which("node")
        if node is None:
            self.skipTest("needs Node, which runs the site worker outside Cloudflare")
        worker = Path(self.tmp_worker()) / "worker.mjs"
        shutil.copyfile(ROOT / "site/worker.js", worker)
        script = """
import worker from "./worker.mjs";
const bytes = Uint8Array.from({ length: 100 }, (_, i) => i);
const ask = async (type, headers = {}, method = "GET") => {
  const env = { ASSETS: { fetch: async () => new Response(method === "HEAD" ? null : bytes, { headers: { "content-type": type } }) } };
  const r = await worker.fetch(new Request("http://x/v", { headers, method }), env);
  const b = new Uint8Array(await r.arrayBuffer());
  return [r.status, r.headers.get("content-range"), b.length, b.length ? b[0] : -1, r.headers.has("content-security-policy")].join(" ");
};
const v = "video/webm";
for (const line of [
  await ask(v), await ask(v, { range: "bytes=0-1" }), await ask(v, { range: "bytes=90-" }),
  await ask(v, { range: "bytes=-5" }), await ask(v, { range: "bytes=95-900" }), await ask(v, { range: "bytes=100-" }),
  await ask(v, { range: "bytes=9-3" }), await ask(v, { range: "bytes=0-1,5-6" }),
  await ask(v, { range: "bytes=0-1", "if-range": "x" }), await ask("text/html", { range: "bytes=0-1" }),
]) console.log(line);
"""
        (worker.parent / "ask.mjs").write_text(script, encoding="utf-8")
        run = subprocess.run([node, "ask.mjs"], cwd=worker.parent, capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.splitlines(), [
            "200  100 0 true", "206 bytes 0-1/100 2 0 true", "206 bytes 90-99/100 10 90 true",
            "206 bytes 95-99/100 5 95 true", "206 bytes 95-99/100 5 95 true", "416 bytes */100 0 -1 true",
            "200  100 0 true", "200  100 0 true", "200  100 0 true", "200  100 0 true"])

    def tmp_worker(self) -> str:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        return tmp.name


if __name__ == "__main__":
    unittest.main()
