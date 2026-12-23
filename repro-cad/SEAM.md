# A corner on the seam of a spline wall

For R1 to R3 and L1 of the review of 3cdf96672..1699fd62f. Read README.md first. The runner has the mode `sg` more than before, so build it anew. These scripts take two programs from this folder under fixed names: `so` (before) and `sn` (after). Set `PYTHONPATH=py`.

The set `ex` (out/c_ex.json) has three shapes, each with five ways to write the trims: `Cloft_5_6` (tooth 18°, lofted), `Ccut_5_2` (tooth 1.5°, two slanted planes), `Cext_5_1` (notch 0.3°, extruded). With 3cdf96672 as `so` and 1699fd62f as `sn`:

- `python py/aim.py ex loft Tapart 400` (R1): feet on the vertex of the seam. 16 of 106 wrong, all reported as `edge`. For the kinds ext, two, tilt and loft only: for others the script knows no side and calls every point wrong.
- `python py/lag.py ex` (R2): trims that run 0 to 20 µm off along the seam. 0 of 120 wrong up to 0.5 µm, 11 at 2 µm, 12 at 5 and 20 µm.
- `python py/csecj.py so sn ex` (all): the side against OCCT and the curve. `still WRONG` is what the repair has to bring to 0, `still dist` belongs to bodies that the validator refuses (`same`).

More bodies: `python py/csec.py 5 24 120` writes the set `5` with all kinds, which takes long. Then `python py/chalf.py 5 5h ext` cuts closed walls into two faces (R3; judge with `csecj.py so sn 5h`), `python py/gapend.py 5` sets the ends apart (L1), and `python py/xsec.py 5` followed by `python py/kseam.py 5` puts a knife on the seam.
