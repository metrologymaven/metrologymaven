---
id: IO.RES.CSV.IN
title: Result table import through a column map
level: 4
parent: IO.RES.CSV
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-io-res]
built_pr: 930
satisfies: [REQ-IO.RES.CSV-001, REQ-IO.RES.CSV-004, REQ-IO.RES.CSV-005, REQ-IO.RES.CSV-006]
covers: []
depends_on: [IO.RES.CSV.MAP, IO.RES.CSV.XLSX, IO.RES.TRANS.MODEL, IO.REG.ENV.IMPORT]
side_effect: W2
determinism: D0
cli: [fid import results-csv]
mcp: [import_results_csv]
journal: [import.results_csv@1]
updated: 2026-12-23
---

# IO.RES.CSV.IN: Result table import through a column map

## Purpose

`import.results_csv@1` imports a table of characteristic results (from a CMM export, an arm, a spreadsheet of hand-gauge readings) as transcribed results. The headings of the table say what its columns are; a column map is needed only where they do not, and is journaled by ID, version and digest. The source is a CSV or TSV file, or one sheet of a workbook read by the bounded workbook reader, so result tables kept in spreadsheets use the same map rules.

## Scope

**In:**
- `import.results_csv@1` (W2) on the import skeleton; params include `map` (built-in ID or a root handle to a user map) and `sheet` for workbook sources
- Bounded line reading (64 KiB per line) with the map's dialect; workbook sheets through `IO.RES.CSV.XLSX` as a cell grid
- Required-column checks per row; optional `skip_bad_rows`
- Row → `SourceRow` → `transcribe`; linking by characteristic ID, then name

**Out:**
- Map schema and validation (`IO.RES.CSV.MAP`); workbook decoding (`IO.RES.CSV.XLSX`)
- Export (`IO.RES.CSV.OUT`)

## Requirements

- **REQ-IO.RES.CSV.IN-001** When a column map is given, the command shall read the table by it, and on success the journal event shall hold the map's ID, version and SHA-256.
- **REQ-IO.RES.CSV.IN-002** If a row lacks a value in a column the map marks required, then the import shall fail with `malformed` naming the line (or sheet and cell) and column, unless `skip_bad_rows` is set, in which case the row is dropped and listed in the report.
- **REQ-IO.RES.CSV.IN-003** Every mapped value shall become a transcribed result through `IO.RES.TRANS.MODEL`, with its decimal text kept exactly as read (after decimal-comma normalisation recorded in the report).
- **REQ-IO.RES.CSV.IN-004** The command shall require `source_software` when the map has no source-software column, and fail with `source_software_required` otherwise.
- **REQ-IO.RES.CSV.IN-005** When the source is a workbook, the command shall read only the named sheet, use cached cell values, never evaluate formulas, and report `formula_cached_value_used` for every formula cell it read.
- **REQ-IO.RES.CSV.IN-006** When neither a column map nor a reading is given, the command shall recognise the columns by their headings, with the separator, the decimal mark and a unit in the headings, and the answer, that of a dry run too, shall name each heading with what it was read as, the unit and the decimal mark with an example (`columns_recognised`), each that was not read (`columns_not_read`, `columns_unclear`), and the lines that were not read (`lines_not_read`).
- **REQ-IO.RES.CSV.IN-007** If no heading is known for the characteristic or for the measured value, or two headings look like the same of them, or numbers have a point and a comma, or a row has more cells than there are headings, or the headings, the unit column and the lines above the table name different units, or the part stands only in some rows, or some rows have limits and others allowed deviations in the same columns, then the import shall fail and say in a sentence what was found and what to do, with the map as the way out.
- **REQ-IO.RES.CSV.IN-008** Columns with allowed deviations from nominal, by their heading or because their numbers fit no limits of the nominals in the whole table, shall not become limits, and the answer shall say so (`tolerances_not_read`). `Min` and `Max` shall not be read, because they can be limits or measured extremes.
- **REQ-IO.RES.CSV.IN-009** Each refusal shall say what the caller can do next, with the parameter or the change of the table.
- **REQ-IO.RES.CSV.IN-010** The words of a status column shall count as the claim of the source if they are among the known ones for passed and failed; any other word shall be kept and decide nothing, and the answer shall name it (`status_not_known`).
- **REQ-IO.RES.CSV.IN-011** When neither a column map nor a reading is given, the command shall store nothing and shall answer with the reading that it recognised as a text (`reading`), with the first three rows and the row that deviates most as they would be stored, and with the complete command that stores exactly that.
- **REQ-IO.RES.CSV.IN-012** When a reading is given, the command shall read the table by it, without recognising anything but allowed deviations (REQ-029), units that contradict it (REQ-021, REQ-030, REQ-031) and rows that are no results, and the journal event shall hold the text of the reading.
- **REQ-IO.RES.CSV.IN-013** If a reading was made for a file with other bytes, or the table has no row with its headings, then the import shall fail with `reading_of_another_file` or `reading_headings_missing` and store nothing.
- **REQ-IO.RES.CSV.IN-014** When the command runs at a terminal without a map and without a reading, the program shall show the reading and ask once whether to store it, and store nothing on any answer but yes or on a key typed before the question. Outside a terminal REQ-011 and REQ-012 hold.
- **REQ-IO.RES.CSV.IN-015** When the project holds an earlier import by a reading of a table with the same headings, the command shall offer the columns of that reading in place of the recognised ones and say so; it shall judge the unit, the decimal mark and whether limits are limits by the new table, and name the columns of limits that the earlier reading does not have, or why the table would be refused without it.
- **REQ-IO.RES.CSV.IN-016** If a cell of a column of numbers is formatted as a date in the workbook, then the import shall refuse it, also with a map: a spreadsheet turns a typed 10.01 into a day.
- **REQ-IO.RES.CSV.IN-017** If a row has a cell to the right of the last heading, in a table separated by commas also an empty one, or a lower limit above its upper limit, or a text with a comma beside numeric cells in the same column of a workbook, then the import shall refuse the row, also with a map.
- **REQ-IO.RES.CSV.IN-018** If the columns are separated by commas, no number has a decimal point, and a column of digits stands behind a column of numbers, or in front of measured values of which one starts with 0 or behind a sign, then the recognition shall refuse the table, because the comma can be the decimal mark; if whole numbers stand in front of other whole measured values, the answer shall say with an example how the table would have to be read.
- **REQ-IO.RES.CSV.IN-020** If a cell that is read is a date in a column of names, a truth value or an error of the workbook, then the import shall refuse the row, also with a map.
- **REQ-IO.RES.CSV.IN-021** If a line between the results names another unit than the one of the table, or one where the table has none, or the lines above the headings name two lengths (with a reading made for the file: REQ-030), then the import shall refuse the table, also where bad rows may be left out.
- **REQ-IO.RES.CSV.IN-022** If a result takes its unit of length from the table or from the caller and its name can be that of an angle, then the answer shall name the result, its line and the unit on a line of its own.
- **REQ-IO.RES.CSV.IN-023** When a number of a workbook that is no whole number of 16 digits or more has more than 15 significant digits, the import shall read the number with 15, as a spreadsheet shows it, and the answer shall name how many there are and the first with both numbers. Whole numbers of that length, such as those of parts, shall keep their digits.
- **REQ-IO.RES.CSV.IN-024** If a sheet, a row or a column that is read is hidden in the workbook, or the format of a number shows a percent sign, a scale or a text beside it that is not the unit of the row, then the answer shall say so for each such format with the first place; if the format shows another length than the unit of the row, whoever stated that unit, or degrees, or a percent sign beside the unit %, the import shall refuse the row.
- **REQ-IO.RES.CSV.IN-025** Without a map, a unit in a column shall be read by its known spelling and the answer shall name each spelling that was changed; a word such as `none` shall mean no unit; a word that differs by one letter from a unit of length or an angle shall be refused; any other word shall be kept and named as unknown.
- **REQ-IO.RES.CSV.IN-026** If the results have several units, then the answer shall count the results of each of the first 15 units in one line, say how many more units there are, and show the first result of each.
- **REQ-IO.RES.CSV.IN-027** If results have no unit because their names are those of angles, then the answer shall name them.
- **REQ-IO.RES.CSV.IN-028** Without a map, a number with a unit behind it, as the reports of this program write it, shall be read if the unit is that of its row, and refused if it is not; a word such as `none` below a nominal or a limit shall count as an empty cell.
- **REQ-IO.RES.CSV.IN-029** If the numbers below the limits are allowed deviations by the numbers of their rows, or can be and no row shows that they are limits, then an import by a reading shall fail with `limits_are_deviations`, also by one without `file`; an import without a map or a reading shall leave them out and say which of the two it is with a line; an import by a map shall read them and say so. If a row can be read both ways and other rows show limits, or more rows hold their value than are in doubt and no value without a nominal is more than 100 times as large as both of its limits, then its limits shall be kept and the answer shall count such rows and name the first line.
- **REQ-IO.RES.CSV.IN-019** Every row shall be held against both meanings, limits and allowed deviations, by its nominal or, without one, by its value; rows that show the one beside rows that show the other shall be refused; limits on both sides of zero whose values lie outside shall not be taken as limits unless other rows of the table or most results of the same characteristic show it; a value of exactly 0 shall count only beside other values between the limits; rows that sum up others shall take part only where a map reads them.
- **REQ-IO.RES.CSV.IN-030** If a line above the headings names a unit of length, and the reading states another one or none for the whole table, then an import by that reading shall fail and name the line and what each states; for a reading with `file`, one line that names the unit of the reading is enough, and for one without `file` a unit of any other kind counts too where no line names that of the reading.
- **REQ-IO.RES.CSV.IN-031** If a number of a row stands below a heading that names a unit, and the unit of the row, whoever stated it, is not the same by what it measures and its size, then the import shall refuse the row, however the table is read; two lengths in a recognised table refuse the table (REQ-007). A row in a known unit of another kind below a heading with a length, such as degrees below `Actual [mm]`, is read.
- **REQ-IO.RES.CSV.IN-032** The unit in the heading of a limit or a nominal alone shall not be given to a value whose row names none.
- **REQ-IO.RES.CSV.IN-033** When rows are left out, each stored result beside which rows of its characteristic were left out shall say how many of them stand right before it, and how many behind it if it is the last one of its characteristic in the file. A row with a value that names no characteristic counts for every one, a line without either for none.
- **REQ-IO.RES.CSV.IN-034** If two headings of numbers that are read name different units, or with a map the caller gives another unit than such a heading names, or the heading of a limit or a nominal names another unit than the caller gives for the limits, then the import shall refuse the table.
- **REQ-IO.RES.CSV.IN-035** When a reading without `file` is used, a remark above the headings that names mm, cm, inch or µm for the table, and not a size such as `3 mm`, shall count as a line that names that unit (REQ-030).
- **REQ-IO.RES.CSV.IN-036** A known unit in the heading of the measured value, or without a map above the headings, shall be given by its known spelling to the rows that name none, also with a map; angles by their names get no length.
- **REQ-IO.RES.CSV.IN-037** A heading shall name a unit only in brackets at its end, or as its last word behind a blank, `_`, `-` or `in`, if what stands before it is as a whole a known name of numbers and the unit is one of length or angle; nothing else in a heading is interpreted.
- **REQ-IO.RES.CSV.IN-047** The answer shall name the first three headings of numbers that are neither a known name nor one with a unit, and the number of the others (`unit_of_heading_unclear`).
- **REQ-IO.RES.CSV.IN-038** Where every row of a characteristic was left out, the record of the import shall name the characteristic with the number of its rows.
- **REQ-IO.RES.CSV.IN-039** If a row has a limit or a nominal and the unit of that number is not known, then, except under REQ-048, the import shall fail with `limit_unit_unknown`, also where bad rows may be left out. Its unit is known from its own cell, from the parameter `limit_unit`, from its heading (REQ-037), or, where the heading is only a name or empty, from a unit that holds for every number of the row: that of a column of units, of a line above the table, of a reading, or of the parameter `unit`. It is not known if the heading of the number or of the value is one that REQ-037 does not interpret and the caller gives no unit.
- **REQ-IO.RES.CSV.IN-048** Where neither the caller nor anything in the file names a unit and every heading of its numbers is only a name or empty, or a row says that it has none and nothing names one for its limits, the import shall read the row and compare its numbers as they are written; where the file has no unit, the answer says so (`unit_not_stated`).
- **REQ-IO.RES.CSV.IN-049** A refusal by REQ-039 or REQ-040 shall cover all that these leave open in the table, naming at most six headings and saying that there are others, and, except under REQ-042, show the finished command with every parameter that is needed and the members for a call; where no parameter helps, it says what to change in the file.
- **REQ-IO.RES.CSV.IN-040** If a row has a limit or a nominal, and either the unit of that number is known and nothing says the unit of the value or that it has none, or the row names no unit and other rows or headings of the table do, then the import shall refuse the row with `value_unit_unknown`, which leaves out only the row where bad rows may be left out.
- **REQ-IO.RES.CSV.IN-041** When the caller gives the unit of the limits, the import shall refuse each row with a limit or a nominal whose unit is another one, of any kind, or none.
- **REQ-IO.RES.CSV.IN-050** When the caller says `row` for the unit of the limits, the import shall take the unit of each row for that of its limits and nominals.
- **REQ-IO.RES.CSV.IN-051** The record of the import shall hold what the caller said of the unit of the limits.
- **REQ-IO.RES.CSV.IN-042** If a line without a value, above, between or below the rows, the cells of a column of units that is not read, the heading of a name, or a heading that REQ-037 does not interpret names a unit that measures the same as the unit of a row in another size, or, except for the last of these, any unit where the row has none and nothing says so, then the import shall not take the unit of that row for that of its limits and nominals, also where the caller gives the unit of the rows. A number before a unit, as in `3 mm`, is a measurement and names none; the heading of any other column that is not read is named in the answer, and neither it nor the text below it is interpreted.
- **REQ-IO.RES.CSV.IN-052** A refusal by REQ-042 shall quote the place and offer no finished command for the table, nor for a folder with it.
- **REQ-IO.RES.CSV.IN-043** If a unit in the cell of a number, or shown beside it by its format, is not the same by what it measures and its size as that of the value, then the import shall refuse the row; a number shown as a percentage of itself is not in the unit of one with a percent sign behind it.
- **REQ-IO.RES.CSV.IN-053** An angle by its name shall be held against its limits like any other value.
- **REQ-IO.RES.CSV.IN-044** When limits or nominals are taken in the unit of their row because a column of units says so and no heading does, the answer and a report over the results shall say so.
- **REQ-IO.RES.CSV.IN-045** If headings that differ from the first ones stand further down in a table that is read by a map, then the import shall refuse the table, also where bad rows may be left out.
- **REQ-IO.RES.CSV.IN-046** What the caller said of the limits shall count for a later table with the same headings that is read by the same map or, without a map, by the reading of an earlier table, unless the caller says something else, or the later file names another unit beside its headings (REQ-042) or in a heading that REQ-037 does not interpret; a row without a unit among others that have one is refused all the same (REQ-040), and for a map without a row of headings nothing is remembered.
- **REQ-IO.RES.CSV.IN-054** When an earlier word of the caller counts for a table, the answer shall say so (`limits_as_before`).
- **REQ-IO.RES.CSV.IN-055** Where a map or a reading names a column `lower_deviation` or `upper_deviation`, the import shall take the sum of the nominal and that deviation, without rounding, as the limit, and keep the deviation of the file beside it.
- **REQ-IO.RES.CSV.IN-056** Where a map or a reading names a column `deviation` and none for the measured value, the import shall take the sum of the nominal and that deviation as the value, and keep the deviation of the file beside it.
- **REQ-IO.RES.CSV.IN-057** If a row states a deviation of REQ-055 or REQ-056 and no nominal, or a lower deviation that is not below the upper one and has no minus, then the import shall refuse the row (`nominal_missing`, `deviations_unsigned`).
- **REQ-IO.RES.CSV.IN-058** If the headings or numbers of a table without a map say that its tolerances are deviations, then the import shall take them as no limits; beside a nominal, its answer names what to add to the reading (`lower_deviation`, `upper_deviation`).
- **REQ-IO.RES.CSV.IN-059** If every stated tolerance of a row other than 0, or its value, is given as a deviation and is nearer to a nominal other than 0 than to 0, then the import shall refuse the row (`deviations_are_sizes`).
- **REQ-IO.RES.CSV.IN-060** Where a map or a reading says of all limits, or a column of it for a row, that they are `sizes` or `deviations` (`limits_are`), the import shall take them for that without judging their numbers, and the word of a row shall go before that of the table.
- **REQ-IO.RES.CSV.IN-061** If the column of `limits_are` has another word in a row, then the import shall refuse the row (`limits_are_unknown`).

## Acceptance criteria

- **AC-1** Given `fixtures/io/res/csv/in/cmm_export.csv` (semicolon, decimal comma, 40 rows) and map `user_map.json`, when `fid import results-csv --source root://in/cmm_export.csv --map root://in/user_map.json --source-software "VendorC 2" --json` runs, then 40 transcribed results are committed and the journal event holds the map ID, version and digest.
- **AC-2** Given no `--map`, then `cmm_export.csv` gives the same values as with its map, and the answer names its three columns; (error path) given a table with the headings `Pos;Länge`, then `headings_not_recognised` names them and shows the way with a map.
- **AC-3** (error path) Given `missing_actual.csv` with an empty required `actual` on line 7, then `malformed` naming line 7 and column `actual`; with `--skip-bad-rows`, 39 results and one dropped row in the report.
- **AC-4** Given `readings.xlsx` sheet `Data` with the same table and two formula cells, when imported with `--sheet Data`, then results equal AC-1's and the report has two `formula_cached_value_used` warnings.
- **AC-5** Given value text `0,0100` in a decimal-comma dialect, then the stored text is `0.0100`.
- **AC-6** (replay) Given AC-1's journal, when replayed exactly, then `IDENTICAL`.
- **AC-7** Given `cmm_export.csv` and no map, when the import runs in a script, then nothing is journaled and the answer has the reading and the command; when that command runs, then the project holds the same 40 results as with the map, and the journal event has the reading.
- **AC-8** (error path) Given the command of AC-7 and a file in which one digit was changed since, then it fails with `reading_of_another_file` and stores nothing.
- **AC-9** Given the program at a terminal, when the answer to its question is `y`, then the results are stored; when it is empty, `n` or the end of the input, then nothing is.
- **AC-10** (error path) Given a workbook with a date in the column `Istwert [mm]`, a text `1,234` beside numbers, a row with one cell too many, or a lower limit of 10.05 beside an upper one of 9.95, then each is refused with its cell and heading, with and without a map.
- **AC-11** (error path) Given `Characteristic,Actual,Nominal` with the row `Bore,10,01`, or `Feature,Nominal,Actual` with `Bore,10,5` and `Pin,9,95`, then the table is refused.
- **AC-12** Given a table whose reading was changed by hand and stored, when another file with the same headings is imported without a reading, then the changed reading is offered, bound to the new file.
- **AC-13** (error path) Given an earlier reading with the unit mm and a table with the same headings below `Units: inch`, when the table is imported without a reading, then inch is offered; given a table with a line `Units: inch` between its rows after millimetres, then it is refused.
- **AC-14** (error path) Given `Characteristic;Part;Actual;Unit;Lower limit [mm];Upper limit [mm];Status` with the row `Bore;1;5.1;dm;1;10;OK`, or nm, uin or `Hundertstel` in place of dm, or an empty cell, then the import is refused; with deg, N or `-` it is read.
- **AC-15** (error path) Given a reading without `file` that was made for a table below `Units: mm`, when it is used for the same table below `Units: inch`, then the import is refused and names the line.
- **AC-16** Given the units mm, inch, um, dm, none and `Hundertstel` in a column, in the heading of the value, or above the table, and limits with and without mm in their headings, when the table is read as CSV or as a workbook, without a map, by a reading with and without `file`, or by a map, then each result has the unit, the decision and the side that the test states for it, or is refused.
- **AC-17** Given 125 values in groups of five and one row without a readable value, when it is left out at the import, then the capability index is the one that comes out when that reading is excluded by hand; also if it is the last row of a file and the next file goes on.
- **AC-18** (error path) Given 261 headings of an upper limit, among them `USL (max)`, `USL ±0.1`, `USL mm*100`, `USL [N]` and `USL [mm]`, each over rows in 15 units and without one, when they are imported by a map, then a row is judged only below the headings that a hand-written list calls plain, and every other one is refused with `limit_unit_unknown`.
- **AC-19** Given `Characteristic;Actual [mm];Lower limit;Upper limit`, when it is imported, then it is refused and the answer shows `--limit-unit mm`; with it the results are shown, and the command that stores them has it too.
- **AC-20** (error path) Given limits without headings, a value without a unit beside `LSL [mm]`, the lines `Units;mm;um;um` and `Limits: um` above a table, a second column of units, a cell shown as `5.1 mm` beside one shown as `10 um`, and `Winkelhebel` in a table with `Actual [mm]`, when each is imported, then none is judged; with the word that the refusal proposes each is read.
- **AC-21** Given `Characteristic;Actual;LSL;USL` without any unit, or a row with the unit `-`, when it is imported, then the row is read, and the answer says so where the whole file states no unit.
- **AC-22** Given limits below plain headings beside a column of units, when they are imported and a report is made, then the answer has `limits_in_row_unit`, and the report says for how many source files the limits are in the unit of their row.
- **AC-23** Given a table whose limits were imported with `limit_unit` = mm, when the next one with the same headings comes without the word, by the same map or by none, then it is read in mm and the answer has `limits_as_before`; (error path) with `Limits: um` above it, or with another heading of a limit, it is refused.
- **AC-24** Given a characteristic of which every row was left out, then the record of the import has its name and the number of its rows in `characteristics_left_out`.
- **AC-25** (error path) Given a table by a map in which the headings of a second table stand below the rows, then it is refused, also where bad rows may be left out.
- **AC-26** Given four headings of numbers that are not plain and the word `row`, then the answer names three of them and that there is one more.
- **AC-27** Given the nominal 300, the deviations -0.01 and 0.01 and the values 300.001 and 299.5, when they are imported with `lower_deviation` and `upper_deviation`, then the limits are 299.99 and 300.01, the first is inside and the second below; (error path) without the nominal the row is refused.
- **AC-28** Given a wall of 0.5 with a lower limit of 0.2, when the map or the reading says `sizes`, then it is inside; given a nominal of 300, -0.01 and 0.01 and the word `Deviations` in the row, then the limits are 299.99 and 300.01, also if the map says `sizes`.

## Design

- **Registry command:** `import.results_csv@1` W2; params `source: RootHandle`, `map?: ColMapRef`, `sheet?: String`, `reading?: String`, `limit_unit?: String` (a unit, or `row`), `source_software?: String`, `source_version?: String`, `skip_bad_rows: bool = false`, `create_missing: bool = false`, `run?: RunId`, `stage?: StageId`, `dry_run: bool = false`; result `ImportReport` plus `{ record, results, dropped }`.
- **Data structures:** `RowSource` trait implemented for delimited text and workbook sheets.
- **Units:** module `csv::units` reads a unit as prefix, symbol and power, with products, quotients and a number in front (`cNm`, `N/mm`, `1/100 mm`), into its dimension and its size in SI units; hardness, numbers of pieces and the like are words of their own. Two units are one if both agree to 1e-7. `NM` is none, because it can be a torque or a length. Module `csv::limit_unit` says of a heading that it names a unit, is only a name, or is something else; the units that it can name are those of lengths and angles that the cells of a table have too, without `micrometer`, which is an instrument, `M` and `NM`.
- **Algorithm:** load map, or recognise the headings in one of the first 30 rows (module `csv::headings`, a list of whole headings in five languages; the separator is the one under which most are known) → choose row source (by detected format) → per row: required check, decimal normalisation (`,` → `.` only in decimal fields), `SourceRow` → `transcribe` → link → stage.
- **Reading:** one text of `key=value` pairs with commas between them, as `file=3f2a91c04d5e6f70,headings=0b1c2d3e4f506172,separator=semicolon,decimal=comma,characteristic=1,nominal=2,lower=3,upper=4,actual=5,all=mm`. `file` and `headings` are the first 16 hexadecimal digits of the SHA-256 of the bytes and of the headings; for a workbook the first one is made of the bytes and the name of the sheet. A column is a number, counted from 1. Keys of columns: `id`, `characteristic`, `feature`, `part`, `nominal`, `lower`, `upper`, `actual`, `unit`, `status`, `time`, `software`; `all` is the unit of the rows that state none, except of angles; `limits` is what the caller said of the limits (REQ-041). A person can change it, and can take `file` out: then it holds for every table with these headings unless REQ-030 refuses it, as a map does, which a program needs that reads one table for each part. The program never shows a reading without `file`.
- **Errors:** `reading_invalid`, `reading_of_another_file`, `reading_headings_missing`, `headings_not_recognised`, `headings_unclear`, `limits_are_deviations`, `unit_not_of_heading`, `units_contradict`, `limit_unit_unknown`, `limit_unit_invalid`, `value_unit_unknown`, `unit_in_cell`, `unit_unknown`, `colmap_invalid`, `malformed`, `source_software_required`, `limit_exceeded`, envelope errors.
- **Determinism:** D0.
- **Performance budget:** 10^5 rows in < 2 s [unverified until measured].
- **Crate:** `fid-io-res` (module `csv::in`).

## Test fixtures

`fixtures/io/res/csv/in/` CSV, TSV and XLSX files generated by a committed script (CC-BY-4.0).

## Build prompt

> In crate `fid-io-res`, add module `csv::in` registering `import.results_csv@1` (W2; CLI `fid import results-csv`, MCP `import_results_csv`) on the import skeleton. Read by a column map (journal ID, version, digest) or by the headings; read CSV/TSV with the map's dialect (64 KiB line cap) or one workbook sheet via `csv::xlsx` (cached values only, warn `formula_cached_value_used`); enforce required columns (`malformed` with line or sheet!cell and column, or drop with `skip_bad_rows`); require `source_software` when unmapped; normalise decimal comma to point in decimal fields only and record it; map rows through `trans::model::transcribe`; link by characteristic ID then name. CONSTITUTION §8: no panics, no unwrap. The unit of limits and nominals (parameter `limit_unit`) is decided once per row in `csv::limit_unit`. Tests AC-1..AC-26.

## Open questions

- None.

## Children

_Leaf: none._
