"""Analytic mask for an eight-vertex station at integer pixel centres.
The .csv rows hold world x,y,z in metres, then the independent expected pixel centre.
The 24 rows in golden.txt are the inclusive pixel run lengths per scan line.
"""
from math import sqrt

quarter = 1.2 * 12 / sqrt(2)


def covered(x, y):
    a, b = sorted([abs(x), abs(y)])
    return b < 12 + (quarter - 12) * a / quarter


for j in range(24):
    print(sum(covered(i - 11.5, j - 11.5) for i in range(24)))
