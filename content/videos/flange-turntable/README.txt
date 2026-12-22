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

To run it again, see the head of `source/run.py`. The video was encoded by the AV1 encoder
whose source is in commit 66e560c50. It has since been taken out (decision D-073). Without an encoder, run it with `--fps 0`: the frames and
all numbers come out the same, only the WebM file is missing. Frames are the same bytes on the same adapter and
driver; on another graphics adapter they may differ slightly.
