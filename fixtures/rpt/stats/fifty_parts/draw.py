#!/usr/bin/env python3
"""Draws the control charts of `answers/chart-*.json` as SVG. Every point and every line is a number of the
program's answer; nothing is computed here but the places on the paper."""
import json
import struct
from math import floor, log10

W, LEFT, RIGHT, PANEL, GAP, TOP = 900, 70, 110, 210, 60, 84
INK, MUTED, GRID, DATA, LIMIT, SIGNAL = "#1f2328", "#59636e", "#e4e7eb", "#1f5fa8", "#8a5a00", "#c62828"


def number(v):
    return v if isinstance(v, (int, float)) else struct.unpack(">d", bytes.fromhex(v[2:]))[0]


def text(x, y, s, size=12, fill=MUTED, anchor="start", weight="normal"):
    return f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size}" fill="{fill}" text-anchor="{anchor}" font-weight="{weight}">{s}</text>'


def panel(series, top, title, digits):
    points = [(number(p["x"]), number(p["y"]), bool(p["markers"])) for p in series["points"]]
    lines = {line["kind"]: number(line["value"]) for line in series["ref_lines"]}
    all_y = [y for _, y, _ in points] + list(lines.values())
    low, high = min(all_y), max(all_y)
    low, high = low - 0.08 * (high - low), high + 0.08 * (high - low)
    px = lambda x: LEFT + (x - 0.5) / 50 * (W - LEFT - RIGHT)
    py = lambda y: top + PANEL - (y - low) / (high - low) * PANEL
    out = [text(LEFT, top - 10, title, 13, INK, weight="bold")]
    raw = (high - low) / 4
    step = min((m * 10 ** floor(log10(raw)) for m in (1, 2, 5, 10)), key=lambda s: abs(s - raw))
    tick = (floor(low / step) + 1) * step
    while tick < high:
        out.append(f'<line x1="{LEFT}" x2="{W - RIGHT}" y1="{py(tick):.1f}" y2="{py(tick):.1f}" stroke="{GRID}"/>')
        out.append(text(LEFT - 8, py(tick) + 4, f"{tick:.3f}", 11, anchor="end"))
        tick += step
    for kind, name in (("UCL", "UCL"), ("CENTRE", "Mean"), ("LCL", "LCL")):
        y = lines[kind]
        dash = "" if kind == "CENTRE" else ' stroke-dasharray="6 4"'
        out.append(f'<line x1="{LEFT}" x2="{W - RIGHT}" y1="{py(y):.1f}" y2="{py(y):.1f}" stroke="{LIMIT}" stroke-width="1.5"{dash}/>')
        out.append(text(W - RIGHT + 8, py(y) + 4, f"{name} {y:.{digits}f}", 11, LIMIT))
    path = " ".join(f"{px(x):.1f},{py(y):.1f}" for x, y, _ in points)
    out.append(f'<polyline points="{path}" fill="none" stroke="{DATA}" stroke-width="1.5"/>')
    for x, y, signal in points:
        out.append(f'<circle cx="{px(x):.1f}" cy="{py(y):.1f}" r="{5 if signal else 3}" fill="{SIGNAL if signal else DATA}"/>')
    for x in (1, 10, 20, 30, 40, 50):
        out.append(text(px(x), top + PANEL + 18, f"{x}", 11, anchor="middle"))
    return out


for name in ("bore", "flatness"):
    chart = json.load(open(f"answers/chart-{name}.json"))["result"]
    signals = len(chart["violations"])
    said = "no point beyond the limits" if signals == 0 else f"{signals} signals, in red"
    height = TOP + 2 * PANEL + GAP + 44
    body = [text(LEFT, 26, f"{name.capitalize()}: single values and moving ranges of 50 parts, in mm", 17, INK, weight="bold")]
    body.append(text(LEFT, 46, f"{chart['order'].capitalize()}; {said}"))
    body += panel(chart["location"], TOP, "Measured value", 4)
    body += panel(chart["dispersion"], TOP + PANEL + GAP, "Moving range (difference to the part before)", 4)
    body.append(text((LEFT + W - RIGHT) / 2, height - 6, "Part", 12, anchor="middle"))
    svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {height}" width="{W}" height="{height}" font-family="Helvetica, Arial, sans-serif"><rect width="100%" height="100%" fill="#ffffff"/>'
    open(f"control-chart-{name}.svg", "w", newline="\n").write(svg + "\n" + "\n".join(body) + "\n</svg>\n")
