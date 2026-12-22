# Results from a table

`fid import results-csv` reads a table with one row for each result: CSV, TSV, or a sheet of an Excel workbook (`.xlsx`).

```sh
fid import results-csv --source root:in/parts.csv --source-software PC-DMIS --create-missing --dry-run
```

`--dry-run` shows what was recognised and writes nothing. Leave it out to import. `--create-missing` adds the characteristics that the project does not have yet. `--source-software` says which program the results come from; the table can say it too, in a column `Software`.

## From the table to a PDF

```sh
fid report create-report --template char-table
fid report export-pdf
```

The first command makes a report with one line for each imported characteristic. The second one fills it in and writes it into the approved folder for exports.

- The title of the report is the name of the project, and the file gets its name from the title. `--title` and `--name` say something else.
- Without `--resolved`, an export takes the report that was made or changed last.
- `--root root:out` is only needed on a computer with more than one folder for exports.
- A file that is there already is not replaced. Give another `--name`, or `--overwrite`.
- `export-html`, `export-spreadsheet` and `export-csv` write the same report for a browser, for Excel and as plain tables.
- `fid` states no measurement uncertainty and makes no decision for imported values. The report says so.

## Headings that are recognised

Capital and small letters do not matter. The headings may stand in one of the first 30 rows.

| What | Headings, for example |
|---|---|
| Characteristic | Characteristic, Feature, Dimension, Merkmal, Caractéristique |
| Feature and what of it | Feature with Characteristic or Axis: `CIR1` and `X` become `CIR1 X` |
| Its number | Characteristic no, Char no, Balloon, Merkmal-Nr. |
| Measured value | Actual, Measured, Value, Istwert, Messwert, Mesure |
| Part | Serial number, Seriennummer; Sample if there is none; Part or Part no if there is neither |
| Unit | Unit, Einheit; or in the heading of the numbers: `Actual [mm]`, `Istwert (mm)` |
| Nominal | Nominal, Target, Sollwert, Nennmaß |
| Limits | Lower limit, LSL, Untere Grenze; Upper limit, USL, Obere Grenze |
| Status | Status, Pass/Fail, Bewertung |
| Time | Date, Timestamp, Datum |

A table needs the characteristic and the measured value. Several parts need a column that tells them apart.

- The separator (semicolon, tab or comma) and the decimal mark are recognised too.
- Tolerances such as `+0.05` and `-0.05` are allowed deviations from nominal. They are named in the answer and not taken as limits. For results with limits the table needs the limits themselves.
- `Min` and `Max` are not read, because they can be limits or measured values. Call limits `Lower limit` and `Upper limit`.
- A unit can also stand above the table, as in `Units: inch`. If two headings name different units, or a unit column says another length than the headings, the table is refused. An angle gets no unit of length from above the table.
- Rows such as `Mean` or `Total` that have only a number are left out. The answer says so.
- Every row needs its part, if the table has a column for it.
- A date in a workbook is read only if it is written as a text.
- The words of a status are kept as they are. `OK`, `Pass`, `NOK`, `Fail` and similar words count as what the source says. It is not a decision of `fid`.
- A column that is not recognised is named in the answer and not read.

## A map for other tables

If the headings are not recognised, a file says which column holds what. Put it into an approved folder and give it with `--map root:in/map.json`.

```json
{
  "schema": "colmap@1",
  "id": "my.table",
  "version": "1.0.0",
  "layout": "long",
  "dialect": {
    "delimiter": "semicolon",
    "decimal_mark": ",",
    "header": true,
    "quote": "rfc4180",
    "encoding": "utf-8"
  },
  "columns": [
    { "field": "characteristic_name", "header": "Pos", "required": true },
    { "field": "actual", "header": "Wert 1", "required": true },
    { "field": "unit", "header": "E", "required": false }
  ]
}
```

- `delimiter` is `semicolon`, `comma` or `tab`; `decimal_mark` is `,` or `.`.
- `field` is one of `characteristic_id`, `characteristic_name`, `actual`, `unit`, `part_id`, `nominal`, `lower_limit`, `upper_limit`, `status`, `timestamp_text`, `source_software`, `deviation` and `comment`. The last two are read and not kept.
- `header` is the heading as it stands in the table. For a table without headings write `"header": false` in `dialect` and `"index"` in each column, counted from 0.
- `required` refuses a row with an empty cell. `--skip-bad-rows` leaves such rows out and names them.

## A folder with many files

```sh
fid stats import-history --folder root:in/history --source-software PC-DMIS --dry-run
```

It reads all tables and DFQ files of a folder in the order of their names, by the same rules.
