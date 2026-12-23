# Results from a table

`fid import results-csv` reads a table with one row for each result: CSV, TSV, or a sheet of an Excel workbook (`.xlsx`).

```sh
fid import results-csv --source root:in/parts.csv --source-software PC-DMIS --create-missing
```

The program shows how it reads the table, with the first rows and the one that deviates most, and asks: `Store them like this? [y/N]`. Only `y` stores them, typed after the question. Look at the unit, the limits and the decimal mark.

`--create-missing` adds the characteristics that the project does not have yet. `--source-software` says which program the results come from; the table can say it too, in a column `Software`.

## In a script, and when a column is read wrongly

Outside a terminal, and with `--json`, nothing is asked and nothing is stored. The answer has the command that stores what it shows (`next`). In it stands the reading:

```sh
fid import results-csv --source root:in/parts.csv --source-software PC-DMIS --create-missing --reading "file=3f2a91c04d5e6f70,headings=0b1c2d3e4f506172,separator=semicolon,decimal=comma,characteristic=1,part=2,nominal=4,lower=5,upper=6,actual=3,all=mm"
```

- Each column is a number, counted from 1: `id`, `characteristic`, `feature`, `part`, `nominal`, `lower`, `upper`, `lower_deviation`, `upper_deviation`, `actual`, `deviation`, `unit`, `status`, `time` and `software`. Change a number, or take a column out.
- `all` is the unit of the rows that state none. An angle does not get it. A result counts as an angle if its name says so, as `Angle 1`, `Winkel` or `Axis A` do. A name that can be either, such as `Pitch` or `CYL1 A`, takes the unit of the table, and the answer says so on a line of its own. If it is an angle, give the table a column with the units.
- `limits` is the unit that you gave for the limits and nominals with `--limit-unit`, or `row`.
- `file` and `headings` tie the reading to this file, and to its sheet if it is a workbook. If one byte of it changes, the import refuses the reading. Without `file=…,` the reading holds for every table with the same headings, and nothing is compared any more but this: numbers below the limits that are allowed deviations are refused.
- The next table with the same headings is offered with the columns of the reading that you stored. Its unit and its decimal mark are judged by the new table, and so is whether its limits are limits. If the earlier reading has no limits and the new table has some, the answer names their columns: put them into the reading.

## From the table to a PDF

```sh
fid report create-report --template char-table
fid report export-pdf
```

The first command makes a report with one line for each imported characteristic. The second one fills it in and writes it into the approved folder for exports.

- The title of the report is the name of the project, and the file gets its name from the title. `--title` and `--name` say something else.
- Without `--resolved`, an export takes the report that was made or changed last.
- `--root root:out` is only needed on a computer with more than one folder for exports.
- A file that is there already is not replaced. Give another `--name` (for `export-csv` another `--base`), or `--overwrite`.
- `export-html`, `export-spreadsheet` and `export-csv` write the same report for a browser, for Excel and as plain tables.
- `fid` states no measurement uncertainty and makes no decision for imported values. The report says so.

## Tolerances as deviations

Many tables give a nominal of 300 with the tolerances -0.01 and +0.01. Say so in the reading, with `lower_deviation=4,upper_deviation=5` in place of `lower=4,upper=5`, or with the same names as `field` in a map. `fid` then adds each one to the nominal, digit by digit: the limits are 299.99 and 300.01. The answer and the report say that they are calculated, and the project keeps the numbers of the file beside them. A row without a nominal is refused. A lower tolerance needs its minus.

If the table has no measured value but its deviation from the nominal, take that column as `deviation`.

You can also say what the numbers under the limits are:

- `limits_are=sizes` or `limits_are=deviations` at the end of the reading, or `"limits_are": "sizes"` beside `"columns"` in a map, says it for the whole table.
- `limits_are=7`, or a column with the field `limits_are`, says it for each row. Its words are `sizes` and `deviations`.

### Not comparable

A size cannot be compared with deviations, nor a deviation with sizes. Where the numbers of a result show that, or do not show what they are, `fid` says "not comparable" in place of inside or outside. The most common case is one limit without a nominal: 0.5 with an upper limit of 300.01 can be a small size or a deviation from 300. This holds also for results that an earlier version imported.

- The answer to the import names them (`limits_not_comparable`). Undo the import and import the file again with the right columns, or with `limits_are=sizes` if all numbers are sizes and the file has no nominals. For `deviation` no column may be read as `actual`.
- The report names them on its first page and counts them as no outcome.
- Statistics leave them out, and give no index for their characteristic until you have excluded them with a reason.
- What the source file calls bad stays bad.

Forms and positions have the nominal 0. `fid` knows them by their names, such as Flatness, Roundness, True position or Rundlauf, and the answer names them (`read_as_form`). `Position` alone is none of them, because it can be a coordinate or the number of a line. `limits_are=sizes` stands for a missing nominal. It does not help against numbers that show something else, such as 299.5 with a nominal of 300 and a lower limit of -0.01.

Two limits without a nominal, or with the nominal 0, are compared, and the answer and the report say that nothing confirms them (`limits_not_confirmed`). A table with nominals is safer.

## Leaving a result out of the reports

A result that does not belong into a report, because the part was clamped badly or the customer did not ask for it, does not have to be deleted:

```sh
fid report exclude-result --results "Bore, part 7" --reason "clamped badly"
fid report list-excluded-results
fid report include-result --results "Bore, part 7"
```

Name it as `fid project list-elements` shows it, or by its ID; repeat `--results` for more. If several results have the name, nothing is left out, and the answer shows each ID with value, part and stage. It holds for every report of the project from now on, in every format, until you put the result back or undo the step. Reports that were made before stay as they are.

Nobody can overlook it. Every report says before its results how many are missing and how many of them are outside their limits, and lists them behind the results with the reason and with who left them out. Without `--reason` it says "no reason given". No template takes that away. The values that are left count for themselves: no report says that all values are inside when one was left out.

The result stays in the project. The statistics keep it, and so do the exports for other programs, whose answer says how many of the results in the file are left out of the reports.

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
- Tolerances such as `+0.05` and `-0.05` are allowed deviations from nominal. They are named in the answer and not taken as limits. The answer offers the reading that takes them as what they are: see [tolerances as deviations](#tolerances-as-deviations). If the numbers can be the one or the other and no row shows which, they are not read either, and the answer says so: add a column with the nominals, or name their columns in the reading and add `limits_are=sizes`.
- Limits and nominals need a unit of their own if only the heading of the values names one: see [the unit of the limits](#the-unit-of-the-limits).
- `Min` and `Max` are not read, because they can be limits or measured values. Call limits `Lower limit` and `Upper limit`.
- A unit can also stand above the table, as in `Units: inch`. If two headings name different units, or a unit column says another length than the headings, the table is refused. An angle gets no unit of length from above the table.
- Rows such as `Mean` or `Total` that have only a number are left out. The answer says so.
- Every row needs its part, if the table has a column for it.
- A date in a workbook is read only if it is written as a text.
- The words of a status are kept as they are. `OK`, `Pass`, `NOK`, `Fail` and similar words count as what the source says. It is not a decision of `fid`.
- A column that is not recognised is named in the answer and not read.

## The unit of the limits

Nothing is converted, so a value has to be in the unit of its limits and its nominal. The import compares them only if it knows both units and they are the same, or if nothing in the file names any unit. It knows the unit of the limits and the nominal

- from a column `Unit`, which holds for every number of its row. The answer and the report say so;
- from one line above the table that names one unit for all of it, such as `Units: mm`;
- from their own headings, if these name it plainly behind a known name: `USL [mm]`, `USL (mm)`, `USL mm`, `USL in mm`, `USL_mm`, `USL-mm`. The units that can stand there are those of lengths and angles;
- from their own cells, as in `5.05 mm`.

Nothing else is interpreted. The import stops and asks for one word if a heading says something more (`USL (max)`, `USL ±0.1`, `USL 1/100 mm`), if only the value has a unit (`Actual [mm]` beside `LSL` and `USL` in a table without a column of units), or if something else in the file names a unit that could be taken for that of the row, such as `Limits: um` above or below a table in mm, or a second column of units. A line in the unit of the rows, or about something else, such as `Report in mm` over rows in mm or `Rev: A`, is no matter. A hardness has no size that it could be compared by, so a line such as `Limits: HRB` over values in HRC is not noticed. A column that is not read, such as `Limits in um`, is named in the answer and not interpreted, unless its cells are units. All that is unclear in a table comes in one refusal, with the finished command where one word is enough:

```sh
fid import results-csv --source root:in/parts.csv --source-software PC-DMIS --create-missing --limit-unit mm
```

`--limit-unit mm` says that all limits and nominals are in mm; a row in another unit is then refused. `--limit-unit row` says that every row has them in the unit of its value, for a table with several units. Neither overrules a heading that names another unit. The word is kept with the import: the next table with the same headings, read by the same map or by none, goes in without it, and the answer says so. If a line or a column of that file names another unit, the import asks again.

A row without a unit beside others that have one is refused, too. Write its unit into the row, or a `-` if it has none, or give the unit of all such rows with `--unit`, if it is one of length. Where the file itself names another unit, no command is offered: look at the file first.

## What is refused

- A cell of a column of numbers that the workbook keeps as a date. A spreadsheet turns a typed `10.01` into 10 January. Format the column as text or as numbers and type the value again.
- A row with a cell to the right of the last heading. In a table with commas between the columns an empty one counts too.
- A line between the results that names another unit than the headings or the lines above them, or a unit where they name none; and two units of length above the headings.
- Numbers with a decimal point and numbers with a decimal comma in one table that has no map.
- `TRUE`, `FALSE` or an error of the workbook, such as `#N/A`, in a column that is read.
- A lower limit that is above the upper one.
- A text such as `1,234` in a column whose other cells are numbers.
- A table with commas between the columns in which no number has a decimal point, if digits stand behind a column of numbers, or in front of a measured value such as `01`: the comma can be the decimal mark. With whole numbers such as `1,45` the answer only points it out.
- A word in the column of units that is nearly a length or an angle, such as `mmm` or `inhc`. `MM`, `Inches` and `micron` are read as mm, in and um, and the answer says so. `none` and `n/a` mean no unit. Any other word is kept and named: a result with it is compared with no limit, goes into no statistics, and an OK beside it decides nothing.
- A number that the workbook shows with another length than the row has, as `0.394 in` in a table in mm, or with a percent sign beside the unit %.
- A number whose own unit, as in `0.394 in`, is not that of its row.
- A row whose unit is not the one that a heading of its numbers names, such as `dm` beside `Upper limit [mm]`, also with a map. Nothing is converted. Degrees or newtons beside headings in mm are read.
- Limits or nominals whose unit is not known: say it with `--limit-unit`. A value without a unit beside limits in `[mm]`: say it with `--unit`. See [the unit of the limits](#the-unit-of-the-limits).
- A line above the table that names another unit than the reading, also with a reading for every table with these headings. Import the table without the reading to get the one for it.

## What the answer points out

- Several units in one table: how many results have which, and one row of each.
- Results without a unit because their names are those of angles.
- Numbers of a workbook with more than 15 digits. A workbook stores a typed 9.95 as 9.949999999999999; the import reads 9.95, as the spreadsheet shows it. Whole numbers with 16 digits or more, such as serial numbers, keep all digits.
- Hidden rows, columns and sheets, which are read, and each format that shows a percent sign, a scale or a text beside a number.
- A line above the table that names a unit in words that are not understood.

## Tables from this program

The CSV files that `fid report export-csv` writes can be read again. Take the one whose headings start with `Characteristic ID,Name`: it has the limits in columns of their own. In the others the limits stand in one text, such as `min 4.95 mm, max 5.05 mm`, which is not read. The names come back as the report has them, with the part inside (`Bore, part 1`). A report with several stages or several units side by side has several columns of measured values and is refused.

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
- `field` is one of `characteristic_id`, `characteristic_name`, `actual`, `unit`, `part_id`, `nominal`, `lower_limit`, `upper_limit`, `status`, `lower_deviation`, `upper_deviation`, `limits_are`, `deviation`, `timestamp_text`, `source_software` and `comment`. The last one is read and not kept, and so is `deviation` in a table with measured values.
- `header` is the heading as it stands in the table. For a table without headings write `"header": false` in `dialect` and `"index"` in each column, counted from 0.
- `required` refuses a row with an empty cell. `--skip-bad-rows` leaves such rows out and names them. In the statistics a row that was left out keeps its place: its subgroup is incomplete and the ones behind it keep their members. The answers count such rows as `rows_left_out`. A catalog does not know a characteristic of which a file had no readable row at all, so control charts, limits, Cp and Cpk are refused for a data set from a saved catalog query: take the project itself as the source. Pp, Ppk, the summary, the trend and the histogram need no neighbours and are there.

## A folder with many files

```sh
fid stats import-history --folder root:in/history --source-software PC-DMIS
```

It reads all tables and DFQ files of a folder in the order of their names, by the same rules. It too shows first how each kind of table is read, and stores nothing before you say so.

Tables with the same headings are read in one way. If one of them would be read otherwise, for example with another unit, it is named as faulty and you import it by itself. `--skip-faulty` stores the others. The project keeps the names of the files that were left out and none of their values, so subgroups can close up over them. The statistics say how many there are (`files_left_out`); a file counts until one with the same name is imported from the same folder, also if it is deleted. A file with other readings under a name that is in already is not imported either; the answer lists it under `changed`, and it counts too, once however often it changed, until these readings come in under a new name or the file is imported by itself with `import results-csv`. A corrected file counts for every stage and run that lacked it. One that only gets its old content back goes on counting. Give the files of a new day new names. If no file of the folder can be read, nothing is imported and nothing is kept (`faulty_kept`). If one of the tables with these headings changes after they were shown, nothing is stored.
