# Parts whose picture takes long

Four bodies made for this project with `make_draw.py` (CadQuery 2.8.0 with Open CASCADE 7.9). All are valid solids in Open CASCADE. The files are together 4.5 MB and therefore not in the repository. The window turns a body into triangles to draw it (`fid_geo_cad::tess::tessellate`); these are the times and the faces that are missing.

Measured on 2026-12-23 with an optimised build on 4 cores, chordal tolerance 0.0002 of the size of the body, 0.2 rad, with the mesher of commit 21d47c85d. Times vary by about a fifth between runs.

| File | Body | Faces | Picture | Of that one face | Faces without triangles |
|---|---|---|---|---|---|
| `plate.stp` | plate with 126 countersunk holes and 9 pockets | 339 | 16 s | 15.7 s | the planes `#213` (136 loops) and `#6719` (127 loops): `max_work` |
| `splines.stp` | 60 columns whose outlines are closed splines | 128 | 15 to 19 s | 15.2 s | the plane `#137` (61 loops): `max_work` |
| `bosses.stp` | 16 bosses with a hole, four long holes across | 118 | 11 s | 8.2 s | none; the slow one is the plane with 17 loops |
| `fins.stp` | 32 fins with rounded edges and 20 holes | 250 | 2 s | 1.6 s | the plane `#452` (53 loops): `SelfIntersectingBoundary` |

So the time is not spent on many faces but on one plane with many holes: it grows much faster than the number of its loops, and from about 60 loops on the work limit ends it after 15 s without a triangle. The import (`import.cad_step@1`), the curves in the surfaces (0.06 to 0.4 s), the edges (up to 0.9 s with splines) and the refinement (up to 3 s in all threads together) are small beside it. All other faces of `plate.stp` need 0.01 s or less each.

## Making the files

    python3 -m venv /tmp/cq
    /tmp/cq/bin/pip install cadquery==2.8.0
    /tmp/cq/bin/python tools/real-parts/draw/make_draw.py /tmp/draw

It takes some ten seconds. The script sets the date in the header to a fixed one, so that the files are the same to the byte, and says for each whether it is the body that was measured. SHA-256:

| File | Digest |
|---|---|
| `plate.stp` | `3d5384b04aa30812d079df97b6b4f7397d96c266652ff3d32b4dd6fd0d67e967` |
| `splines.stp` | `50a085b587a9c15c19fd41c4d6e2bbd6678612672a0d8359e086000b4fdb3a45` |
| `bosses.stp` | `d4e18c5ab4f47b29c6e9596a3e0a4fc937111911504bc8138b1f625cd2bf0ce0` |
| `fins.stp` | `afe113f4a008b9fc7aa1ee44326722f03f8eec7a3deac0a614fcecb01f91e507` |

Another version of CadQuery or Open CASCADE can write other bytes for the same body. Then the times above are not to be compared to the last digit.
