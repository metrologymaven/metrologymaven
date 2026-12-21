# Colour-map probes

The 100 by 100 lattice spans 2.97 m along each screen axis. Its row-major
index i gives the signed deviation (i − 5000) / 8,000,000 m. Every 137th
point has no nominal match. The 500 probes use indices (i × 37) mod 10000.

The continuous regression uses a ±0.0004 m range. A point one binary64 ULP
above the upper edge rounds to 0.00039999998989515007 in binary32. Its
kernel bin still selects the hatched end colour.
