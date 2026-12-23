# Tori with cut seams

Seven bodies made for this project with `../make_tori.py` (Open CASCADE 8.0.1.1.0): a torus with radii of 20 and 6 mm, whole and cut. Each has one torus face. Open CASCADE writes the two circles where the surface closes as seam edges; a cut across one of them leaves a part of that circle out.

| File | Cut | Area of the torus face in Open CASCADE | In this project at 9a7465ef9 |
|---|---|---|---|
| `whole.stp` | none | 4737.4101 mm2 | right |
| `half.stp` | half of the torus away | 2368.7051 mm2 | right |
| `drill_off.stp` | drill away from both circles | 4711.9008 mm2 | right |
| `slot_v0.stp` | slot where both seams cross | 4699.6250 mm2 | **954 mm2** |
| `slot_outer_away.stp` | slot across the outer circle, `v = 0` | 4699.6250 mm2 | **37 mm2** |
| `slot_top_u0.stp` | slot across the circle `u = 0` | 4699.7177 mm2 | **4003 mm2** |
| `drill.stp` | drill through the circle `u = 0` | 4711.9130 mm2 | **3696 mm2** |

The whole torus has 4 pi^2 20 6 = 4737.4101 mm2. The four wrong areas are the inside test of GEO.CAD.TOPO.TRIM taking the wrong side on a part of the face.

```sh
cargo build --release -p fid-io-step --example torus_faces
venv/bin/python -I tools/real-parts/torus_faces.py target/release/examples/torus_faces tools/real-parts/tori/*.stp
```

The 33 STEP files of NIST (see `../README.md`) have 365 torus faces in 20 files, none with a seam edge, and every area agrees with Open CASCADE to 0.06 %.
