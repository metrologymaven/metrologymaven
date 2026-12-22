# Record and publish an example video

This procedure is for a human recorder and a second person who reviews the captions. The command names describe the capture interfaces. Use a build that provides them. The outreach checks do not record or encode video.

## Record and export

1. Open a published example project using only sample data. Note the example dataset ID, release tag and author handle. Close other windows and check the frame for personal information.
2. Set the capture to 1920 × 1080 at 30 fps. Start with `capture.start_recording`, demonstrate the workflow, then use `capture.stop_recording`. Keep status, units and warnings visible.
3. Use `capture.export_media` with an approved local export root handle. Export the segments and manifests, view track and journal into that root. Keep the original exports intact. If a build cannot export any of these, stop before publication.
4. Stage a package in its own directory. Keep the view track under `viewtrack/` and the exported journal in `journal/entries.jsonl`. Use one canonical JSON object per line. A capture attachment identifies `capture.attach_segment` in `header.command.id`, version 1 in `header.command.major` and its digest in `payload.args.segment`. A compact export may carry `command` set to `capture.attach_segment@1` and `segment` directly. Place each unchanged WebM segment in `segments/<hex>.webm`, using the 64 lowercase digits of its SHA-256.

## What the site publishes today

`site/videos.py` accepts two forms. Either `media.webm` is one recorded segment, byte for byte, or it was made by `tools/video-encode` from the frames of one `capture.render_animation` without `video_fps`, and its record `encoding.json` and the small pictures of all frames, `reference.png`, are in the package instead of `segments/`. In both, `edit.toml` is one cut over the whole length that names the digest of `media.webm`. `fid-outreach video-package` accepts the second form only after a comparison. Run it with `--frames` (the exported frames) and `--compare` (the built `video-encode`) where you recorded: that compares whole pictures. Elsewhere, and in CI, `--decoder` (the path of `dav1d`) compares them with `reference.png`. That finds missing, added and exchanged frames and altered ones where the mean colour or the contrast of a cell changes by more than 3 of 255 steps. A cell has 10 by 10 pixels at 1920 by 1080 and never less than 8 by 8. A smaller change passes, and so does a wrong video with a `reference.png` made from the same wrong pictures. The site build has this comparison made itself, with the programs that `FID_OUTREACH` and `DAV1D` name, and stops when a video that is otherwise ready does not pass it. What `encoding.json` says never takes its place. The steps below for several cuts, titles and FFmpeg make a package that `fid-outreach` can check, but the site build withholds it. No build of the software can encode a segment at present ([D-073](../../decisions/D-073-av1-encoder-closure.md)).

## Choose the playback order

Write `edit.toml` in the package. Only cuts of journaled segments and plain title cards are allowed. Never add an overlay, an outside clip or a composited image. Replace the sample digest with a real attachment. Times are seconds from the start of each segment. Give each cut a positive duration and each title at most ten seconds.

```toml
version = 1

[[op]]
kind = "title"
text = "Inspect the sample plate"
duration_s = 2

[[op]]
kind = "cut"
segment = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
start_s = 0.5
end_s = 8.0
```

Run `fid-outreach video-edl --package PACKAGE --json`. Operation numbers start at one. Resolve every finding against the exported recording. The check verifies attachment membership and byte digests. It does not authenticate the journal chain or inspect encoded frames.

## Encode and caption

Use the external encoder **FFmpeg 7.1.1**, pinned for this procedure and installed separately. Trim each source to its listed interval, render plain titles for their listed durations and concatenate in edit order. Encode WebM with VP9 video at 1920 × 1080 and 30 fps and Opus audio as `media.webm`. Watch the result against the edit list from start to finish. A package can also carry `media.mp4` in place of WebM.

Write UTF-8 `captions.vtt` with a `WEBVTT` header, a blank line and cues separated by blank lines. Use `HH:MM:SS.mmm --> HH:MM:SS.mmm` followed by text. Cues must stay in order, never overlap and end within the edited duration. Copy the text in reading order to `transcript.txt`. Paragraph breaks are allowed. Keep each text file under 2 MB.

Have another person on the reviewer roster watch the result and check both files. Record their handle, date and the SHA-256 of the final bytes of each file in `caption-review.toml`. Any change to any file of the package requires a fresh review: `python site/videos.py SLUG` prints all three digests, `package_sha256` over every file except `caption-review.toml`, `replay.toml` and the `verified_release` line. Use one handle per line in the roster.

```toml
reviewer = "bob"
date = "2026-11-17"
captions_sha256 = "<64 lowercase hex digits>"
transcript_sha256 = "<64 lowercase hex digits>"
package_sha256 = "<64 lowercase hex digits>"
```

## The last steps, in this order

A new version of the software may draw a legend or place the camera in another way, and a changed file voids the review. So the order matters.

1. The owner looks at a preview and decides on its content. A preview is never published.
2. The release exists, as a tag of this repository.
3. Record the video again with the programs of that very release, in a project made with `fid project create-project`. Compare every number on screen with the preview.
4. Replay the exported journal on the same release (next section).
5. A person who is not the author watches the film and checks the captions and the transcript. Nothing in the package changes after that.
6. The owner says yes, and only then does it go online.

For `flange-turntable`, step 3 needs other numbers than the preview: `source/record.py ... --frames 144 --fps 12 --poster 36`. Since the software brings the part nearer, 180 frames make 5.85 MB, more than the site takes; 144 frames made 4.57 MB in a trial on 2026-12-22, with the same 12 seconds, the same numbers on screen and captions that still fit. Then change what the texts say of the film: "180 frames" in `video.md`, and "180 frames at 15 per second", "Frame 45" and the commit in `README.txt`.

The present `flange-turntable` is such a preview: later versions draw other frames, so its journal cannot replay as `IDENTICAL` on a release.

## Record the replay

**Not possible yet.** `fid` has no command that replays an exported journal, so no video can have this record, and the site publishes none. Record a sequence without `video_fps`: a journal that asks for video is refused by a build without an encoder.

When there is such a command, and the release exists as a tag of this repository, replay the exported journal on that release. Only if the outcome is `IDENTICAL`, add `verified_release` to `video.md` and write `replay.toml`. It has exactly these keys.

```toml
release = "v0.4.0"
journal_sha256 = "<64 lowercase hex digits>"
outcome = "IDENTICAL"
```

**What the checks cannot see.** `caption-review.toml` and `replay.toml` are statements that a person types. The site build checks that they name existing files, a person on the roster and an existing tag. It cannot check that the review or the replay took place. It also recomputes the hashes of the journal, which shows a change by accident or by hand, but not a journal that somebody rebuilt from the start with matching hashes. Whoever approves the pull request that adds these two files vouches for them.

## Check the package

Create `video.md` with a content manifest and a concise description. Set `kind: video`, `example_project`, `journal: journal/entries.jsonl`, `journal_sha256` (64 lowercase hex digits) and `verified_release`. For a collection, prefix the journal path with the package directory relative to the content root. Use package-relative media, poster and caption paths. Keep all assets on the project's own origin.

Run these commands with the paths, roster and author for this release. The first two checks print machine-readable findings. The last command consumes the release's content status file.

```sh
fid-outreach video-captions --package PACKAGE --roster roster.txt --author alice --json
fid-outreach video-package --package PACKAGE --roster roster.txt --author alice --json
fid-outreach video-embed --package PACKAGE --status content-status-v0.4.0.json --out embed.html
```

Apply the shared content publication and replay checks before posting. Place the generated figure on a page beside the media, captions and transcript so the relative paths resolve. If the replay is outdated, keep the marker visible.
