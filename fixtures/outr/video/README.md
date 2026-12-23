# Synthetic recording fixtures

These CC-BY-4.0 fixtures exercise edit lists, caption review and video packaging. WebM files contain short stand-in bytes. The journal uses the compact attachment projection. Image and video decoding are outside these checks.

The `edl-` cases share three journal attachments, a title and two cuts. The `cap-` and `pkg-` cases use a two-second title, four ten-second cuts and twelve cues. In negative caption cases, the reviewer digests match the altered text so the timing and transcript failures are isolated. The two content status files refer to `pkg-ok/video.md`.

`edl-encoded` is a real file: 24 small frames in `edl-encoded-frames`, encoded by `tools/video-encode`. `make_encoded.py` makes both, and its `check` tries the comparison with files made of other frames (REC AC-8). The automatic tests use `compare-stub.rs` and `decoder-stub.rs` in place of the real programs.
