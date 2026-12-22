# Bracket views

Synthetic project data for `RPT.MODEL.BLOCKS.VIEW`, by the Metrology Maven
contributors, licensed under CC BY 4.0. Both views show the same drilled
angle bracket. V1 is an oblique view. V2 is a front elevation.

Each JSON file is a test container for one saved view and three CAS objects.
The project and view fields are UUIDv7 identifiers. The name and caption
are untrusted text. The digests cover the following exact bytes.

| Digest field | CAS object |
| --- | --- |
| `view_digest` | UTF-8 bytes of the decoded `view_json` string, the canonical ViewState payload |
| `snapshot` | PNG bytes decoded from `png_hex` |
| `manifest` | UTF-8 bytes of the decoded `manifest_json` string |

The generator reuses the independent VIZ.VIEW.STATE builder in
`fixtures/viz/viewstate-samples`. The NamedView ID and name refer to the
state by its SHA-256 digest as specified by VIZ.VIEW.NAMED.STORE.

The VIZ headless screenshot builder and a published VIZ.CAPTURE.SHOT
manifest schema were unavailable when these fixtures were authored.
The generator renders 176 × 144 RGB illustrations with a CPU ray caster.
Its test manifest binds the project, view, state and image to the canonical
JSON digests of the script's `SCENE` and `RENDERER` descriptions. The
latter stands in for a kernel manifest. The manifest and outer test
container are fixture conventions only. These tests exercise report
references and digest integrity. They do not establish VIZ rendering,
capture or restore compatibility.

Run `python -B fixtures/rpt/model/bracket_views/make_fixtures.py --check`
from the repository root to reproduce and compare both files. Omit
`--check` to regenerate them. PNG compression uses zlib at level 9.
