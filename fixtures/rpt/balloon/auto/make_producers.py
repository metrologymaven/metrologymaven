#!/usr/bin/env python3
"""Writes `producers/`: one drawing detail, written by several PDF writers, and what MuPDF reads in it.

The files hold only free fonts (DejaVu Sans, Computer Modern) or name a standard font. They are
recorded once and not rebuilt by CI, because each writer puts its version into its file:

    python fixtures/rpt/balloon/auto/make_producers.py

Needs matplotlib, reportlab, pymupdf, pdflatex and Microsoft Edge (or another Chromium, see EDGE).
"""
import json
import math
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import matplotlib

matplotlib.use("pdf")
import matplotlib.pyplot as plt
import pymupdf
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen import canvas

OUT = Path(__file__).resolve().parent / "producers"
EDGE = os.environ.get("EDGE", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")
DEJAVU = Path(matplotlib.get_data_path(), "fonts/ttf/DejaVuSans.ttf")
LINES = ["Ø6.50 ±0.10", "4X Ø8.0 H7", "45° ±0.5°", "R2.5", "SEE NOTE 3", "WiWi MMM 111"]
TURNED = "12.00 ±0.05"


def with_matplotlib(path, font_type):
    plt.rcParams["pdf.fonttype"] = font_type
    figure = plt.figure(figsize=(8, 6))
    for i, t in enumerate(LINES):
        figure.text(0.1, 0.9 - 0.12 * i, t, fontsize=12)
    figure.text(0.6, 0.5, TURNED, fontsize=12, rotation=90)
    figure.text(0.7, 0.5, TURNED, fontsize=9, rotation=30)
    figure.savefig(path, metadata={"CreationDate": None})
    plt.close(figure)


def with_reportlab(path, font):
    c = canvas.Canvas(str(path), pagesize=(576, 432), invariant=1)
    c.setFont(font, 12)
    for i, t in enumerate(LINES):
        c.drawString(60, 380 - 40 * i, t)
    # A drawing view is a form; here it is drawn twice, the second time at half the size.
    c.beginForm("view")
    c.setFont(font, 12)
    c.drawString(0, 0, TURNED)
    c.endForm()
    for x, size in ((300, 1), (420, 0.5)):
        c.saveState()
        c.translate(x, 200)
        c.rotate(90)
        c.scale(size, size)
        c.doForm("view")
        c.restoreState()
    c.save()


def with_pymupdf(path):
    doc = pymupdf.open()
    page = doc.new_page(width=576, height=432)
    page.insert_font(fontname="DJ", fontfile=str(DEJAVU))
    for i, t in enumerate(LINES):
        page.insert_text((60, 40 + 40 * i), t, fontsize=12, fontname="DJ")
    page.insert_text((300, 200), TURNED, fontsize=12, fontname="DJ", rotate=90)
    doc.subset_fonts()
    doc.save(path, deflate=True, garbage=4, use_objstms=1, no_new_id=True)


def with_chromium(path, work):
    html = work / "page.html"
    lines = "".join(f"<p>{t}</p>" for t in LINES)
    html.write_text(
        f"""<meta charset=utf8><style>@font-face{{font-family:D;src:url({DEJAVU.as_uri()})}}
        @page{{size:8in 6in;margin:0}}body{{font:12pt D}}p{{margin:20pt}}</style>{lines}
        <svg width=200 height=200><text x=20 y=180 font-size=16 transform="rotate(-60 20 180)">{TURNED}</text></svg>""",
        encoding="utf-8",
    )
    flags = ["--headless", "--disable-gpu", "--no-pdf-header-footer", "--allow-file-access-from-files"]
    flags += [f"--user-data-dir={work / 'profile'}", f"--print-to-pdf={path}", html.as_uri()]
    subprocess.run([EDGE, *flags], check=True, timeout=120, capture_output=True)


def with_pdflatex(path, work):
    tex = r"\\[20pt]".join(
        t.replace("Ø", r"\O{}").replace("±", r"$\pm$").replace("°", r"$^\circ$") for t in LINES
    )
    source = r"\documentclass{article}\pdfinfoomitdate=1\pdftrailerid{}\pagestyle{empty}\begin{document}\noindent " + tex + r"\end{document}"
    (work / "page.tex").write_text(source, encoding="utf-8")
    command = ["pdflatex", "-interaction=nonstopmode", "page.tex"]
    subprocess.run(command, cwd=work, check=True, timeout=120, capture_output=True, stdin=subprocess.DEVNULL)
    path.write_bytes((work / "page.pdf").read_bytes())


def seen(path):
    """Each line of text with the box, in 0.01 mm, around what MuPDF shows: from the start of the first
    character to the end of the last one, from 0.2 em below the baseline to 0.8 em above it."""
    rows = []
    for block in pymupdf.open(path)[0].get_text("rawdict")["blocks"]:
        for line in block.get("lines", []):
            chars = [c for s in line["spans"] for c in s["chars"] if c["c"].strip()]
            if not chars:
                continue
            (x0, y0), (x1, y1) = chars[0]["origin"], chars[-1]["origin"]
            (cos, sin), size = line["dir"], line["spans"][0]["size"]
            box = pymupdf.Rect(chars[-1]["bbox"])
            if abs(cos) > 0.999:
                width = box.width
            elif abs(sin) > 0.999:
                width = box.height
            else:
                # The last two characters are digits, which are equally wide in these fonts.
                width = math.dist(chars[-2]["origin"], chars[-1]["origin"])
            x1, y1 = x1 + cos * width, y1 + sin * width
            corners = [(x + sin * up * size, y - cos * up * size) for x, y in ((x0, y0), (x1, y1)) for up in (0.8, -0.2)]
            xs, ys = zip(*corners)
            rows.append(
                {
                    "text": "".join(c["c"] for s in line["spans"] for c in s["chars"]).strip(),
                    "box": [round(v * 2540 / 72) for v in (min(xs), min(ys), max(xs), max(ys))],
                    "size": round(size * 2540 / 72),
                    "angle": round(math.degrees(math.atan2(-sin, cos)) * 1000) % 360000,
                }
            )
    return sorted(rows, key=lambda r: (r["box"][1], r["box"][0]))


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    OUT.mkdir(exist_ok=True)
    pdfmetrics.registerFont(TTFont("DJ", str(DEJAVU)))
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        work = Path(work)
        with_matplotlib(OUT / "matplotlib_type3.pdf", 3)
        with_matplotlib(OUT / "matplotlib_type42.pdf", 42)
        with_reportlab(OUT / "reportlab_truetype.pdf", "DJ")
        with_reportlab(OUT / "reportlab_helvetica.pdf", "Helvetica")
        with_pymupdf(OUT / "mupdf.pdf")
        with_chromium(OUT / "chromium.pdf", work)
        with_pdflatex(OUT / "pdftex.pdf", work)
    found = {p.name: seen(p) for p in sorted(OUT.glob("*.pdf"))}
    (OUT / "seen.json").write_text(json.dumps(found, ensure_ascii=False, indent=1) + "\n", encoding="utf-8", newline="\n")
    for name, rows in found.items():
        print(name, (OUT / name).stat().st_size, len(rows))


if __name__ == "__main__":
    main()
