"""ACME is fictional. Form fixtures CC-BY-4.0."""
from pathlib import Path
import json
import runpy

here = Path(__file__).resolve().parent
xlsx = runpy.run_path(str(here.parents[2] / "io/res/csv/xlsx/make_fixtures.py"))
cell, workbook, write = (xlsx[k] for k in ["cell", "workbook", "write"])
headers = [cell(f"A{i}", f"Header {i}") + cell(f"B{i}", "", "blank") for i in range(1, 15)]
rows = [cell("A1", "Characteristic") + cell("B1", "Value")]
rows.extend(cell(f"A{i}", "", "blank") + cell(f"B{i}", "", "blank") for i in range(2, 42))
bindings = {"headers": [{"id": f"h{i}", "sheet": "Header", "address": f"B{i}", "required": True,
                         "field": f"header{i}", "expected": "text"} for i in range(1, 15)],
            "repetition": [{"id": "table", "sheet": "Results", "first_row": 2, "last_row": 41,
                            "step": 1, "order": "by_char_id", "columns": [
                                {"id": "char", "column": "A", "field": "characteristic_id", "expected": "text"},
                                {"id": "actual", "column": "B", "field": "actual", "expected": "number", "required": True}]}]}
(here / "bindings.json").write_bytes(json.dumps(bindings, indent=2).encode())
for macro in [False, True]:
    if macro:
        for i in range(2):
            headers[i] += cell(f"C{i+1}", "<f>1+1</f><v>3</v>", "f")
    write(here / ("acme-form-macro.xlsm" if macro else "acme-form.xlsx"),
          workbook({"Header": (headers, []), "Results": (rows, [])}, macro))
