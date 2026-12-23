# Parts whose picture takes long

Four bodies made for this project with `make_draw.py` (CadQuery 2.8.0 with Open CASCADE 7.9). All are valid solids in Open CASCADE. The window turns a body into triangles to draw it (`fid_geo_cad::tess::tessellate`); these are the times and the faces that are missing.

Measured on 2026-12-23 with an optimised build on 4 cores, chordal tolerance 0.0002 of the size of the body, 0.2 rad, with the mesher of commit 21d47c85d. Times vary by about a fifth between runs.

| File | Body | Faces | Picture | Of that one face | Faces without triangles |
|---|---|---|---|---|---|
| `plate.stp` | plate with 126 countersunk holes and 9 pockets | 339 | 16 s | 15.7 s | the planes `#213` (136 loops) and `#6719` (127 loops): `max_work` |
| `splines.stp` | 60 columns whose outlines are closed splines | 128 | 15 to 19 s | 15.2 s | the plane `#137` (61 loops): `max_work` |
| `bosses.stp` | 16 bosses with a hole, four long holes across | 118 | 11 s | 8.2 s | none; the slow one is the plane with 17 loops |
| `fins.stp` | 32 fins with rounded edges and 20 holes | 250 | 2 s | 1.6 s | the plane `#452` (53 loops): `SelfIntersectingBoundary` |

So the time is not spent on many faces but on one plane with many holes: it grows much faster than the number of its loops, and from about 60 loops on the work limit ends it after 15 s without a triangle. The import (`import.cad_step@1`), the curves in the surfaces (0.06 to 0.4 s), the edges (up to 0.9 s with splines) and the refinement (up to 3 s in all threads together) are small beside it. All other faces of `plate.stp` need 0.01 s or less each.
