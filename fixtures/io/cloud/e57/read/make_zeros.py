#!/usr/bin/env python3
"""Writes zeros_pye57.e57 with pye57 0.5.0 (libE57), a writer that is not ours: python make_zeros.py FILE.

libE57 leaves the text of an element out when its value is zero, here in the pose and in the bounds. The
file has new identifiers each time, so it is not compared with what this script writes.
"""

import sys

import numpy as np
import pye57

e = pye57.E57(sys.argv[1], mode="w")
p = np.array([[0, 0, 0], [1.5, 0, 0], [0, 2.25, -0.5]])
columns = {f"cartesian{a}": p[:, k] for k, a in enumerate("XYZ")}
e.write_scan_raw({**columns, "intensity": np.array([0.0, 0.5, 1.0])}, name="hall")
e.close()
