# Package of the video "Scan compared with nominal"

| File | What it is |
|---|---|
| `video.md` | Content manifest and page text |
| `media.webm` | The published video: a byte-for-byte copy of the recorded segment |
| `segments/<sha256>.webm`, `.segment.json` | The segment the journal attaches, and its manifest |
| `edit.toml` | Edit list: one cut, the whole segment |
| `poster.png` | Frame 75, counted from 0, as the software stored it |
| `captions.vtt`, `transcript.txt` | Captions and transcript, written by an agent, review pending |
| `journal/entries.jsonl` | The project journal, one entry per line. A payload over 1 MiB is named by its digest |
| `viewtrack/animation.json` | The camera and the image digest of every frame. A turntable has no sampled view track; this manifest takes its place |
| `about.json` | The part of that manifest that the page shows |
| `source/` | The part, the scan, their generator with the known errors, the commands that were run with their answers, and an independent check of every distance and of the counts |

To run it again, see the head of `source/run.py`. In a new project the numbers and the colours come out the
same on the same graphics adapter and driver. The frames are not the same files: the software draws new IDs, and
the last lines of the legend of this version print digests that depend on them. `fid` has no command yet that
replays a journal with its recorded IDs (`fid journal replay-exact` is specified, not built).

The film in this package was recorded with an earlier form of `source/run.py`: 300 frames at 30 fps on the dark
ground that the software had then, encoded by an AV1 encoder that has since been taken out of the software
(decision D-073; its source is in commit 66e560c50). `source/commands.jsonl` has the exact commands. The
recorded command with `video_fps` is refused by a build without that encoder.

`source/run.py` as it is now makes other pictures: 240 frames on light grey, for a film of 10 s at 24 fps, in
the colours of the present software. `source/record.py` runs it and encodes the film with `tools/video-encode`.
