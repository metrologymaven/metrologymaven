"""Independent examples of the supported DFQ subset and result table dialect. CC-BY-4.0."""
from pathlib import Path
import json
import runpy
base = Path(__file__).resolve().parent
def write(name, data):
    path = base / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data.encode())

def dump(name, value):
    write(name, json.dumps(value, indent=2))

header = ["characteristic_id", "actual", "unit"]
mapping = dict(schema="colmap@1", id="example.results", version="1.0.0", layout="long",
               dialect=dict(delimiter="semicolon", decimal_mark=",", header=True,
                            quote="rfc4180", encoding="utf-8", line_ending="lf"),
               columns=[dict(field=h, header=h, required=True) for h in header])
dump("csv/in/user_map.json", mapping)
rows = [header] + [[f"C{i:02}", f"0,{i:02}00", "mm"] for i in range(1, 41)]
csv = "".join(";".join(r)+"\n" for r in rows)
write("csv/in/cmm_export.csv", csv)
write("csv/in/missing_actual.csv", csv.replace("0,0600", ""))
mod = runpy.run_path(str(base / "csv/xlsx/make_fixtures.py"))
cell = mod["cell"]
sheet = []
for i,(name,value,unit) in enumerate(rows, 1):
    c = cell(f"B{i}", value)
    if i in (2, 3):
        c = cell(f"B{i}", f"<f>{i-1}/100</f><v>{value.replace(',', '.')}</v>", "f")
    sheet.append(cell(f"A{i}", name)+c+cell(f"C{i}", unit))
mod["write"](base/"csv/in/readings.xlsx", mod["workbook"]({"Data": (sheet, [])}))
mapping["columns"].append(dict(field="interpretation",header="Interpretation",required=True))
dump("csv/in/labels.json",mapping)
meta = "K1900 source_software=VendorC 2\r\n"
history = ("K0100 2\r\nK1001 P\r\n"+meta+"K2001/1 A\r\nK2142/1 mm\r\nK2001/2 B\r\nK2142/2 mm\r\n"
           + "".join(f"K0001/{i}/{n} {i},{n:02}0\r\n" for n in range(1,51) for i in [1,2]))
write("aqdef/in/history.dfq", history)
write("aqdef/in/no_software.dfq", history.replace(meta, ""))
write("aqdef/in/extra_fields.dfq", history+"".join(f"K90{i:02} other\r\n" for i in range(4)))
write("aqdef/in/garbage_line.dfq", history.replace("K0001/1/3", "garbage"))
for piweb in (False, True):
    folder = "piweb" if piweb else "aqdef/out"
    data = []
    lines = ["K0100 3", "K1001 P/1"]
    if not piweb:
        lines += ["K1002 P/1"]
    lines += ["K1900 source_software=Metrology Maven | not Q-DAS certified"]
    for i in range(1,4):
        lines += [f"K2001/{i} C{i}",f"K2002/{i} Feature {i}",f"K2142/{i} mm"]
    for stage in range(1,5 if piweb else 6):
        for i in range(1,4):
            uid = f"018ee362-73fa-7000-8000-0000000000{stage}{i}"
            actual = f"{stage}.{i}00"
            row = dict(result_id=uid, part_id="P/1", characteristic_id=f"C{i}",characteristic_name=f"Feature {i}",
                       unit="mm", actual=actual,timestamp_text=f"2026-11-{stage:02}T01:01:01Z",
                       record_status="measured",evaluation_basis="POINTS",interpretation="signed_off")
            mark = f"{uid}|measured|POINTS"
            if stage==i==1:
                row.update(record_status="transcribed",source_software="VendorC",source_version="2",evaluation_basis="RESULTS_ONLY")
                mark = f"{uid}|transcribed|RESULTS_ONLY|VendorC|2"
            data.append(row)
            lines += [f"K0001/{i}/{stage} {actual}",f"K0009/{i}/{stage} {mark}"]
    dump(f"{folder}/records.json",dict(schema="results_csv.records@1",records=data))
    write(f"{folder}/"+("piweb" if piweb else "r")+".golden.dfq", "\r\n".join(lines)+"\r\n")
