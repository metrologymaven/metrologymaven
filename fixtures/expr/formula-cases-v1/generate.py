"""Project-authored, CC-BY-4.0. Independent high-precision SI result oracle."""
from decimal import Decimal, localcontext
from pathlib import Path
import struct

rows = []
with localcontext() as ctx:
    ctx.prec = 100
    for i in range(1, 121):
        a, b = Decimal(i) / 8, Decimal(i % 13 + 1) / 4
        kind = ("sum", "ratio", "hypot", "root", "mean", "product")[i % 6]
        y = {"sum": a+b, "ratio": a/b, "hypot": (a*a+b*b).sqrt(), "root": (a*b).sqrt(),
             "mean": (a+b)/2, "product": a*b}[kind]
        rows.append(f"{kind} {a} {b} {struct.pack('>d',float(y)).hex()}")
Path(__file__).with_name("cases.txt").write_text("\n".join(rows)+"\n",encoding="ascii", newline="\n")
