"""Video pages of the site (site/videos.py): the publication gate, the page rules and the package.

Uses the packages under content/videos/ as they are, and a copy of one with a made-up review for the
rules that need a published video. A video is a segment that the journal attaches, or a file of
tools/video-encode with its record. The committed one is of the second form; most tests turn their copy into
the first, which needs no comparison. Nothing is written into the repository.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile
import zlib
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "site"))
import videos  # noqa: E402

SLUG = "flange-turntable"
# Of the committed video.
FRAMES, FPS = 180, 15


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
        released = videos.released
        self.addCleanup(lambda: setattr(videos, "released", released))
        # No release exists yet. These tests pretend that exactly one does.
        videos.released = lambda tag: tag == "v0.1.0"
        self.addCleanup(lambda: (setattr(videos, "VIDEOS", self.saved[0]), setattr(videos, "ROSTER", self.saved[1]),
                                 setattr(videos, "DRAFTS", self.saved[2])))
        shutil.copytree(videos.VIDEOS, self.tmp / "videos", ignore=shutil.ignore_patterns("__pycache__"))
        videos.VIDEOS, videos.ROSTER, videos.DRAFTS = self.tmp / "videos", self.tmp / "videos/roster.txt", False
        self.root = videos.VIDEOS / SLUG
        # The comparison of an encoded video is done by programs that these variables name.
        self.programs = {name: os.environ.pop(name, None) for name in videos.CHECKERS}
        self.addCleanup(lambda: [os.environ.pop(n, None) if v is None else os.environ.update({n: v})
                                 for n, v in self.programs.items()])
        self.committed = self.tmp / "committed"
        shutil.copytree(self.root, self.committed)
        self.segmented()

    def journaled(self, entries: list[dict]) -> None:
        """Writes the journal as somebody does who recomputes every commitment, hash and link."""
        before = "sha256:" + "0" * 64
        for i, x in enumerate(entries, 1):
            h = x["header"]
            h["seq"], h["prev"] = str(i), before
            if "payload" in x:
                for name in ["args", "events"]:
                    opened = bytes.fromhex(x["payload"]["salts"][name]) + videos.canonical(x["payload"][name]).encode()
                    h["command"][f"{name}_commit"] = videos.digest(opened)
            h.pop("hash")
            h["hash"] = before = videos.digest(videos.canonical(h).encode())
        journal, manifest = self.root / "journal/entries.jsonl", self.root / "video.md"
        journal.write_text("".join(videos.canonical(x) + "\n" for x in entries), encoding="utf-8")
        manifest.write_text(re.sub(r"journal_sha256: .*", f"journal_sha256: {sha(journal)}",
                                   manifest.read_text(encoding="utf-8")), encoding="utf-8")

    def entries(self) -> list[dict]:
        text = (self.root / "journal/entries.jsonl").read_text(encoding="utf-8")
        return [videos.read_canonical(x) for x in text.splitlines()]

    def segmented(self) -> None:
        """The package as a build with an encoder makes it: the video is a segment that the journal attaches."""
        for name in ["encoding.json", "reference.png"]:
            (self.root / name).unlink()
        media, folder = self.root / "media.webm", self.root / "segments"
        folder.mkdir()
        shutil.copyfile(media, folder / f"{sha(media)}.webm")
        record = folder / f"{sha(media)}.segment.json"
        times = [str(i * 10**9 // FPS) for i in range(FRAMES)]
        record.write_text(json.dumps({"format": "capture-segment@1", "frame_count": FRAMES, "frame_mono_ns": times}),
                          encoding="utf-8")
        pair = {"segment": f"sha256:{sha(media)}", "manifest": f"sha256:{sha(record)}"}
        entries = self.entries()
        shown, attached = entries[-1], videos.read_canonical(videos.canonical(entries[-1]))
        shown["payload"]["args"]["video_fps"] = videos.Number(FPS)
        shown["payload"]["events"][0]["body"].update(recording_id="a", segments=[pair])
        attached["header"]["command"]["id"] = "capture.attach_segment"
        # With the keys of a journal that the product wrote when it had an encoder (66e560c50).
        given = {**pair, "recording_id": "a", "seq": videos.Number(0), "source": "animation"}
        attached["payload"]["args"] = given
        attached["payload"]["events"][0]["body"] = {
            **given, "blob_refs": [*pair.values()], "command": "capture.attach_segment@1", "domain": "capture@1"}
        self.journaled([*entries, attached])

    def checker(self, status: int = 0, does=lambda: None, out: bytes | None = None, **report) -> None:
        """Stands in for `fid-outreach`, and keeps how it was called."""
        said = {"findings": [], "ok": True, "compared": "reduced", "compared_by": "sha256:" + "0" * 64, **report}

        def run(args, **_kw):
            self.called = args
            does()
            return subprocess.CompletedProcess(args, status, json.dumps(said).encode() if out is None else out, b"")
        stand_in = mock.patch.object(videos.subprocess, "run", run)
        stand_in.start()
        self.addCleanup(stand_in.stop)
        os.environ.update(FID_OUTREACH="/a/fid-outreach", DAV1D="/a/dav1d")

    def review(self, reviewer="reviewer-a", release="v0.1.0") -> None:
        videos.ROSTER.write_text("reviewer-a\nclaude-code\n", encoding="utf-8")
        (self.root / "caption-review.toml").write_text(
            f'reviewer = "{reviewer}"\ndate = "2026-12-22"\ncaptions_sha256 = "{sha(self.root / "captions.vtt")}"\n'
            f'transcript_sha256 = "{sha(self.root / "transcript.txt")}"\n'
            f'package_sha256 = "{videos.package_sha(self.root)}"\n', encoding="utf-8")
        manifest = self.root / "video.md"
        text = re.sub(r"^verified_release:.*\n", "", manifest.read_text(encoding="utf-8"), flags=re.M)
        if release:
            text = text.replace("kind: video\n", f"kind: video\nverified_release: {release}\n")
        manifest.write_text(text, encoding="utf-8")
        journal = sha(self.root / "journal/entries.jsonl")
        (self.root / "replay.toml").write_text(
            f'release = "{release}"\njournal_sha256 = "{journal}"\noutcome = "IDENTICAL"\n', encoding="utf-8")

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

    def both_forms(self):
        """The segment, then the package as it is committed, with a stand-in for the comparison."""
        yield "segment"
        shutil.rmtree(self.root)
        shutil.copytree(self.committed, self.root)
        self.checker()
        yield "encoded"

    def test_a_release_must_exist_and_have_replayed_this_journal(self) -> None:
        self.review(release="v9.9.9")
        self.assertEqual(videos.load(), [], "a well-formed name is not a release")
        self.review()
        self.assertEqual(len(videos.load()), 1)
        record = self.root / "replay.toml"
        text = record.read_text(encoding="utf-8")
        for other in [text.replace("IDENTICAL", "DIVERGENT"), text.replace("v0.1.0", "v0.2.0"),
                      re.sub(r'journal_sha256 = "..', 'journal_sha256 = "zz', text), ""]:
            record.write_text(other, encoding="utf-8")
            self.assertIn("No replay", " ".join(self.gaps()))
        record.unlink()
        self.assertEqual(videos.load(), [])

    def test_the_release_is_a_tag_of_the_repository(self) -> None:
        self.assertFalse(self.really_released("v9.9.9"))
        for name in ["", "main", "v1.0.0; true", "--help", "v1.0"]:
            self.assertFalse(self.really_released(name))

    def test_a_shallow_checkout_knows_a_release_only_after_its_tags_are_fetched(self) -> None:
        """With the fetch that the site workflow runs, on a repository with a tag and on one without."""
        def git(where: Path, *args: str) -> None:
            who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
            run = subprocess.run(["git", *who, *args], cwd=where, capture_output=True, text=True, timeout=60)
            self.assertEqual(run.returncode, 0, run.stderr)

        workflow = (ROOT / ".github/workflows/site.yml").read_text(encoding="utf-8")
        fetch = re.search(r"run: git (fetch .*refs/tags.*)", workflow).group(1).replace("'", "").split()
        for tagged in [True, False]:
            origin, clone = self.tmp / f"origin-{tagged}", self.tmp / f"clone-{tagged}"
            origin.mkdir()
            git(origin, "init", "-q")
            git(origin, "commit", "-q", "--allow-empty", "-m", "a")
            if tagged:
                git(origin, "tag", "v0.1.0")
            git(origin, "commit", "-q", "--allow-empty", "-m", "b")
            git(self.tmp, "clone", "-q", "--depth", "1", "--no-tags", origin.as_uri(), str(clone))
            self.assertFalse(self.really_released("v0.1.0", clone))
            git(clone, *fetch)
            self.assertEqual(self.really_released("v0.1.0", clone), tagged)
            self.assertFalse(self.really_released("v0.2.0", clone))

    def test_the_page_can_only_show_numbers_of_the_recording(self) -> None:
        """Forgeries that a renewed review would cover: the journal itself has to refuse them."""
        journal, track = self.root / "journal/entries.jsonl", self.root / "viewtrack/animation.json"
        record = next((self.root / "segments").glob("*.segment.json"))
        files = [journal, track, self.root / "about.json", self.root / "video.md", self.root / "edit.toml"]
        kept = {f: f.read_bytes() for f in files}

        def forged(change) -> str:
            for f, data in kept.items():
                f.write_bytes(data)
            change()
            (self.root / "about.json").write_text(json.dumps(videos.about(track, record)), encoding="utf-8")
            manifest = self.root / "video.md"
            manifest.write_text(re.sub(r"journal_sha256: .*", f"journal_sha256: {sha(journal)}",
                                       manifest.read_text(encoding="utf-8")), encoding="utf-8")
            self.review()
            self.assertEqual(videos.load(), [])
            return " ".join(self.gaps())

        def smaller() -> None:
            old = sha(track)
            track.write_bytes(kept[track].replace(b'"count":"59"', b'"count":"0"'))
            self.assertNotEqual(sha(track), old)
            journal.write_bytes(kept[journal].replace(old.encode(), sha(track).encode()))

        self.assertIn("header commits to", forged(smaller))

        def rehashed(edit) -> None:
            """As above by somebody who also recomputes every commitment, hash and link."""
            entries = self.entries()
            edit(entries)
            self.journaled(entries)

        def another_animation() -> None:
            track.write_bytes(kept[track].replace(b'"count":"59"', b'"count":"0"'))

            def add(entries: list) -> None:
                found = next(e for e in entries if e["header"]["command"]["id"] == "capture.render_animation")
                x = videos.read_canonical(videos.canonical(found))
                body = x["payload"]["events"][0]["body"]
                body["manifest_digest"], body["recording_id"] = f"sha256:{sha(track)}", "another"
                entries.append(x)
            rehashed(add)

        self.assertIn("one recording", forged(another_animation))
        rehashed_only = forged(lambda: (self.root / "edit.toml").write_bytes(
            kept[self.root / "edit.toml"].replace(b"start_s = 0", b"start_s = 3")))
        self.assertIn("whole segment", rehashed_only)

    def test_a_file_from_the_separate_encoder_needs_a_fitting_record(self) -> None:
        record, right = self.encoded()
        self.checker()
        record.write_text(json.dumps(right), encoding="utf-8")
        self.review()
        self.assertEqual(videos.load(), [])
        self.assertIn("a video of its own", " ".join(self.gaps()), "this journal attached another file")
        self.without_video()
        self.review()
        shown = videos.load()
        self.assertEqual([v["slug"] for v in shown], [SLUG])
        page = dict(videos.pages(shown, plain_page, lambda *a: "", {}))[f"/videos/{SLUG}/"]
        self.assertIn("Every frame comes from Metrology Maven", page)
        self.assertIn("rav1e 0.8.1, a separate tool", page)
        self.assertIn("compared with them", page)
        self.assertNotIn("the recorded segment, and the camera", page)
        for part, key, value in [
                ("encoder", "name", "ffmpeg"), ("encoder", "version", "0.8.2"), ("output", "sha256", "sha256:" + "0" * 64),
                ("output", "bytes", 5), ("reference", "sha256", "sha256:" + "0" * 64), ("reference", "bytes", 5), ("input", "manifest", "sha256:" + "0" * 64), ("input", "frame_count", FRAMES - 1),
                ("input", "frames_sha256", "sha256:" + "0" * 64), ("compared", "min_psnr_db", "39.99"),
                ("compared", "min_psnr_db", "inf"), ("compared", "min_psnr_db", 45.1),
                ("compared", "worst_blocks", {"brightness_8x8": "6.00", "brightness_4x4": "15.00", "colour_8x8": "8.01"}),
                ("compared", "worst_blocks", {"brightness_8x8": "6.00"}), ("compared", "worst_blocks", None),
                ("compared", "limit_blocks", {}), ("compared", "decoder", "none"),
                ("input", "fps", 30), ("input", "fps", True), ("input", "fps", 7.5), ("input", "fps", 1000)]:
            wrong = json.loads(json.dumps(right))
            wrong[part][key] = value
            record.write_text(json.dumps(wrong), encoding="utf-8")
            self.review()
            self.assertEqual(videos.load(), [], (part, key, value))
        for broken in ["{}", "[]", "1", "{"]:
            record.write_text(broken, encoding="utf-8")
            self.review()
            self.assertEqual(videos.load(), [])
            videos.DRAFTS = True
            videos.pages(videos.load(), plain_page, lambda *a: "", {})
            videos.DRAFTS = False

    def encoded(self) -> tuple[Path, dict]:
        """An invented record: every number in it is plausible, and nobody compared anything."""
        media, track = self.root / "media.webm", self.root / "viewtrack/animation.json"
        shown = json.loads(track.read_text(encoding="utf-8"))
        shutil.rmtree(self.root / "segments")
        record = self.root / "encoding.json"
        small = self.root / "reference.png"
        small.write_bytes(b"small pictures")
        right = {
            "format": "video-encoding@3",
            "encoder": {"name": "rav1e", "version": "0.8.1", "quantizer": 60},
            "input": {"manifest": f"sha256:{sha(track)}", "frame_count": FRAMES, "fps": FPS,
                      "frames_sha256": videos.digest("\n".join(f["image"] for f in shown["frames"]).encode())},
            "output": {"sha256": f"sha256:{sha(media)}", "bytes": media.stat().st_size},
            "reference": {"sha256": f"sha256:{sha(small)}", "bytes": small.stat().st_size},
            "compared": {"decoder": "dav1d 1.4.1", "min_psnr_db": "45.10", "mean_psnr_db": "47.00",
                         "worst_blocks": {"brightness_8x8": "6.00", "brightness_4x4": "15.00", "colour_8x8": "3.00"},
                         **videos.LIMITS},
        }
        record.write_text(json.dumps(right), encoding="utf-8")
        return record, right

    def test_an_invented_record_does_not_take_the_place_of_a_comparison(self) -> None:
        self.encoded()
        self.without_video()
        self.review()

        def stops(why: str) -> None:
            with self.assertRaises(SystemExit) as stop:
                videos.load()
            self.assertIn(why, str(stop.exception))
            self.assertIn(why, " ".join(self.gaps()), "a draft says it")

        stops("were not compared in this build")
        self.checker()
        self.assertEqual([v["slug"] for v in videos.load()], [SLUG])
        self.assertEqual(self.called, [
            "/a/fid-outreach", "video-package", "--package", str(self.root), "--roster", str(videos.ROSTER),
            "--author", "claude-code", "--decoder", "/a/dav1d", "--json"])
        for status, report in [(1, {}), (2, {}), (0, {"ok": False}), (0, {"compared": None}), (0, {"compared": "full"}),
                               (0, {"findings": [{"code": "picture_mismatch", "file": "edit.toml"}]})]:
            self.checker(status, **report)
            stops("did not succeed")
        self.checker()
        for name in videos.CHECKERS:
            kept = os.environ.pop(name)
            stops("were not compared in this build")
            os.environ[name] = kept
        self.checker(out=b"{")
        stops("could not be compared")

        def fails() -> None:
            raise FileNotFoundError
        self.checker(does=fails)
        stops("could not be compared")

        def changes() -> None:
            with (self.root / "captions.vtt").open("a", encoding="utf-8") as f:
                f.write("x")
        self.checker(does=changes)
        with self.assertRaises(SystemExit) as stop:
            videos.load()
        self.assertIn("changed while", str(stop.exception))

    def test_the_real_program_takes_the_committed_film_and_refuses_an_invented_one(self) -> None:
        """With the programs of the build, where they are there: for the site they have to be."""
        if not all(self.programs.values()):
            self.assertNotEqual(os.environ.get("FID_REQUIRE_VIDEO_CHECK"), "1", "the site build has to name both")
            self.skipTest(f"{' and '.join(videos.CHECKERS)} are not set")
        invented = self.root
        self.root = videos.VIDEOS / "as-committed"
        shutil.copytree(self.committed, self.root)
        self.review()
        os.environ.update(self.programs)
        self.assertEqual([v["slug"] for v in videos.load()], ["as-committed"])
        shutil.rmtree(self.root)
        self.root = invented
        record, right = self.encoded()
        self.without_video()
        # Small pictures of the right form, 192 by 108 cells twice for every frame, all grey.
        rows = zlib.compress((b"\0" + b"\x80" * 384 * 3) * 108 * FRAMES)
        chunks = [(b"IHDR", struct.pack(">IIBBBBB", 384, 108 * FRAMES, 8, 2, 0, 0, 0)), (b"IDAT", rows), (b"IEND", b"")]
        small = b"\x89PNG\r\n\x1a\n" + b"".join(
            struct.pack(">I", len(d)) + kind + d + struct.pack(">I", zlib.crc32(kind + d)) for kind, d in chunks)
        (self.root / "reference.png").write_bytes(small)
        right["reference"] = {"sha256": videos.digest(small), "bytes": len(small)}
        record.write_text(json.dumps(right), encoding="utf-8")
        self.review()
        with self.assertRaises(SystemExit) as stop:
            videos.load()
        self.assertIn("picture_mismatch", str(stop.exception))

    def test_the_workflow_names_the_programs_before_it_builds(self) -> None:
        workflow = (ROOT / ".github/workflows/site.yml").read_text(encoding="utf-8")
        build = workflow.index("run: python site/build.py")
        for name in videos.CHECKERS:
            self.assertRegex(workflow[:build], rf'echo "{name}=.+" >> "\$GITHUB_ENV"')

    def test_a_deploy_needs_the_programs_only_for_a_released_video(self) -> None:
        self.assertEqual(videos.due(), [])
        self.review()
        self.assertEqual(videos.due(), [self.root.name])
        # Such a video still stops the build when the programs are not there.
        workflow = (ROOT / ".github/workflows/site.yml").read_text(encoding="utf-8")
        self.assertLess(workflow.index("site/videos.py --due"), workflow.index("steps.videos.outputs.compare != 'no'"))
        self.assertIn('[ "$DEPLOYS" = true ] && [ -z "$due" ]; then compare=no; else compare=yes', workflow)

    def without_video(self) -> None:
        """The journal as a build without an encoder writes it: the same frames and no segment."""
        entries = self.entries()[:-1]
        payload = entries[-1]["payload"]
        del payload["args"]["video_fps"]
        body = payload["events"][0]["body"]
        del body["segments"], body["recording_id"]
        self.journaled(entries)

    def test_a_payload_is_left_out_only_when_it_is_too_large(self) -> None:
        journal = self.root / "journal/entries.jsonl"
        fields, _ = videos.front((self.root / "video.md").read_text(encoding="utf-8"))
        entries = [videos.read_canonical(x) for x in journal.read_text(encoding="utf-8").splitlines()]
        self.assertEqual(videos.journal_faults(entries), [])
        self.assertIn("1 (import.mesh_3mf), 2 (import.mesh_3mf)", videos.left_out(self.root, fields))
        for i in (2, 3, 4):
            kept = entries[i].pop("payload")
            self.assertIn("does not say why", " ".join(videos.journal_faults(entries)))
            for size in ["1048576", "10", "2000000"]:
                entries[i]["payload_omitted"] = {"bytes": videos.Number(size), "sha256": "sha256:" + "0" * 64}
                self.assertIn("does not say why", " ".join(videos.journal_faults(entries)))
            del entries[i]["payload_omitted"]
            entries[i]["payload"] = kept

    def test_records_have_known_keys_only_and_nothing_hides_in_the_package(self) -> None:
        self.review()
        replay = self.root / "replay.toml"
        text = replay.read_text(encoding="utf-8")
        replay.write_text(text + 'note = "partly"\n', encoding="utf-8")
        self.assertIn("No replay", " ".join(self.gaps()))
        replay.write_text(text, encoding="utf-8")
        self.assertEqual(len(videos.load()), 1)
        (self.root / "source/__pycache__").mkdir()
        self.assertEqual(videos.load(), [])
        self.assertIn("not listed", " ".join(self.gaps()))

    def test_a_field_has_one_spelling_and_the_text_is_reviewed(self) -> None:
        manifest = self.root / "video.md"
        text = manifest.read_text(encoding="utf-8")
        self.review()
        manifest.write_text(manifest.read_text(encoding="utf-8") + "\nverified_release: Certified.\n", encoding="utf-8")
        self.assertEqual(videos.load(), [], "text added after the review")
        for line in [" verified_release: v0.1.0", "Author: x", "author: second", "no colon"]:
            with self.assertRaises(ValueError):
                videos.front(text.replace("kind: video\n", f"kind: video\n{line}\n"))
        manifest.write_text(text.replace("author: claude-code", "author: Reviewer-A"), encoding="utf-8")
        self.review()
        self.assertEqual(videos.load(), [], "the author in other letters")

    def test_a_video_of_several_results_has_a_titled_table_for_each(self) -> None:
        """Made from the recorded manifest by splitting it, since no such video is recorded yet."""
        track = self.root / "viewtrack/animation.json"
        record = next((self.root / "segments").glob("*.segment.json"))
        shown = json.loads(track.read_text(encoding="utf-8"))
        result = {k: shown.pop(k) for k in ["legend", "field_digest", "colormap_digest"]}
        other = json.loads(json.dumps(result))
        other["legend"]["rows"][0]["count"] = "26319"

        def about(split: list[tuple[int, int]]) -> dict:
            shown["parts"] = [{**r, "first_frame": a, "frame_count": n} for (a, n), r in zip(split, [other, result])]
            track.write_text(json.dumps(shown), encoding="utf-8")
            return videos.about(track, record)

        a = about([(0, 90), (90, 90)])
        titles = {"part_titles": "Before alignment | After alignment"}
        text = "".join(videos.table(t, p, a["fps"]) for t, p in videos.parts(titles, a))
        order = [text.index(x) for x in ["Before alignment, 0 to 6 s", "26,319", "After alignment, 6 to 12 s", ">59<"]]
        self.assertEqual(order, sorted(order))
        for wrong in ["", "Only one", "One | ", "One | Two | Three"]:
            with self.assertRaises(ValueError):
                videos.parts({"part_titles": wrong}, a)
        for split in [[(0, 90), (91, 89)], [(0, 90), (90, 89)], [(0, 180), (180, 0)]]:
            with self.assertRaises(ValueError):
                about(split)

    def test_an_author_is_required(self) -> None:
        manifest = self.root / "video.md"
        text = manifest.read_text(encoding="utf-8")
        for line in ["", "author:\n"]:
            manifest.write_text(re.sub(r"(?m)^author:.*\n", line, text), encoding="utf-8")
            self.review()
            self.assertEqual(videos.load(), [])
            self.assertIn("no author", " ".join(self.gaps()))

    def really_released(self, tag: str, repository: Path | None = None) -> bool:
        import importlib.util
        spec = importlib.util.spec_from_file_location("videos_as_built", ROOT / "site/videos.py")
        fresh = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(fresh)
        fresh.REPOSITORY = repository or fresh.REPOSITORY
        return fresh.released(tag)

    def test_the_package_as_committed_has_only_gaps_that_a_person_closes(self) -> None:
        fields, _ = videos.front((self.committed / "video.md").read_text(encoding="utf-8"))
        self.assertEqual(videos.inconsistent(self.committed, fields), [])

    def test_no_file_can_change_after_the_review(self) -> None:
        """Every file in turn, in both forms."""
        for form in self.both_forms():
            with self.subTest(form):
                self.review()
                for f in videos.members(self.root):
                    name = f.relative_to(self.root).as_posix()
                    if name in ("caption-review.toml", "replay.toml"):
                        continue
                    kept = f.read_bytes()
                    for damage in [lambda: f.write_bytes(kept + b"\n"), f.unlink]:
                        damage()
                        self.assertEqual(videos.load(), [], name)
                        f.write_bytes(kept)
                self.assertEqual(len(videos.load()), 1)

    def test_a_review_does_not_make_wrong_files_right(self) -> None:
        """With the review renewed for the files that others describe."""
        self.review()
        extra = self.root / "source/extra.txt"
        extra.write_text("x", encoding="utf-8")
        self.assertEqual(videos.load(), [], "a file that nobody reviewed")
        extra.unlink()
        self.assertEqual(len(videos.load()), 1)

        def renewed(f: Path, change, word: str) -> None:
            kept = f.read_bytes()
            f.write_bytes(change(kept))
            self.review()
            self.assertEqual(videos.load(), [], "a review does not make wrong files right")
            self.assertIn(word, " ".join(self.gaps()))
            f.write_bytes(kept)

        renewed(self.root / "media.webm", lambda _: b"junk", "not the file that the edit list names")
        renewed(self.root / "about.json", lambda b: b.replace(b'"count": "59"', b'"count": "58"'), "about.json")
        renewed(self.root / "poster.png", lambda b: b + b"x", "poster")
        renewed(self.root / "viewtrack/animation.json", lambda b: b.replace(b'"59"', b'"58"'), "frame manifest")
        shutil.rmtree(self.root / "segments")
        self.review()
        self.assertEqual(videos.load(), [])

    def test_drafts_are_built_outside_the_folder_that_is_deployed(self) -> None:
        code = "import sys; sys.path.insert(0, 'site'); import build; print(build.DIST.name)"
        for value, folder in [("1", "dist-draft"), ("", "dist")]:
            run = subprocess.run([sys.executable, "-c", code], cwd=ROOT, env={**os.environ, "SITE_DRAFTS": value},
                                 capture_output=True, text=True, timeout=120)
            self.assertEqual(run.stdout.strip(), folder, run.stderr)
        deployed = tomllib.loads((ROOT / "site/wrangler.toml").read_text(encoding="utf-8"))["assets"]["directory"]
        self.assertEqual(deployed, "dist")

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
        for form in self.both_forms():
            with self.subTest(form):
                self.player_is_local_captioned_and_quiet()

    def player_is_local_captioned_and_quiet(self) -> None:
        self.review()
        fcf = lambda *a: ""  # noqa: E731
        shown = videos.load()
        for text in [videos.slot(shown, fcf), *dict(videos.pages(shown, plain_page, fcf, {})).values()]:
            self.assertNotIn("Draft", text)
            for url in re.findall(r'(?:src|poster|href)="([^"]+)"', text):
                self.assertTrue(url.startswith(("/videos/", "#transcript")), url)
            self.assertNotRegex(text, r"autoplay|<script|style=|https?://")
        page = dict(videos.pages(shown, plain_page, fcf, {}))[f"/videos/{SLUG}/"]
        for part in [" controls ", " muted ", 'poster="', 'kind="captions" default', "Transcript", "Synthetic part",
                     "entries.jsonl", "package.zip"]:
            self.assertIn(part, page)

    def test_staged_files_are_the_package_and_the_zip_repeats(self) -> None:
        for form in self.both_forms():
            with self.subTest(form):
                self.staged_files_are_the_package_and_the_zip_repeats()

    def staged_files_are_the_package_and_the_zip_repeats(self) -> None:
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
  const env = { ASSETS: { fetch: async () => new Response(method === "HEAD" ? null : bytes, { headers: { "content-type": type, etag: '"a"' } }) } };
  const r = await worker.fetch(new Request("http://x/v", { headers, method }), env);
  const b = new Uint8Array(await r.arrayBuffer());
  return [r.status, r.headers.get("content-range"), b.length, b.length ? b[0] : -1, r.headers.has("content-security-policy")].join(" ");
};
const v = "video/webm";
for (const line of [
  await ask(v), await ask(v, { range: "bytes=0-1" }), await ask(v, { range: "bytes=90-" }),
  await ask(v, { range: "bytes=-5" }), await ask(v, { range: "bytes=95-900" }), await ask(v, { range: "bytes=100-" }),
  await ask(v, { range: "bytes=9-3" }), await ask(v, { range: "bytes=0-1,5-6" }),
  await ask(v, { range: "bytes=0-1", "if-range": '"b"' }), await ask(v, { range: "bytes=0-1", "if-range": '"a"' }),
  await ask(v, { range: "bytes=0-1", "if-range": 'W/"a"' }), await ask("text/html", { range: "bytes=0-1" }),
]) console.log(line);
"""
        (worker.parent / "ask.mjs").write_text(script, encoding="utf-8")
        run = subprocess.run([node, "ask.mjs"], cwd=worker.parent, capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.splitlines(), [
            "200  100 0 true", "206 bytes 0-1/100 2 0 true", "206 bytes 90-99/100 10 90 true",
            "206 bytes 95-99/100 5 95 true", "206 bytes 95-99/100 5 95 true", "416 bytes */100 0 -1 true",
            "200  100 0 true", "200  100 0 true", "200  100 0 true", "206 bytes 0-1/100 2 0 true",
            "200  100 0 true", "200  100 0 true"])

    def tmp_worker(self) -> str:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        return tmp.name


if __name__ == "__main__":
    unittest.main()
