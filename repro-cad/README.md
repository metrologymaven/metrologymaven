# Knife edges: points where `deviation` has the wrong side

For the repair of 3cdf96672. This folder belongs to no accepted state and is taken away again.

Python 3 with `numpy` and `cadquery-ocp` (tried with 2.5.5 and 7.9.3.1.1). Copy the folder to the root of a checkout, because the crates of `claude/mm-report` itself are older. Run everything from inside the folder. All bodies are generated; lengths in the output are mm, the value of `deviation` is in m.

Build the runner in each of the two checkouts and put both programs here under the names `before` and `after`:

    cd rv && cargo build --release && cp target/release/rv ../after

- `python py/strip.py before after gap.names`: points over a face beside an edge that stands off its faces, so that the edge is the nearest place. The truth is the solid classifier of OCCT.
- `python py/beside.py before after exact.names`: points whose foot is 0.1 to 0.6 µm beside the edge of an exact body. The truth is a vote of OCCT around the point.

With 488b7226d and 3cdf96672 the first gives 165 wrong signs in 4 bodies, the second 137 in 3 bodies and 127 newly silent points. After the repair there should be no `->WRONG`.

More bodies, written to `out/d_k11.names` (the file is written anew by each call; the bodies with a gap have names with G):

    python py/knife.py 11 12 240 cove slit two twoslit spl boss hole short
    GAP=1 python py/knife.py 11 12 240 cove slit two twoslit thr thrslit short boss hole

`rv inc d/NAME POINTS.bin` prints `Incid::signed`, the normals, `deviation` and `Method::Normal` for each point (three little-endian doubles, metres).
