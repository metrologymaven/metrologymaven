# Package of the video "Scan compared with nominal"

| File | What it is |
|---|---|
| `video.md` | Content manifest and page text |
| `media.webm` | The film: 180 frames at 15 per second, compressed by `tools/video-encode` from the exported frames |
| `encoding.json` | What that tool did, with the digests of the film and of the frames, and what its comparison found |
| `reference.png` | A small picture of every frame, made in the same run. The site build compares the film with it |
| `edit.toml` | Edit list: one cut, the whole film |
| `poster.png` | Frame 45, counted from 0, as the software stored it |
| `captions.vtt`, `transcript.txt` | Captions and transcript, written by an agent, review by a person pending |
| `journal/entries.jsonl` | The project journal, one entry per line. A payload over 1 MiB is named by its digest |
| `viewtrack/animation.json` | The camera and the image digest of every frame. A turntable has no sampled view track; this manifest takes its place |
| `about.json` | The part of that manifest that the page shows |
| `source/` | The part, the scan, their generator with the known errors, the commands that were run with their answers, and an independent check of every distance and of the counts |

`source/record.py` made the film and all the records in one run; its head says how to run it again. The texts were
written afterwards. In a new project the numbers come out the same.
With the software of commit f2838c8f9 so do the frames, on the same graphics adapter and driver; later versions
draw another legend and bring the part nearer. The software draws new IDs, so the journal and the digests that
depend on them differ. The bytes of the film may differ on another computer.

`source/make_step.py` writes the part as a STEP file. This video does not use it.
