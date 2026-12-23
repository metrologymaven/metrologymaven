# From installation to the first report

You measure one block: how high it is, and how wide its hole is. You need no measuring machine; the
numbers are given here. Install `fid` first: [Installing the command line](../deploy/install.md).

Type the commands of the grey boxes into a terminal (on Windows: PowerShell). The box below each one shows the
answer, with `…` for what is left out here. Nothing is sent over the network.

## 1. Is it there?

```sh
fid --version
```

```text
fid …
```

If the terminal does not know `fid`, open a new one. On Linux, log out of the computer and in again after the first
installation. On macOS, there is a line in the installation note to type once: see "The short name" there.

## 2. Allow two folders (once, as administrator)

`fid` reads and writes only in folders that an administrator of the computer has allowed. Make a folder for this
work, and in it the folders `projects` and `incoming`. Do that with your own account, for example in your user folder,
so that you may write there. Only the settings file needs an administrator, who saves this text in it, with the path of
your folder in place of `<folder>`:

```json settings
{
  "format": "fid-settings/1",
  "values": {
    "bus.fs_roots": [
      { "id": "work", "kind": "export", "path": "<folder>/projects" },
      { "id": "in", "kind": "import", "path": "<folder>/incoming" }
    ]
  }
}
```

| System | Settings file |
|---|---|
| Windows | `C:\Program Files\Fiducial\settings.json` |
| Linux | `/etc/fiducial/settings.json` |
| macOS | `/Library/Application Support/fiducial/settings.json` |

Write the path with `/`, on Windows too: `C:/Users/ada/metrology/projects`. If the file is there already, add the two
lines to its list. No `fid` command can change this list.

If the administrator makes the folder, you need the right to write in it. A new folder directly on drive `C:` normally
gives that to everybody with an account on the computer. On Linux and macOS the administrator has to give the folder to
you: `sudo chown -R <your name> <folder>`.

After this step nothing here needs an administrator.

`fid` writes to an `export` folder and only reads from an `import` folder. From now on `root:work/` means the first
one and `root:in/` the second.

## 3. Make a project

```sh
fid project create-project --target root:work/block --label "Block"
```

```text
project.create_project@1: committed
journal entry: sha256:…
project <project> in root:work/block: Block
result: {…"project":"<project>"}
```

`committed` means that it is saved. Tell this terminal which project you work in. On Linux and macOS:

```sh
export FID_PROJECT=root:work/block
```

On Windows:

```powershell
$env:FID_PROJECT = "root:work/block"
```

Now say what you measure. Every answer has an ID, a long number with dashes. Copy it into the next command where
that shows a name in `<` `>`.

The part, and the version of its drawing:

```sh
fid project create-part --label "Block"
```

```text
project.create_part@1: committed
journal entry: sha256:…
result: {"part":"<part>"}
```

```sh
fid project create-revision --part <part> --label A
```

```text
project.create_revision@1: committed
journal entry: sha256:…
result: {…"revision":"<revision>"…}
```

The plan, which says what is measured, and a run, which is one time that you measure by it:

```sh
fid project create-plan --revision <revision>
```

```text
project.create_plan@1: committed
journal entry: sha256:…
result: {…"plan":"<plan>"…}
```

```sh
fid project create-run --plan <plan> --revision <revision>
```

```text
project.create_run@1: committed
journal entry: sha256:…
result: {…"run":"<run>"…}
```

A stage holds the measurements of one piece:

```sh
fid project add-stage --run <run> --label "Piece 1"
```

```text
project.add_stage@1: committed
journal entry: sha256:…
result: {"stage":"<stage>"}
```

## 4. Enter the points

Each point is `x y z`, and `;` stands between points. Four points on the top, four on the bottom, four in the hole:

```sh
fid geo create-point-set --name "Top points" --unit mm --coordinates "5 5 20.01; 55 5 20.02; 5 35 20.00; 55 35 20.01"
```

```text
geo.create_point_set@1: committed
journal entry: sha256:…
result: {…"element":"<top-points>","points":4}
```

```sh
fid geo create-point-set --name "Bottom points" --unit mm --coordinates "5 5 0; 55 5 0; 5 35 0; 55 35 0"
```

```text
geo.create_point_set@1: committed
journal entry: sha256:…
result: {…"element":"<bottom-points>","points":4}
```

```sh
fid geo create-point-set --name "Hole points" --unit mm --coordinates "35.01 20 10; 30 25.02 10; 25 20 10; 30 15 10"
```

```text
geo.create_point_set@1: committed
journal entry: sha256:…
result: {…"element":"<hole-points>","points":4}
```

When you have many points, put them in a file instead. Save this as `corner.json` in the folder `incoming`. In such a
file, points are in metres:

```json corner.json
{ "name": "Corner points", "points": [[0, 0, 0.01], [0, 0.02, 0.01], [0, 0, 0.015], [0, 0.02, 0.015]] }
```

```sh
fid geo create-point-set --params root:in/corner.json
```

```text
geo.create_point_set@1: committed
journal entry: sha256:…
result: {…"element":"<corner-points>","points":4}
```

## 5. Fit planes and a circle

```sh
fid fit ls-plane --element <top-points> --name "Top"
```

```text
fit.ls_plane@1: committed
journal entry: sha256:…
result: {…"element":"<top>","feature":{"kind":"plane",…"p":[0.03,0.02,0.02001]}…}
```

```sh
fid fit ls-plane --element <bottom-points> --name "Bottom"
```

```text
fit.ls_plane@1: committed
journal entry: sha256:…
result: {…"element":"<bottom>","feature":{"kind":"plane",…}…}
```

```sh
fid fit ls-circle3 --element <hole-points> --name "Hole"
```

```text
fit.ls_circle3@1: committed
journal entry: sha256:…
result: {…"element":"<hole>","feature":{…"kind":"circle3",…"r":0.005007506246250359}…}
```

**Answers are always in metres**, whatever unit you typed. The radius `r` is 0.0050075 m, so the hole is
10.015 mm wide. `fid` cannot compare the diameter of a fitted circle with its limits yet; you do that yourself.

## 6. Measure the height

The height is the distance between the two planes. The drawing asks for 20 mm, 0.05 mm more or less. Two measured
faces are never exactly parallel, so say how much they may differ: 0.1 degrees.

```sh
fid construct relate-elements --name "Height" --variant plane_plane_distance --inputs <top> --inputs <bottom> --angular-threshold "0.1 deg" --nominal "20 mm" --lower-deviation "-0.05 mm" --upper-deviation "0.05 mm"
```

```text
construct.relate_elements@1: committed
journal entry: sha256:…
result: {…"element":"<height>",…"length":0.02001,…}
```

The block is 20.01 mm high. `fid` keeps the limits with the value. This answer does not say whether the value is
within them; the report in step 9 does.

You can look at a value again at any time:

```sh
fid project show-value --id <height>
```

```text
project.show_value@1: computed
result: {…"state":"current","type":"relation.length",…"length":0.02001,…"target":{"lower_deviation":"-0.05 mm","nominal":"20 mm","upper_deviation":"0.05 mm"}}}
```

## 7. Bring in results from another program

Save this table as `results.csv` in the folder `incoming`:

```csv results.csv
id,name,nominal,lower,upper,actual,unit
1,Height,20,19.95,20.05,20.01,mm
2,Hole diameter,10,10,10.1,10.015,mm
3,Width,60,59.9,60.1,60.14,mm
```

`fid` does not guess what a column means. This second file, `columns.json` in the same folder, tells it:

```json columns.json
{
  "schema": "colmap@1",
  "id": "example.block",
  "version": "1.0.0",
  "layout": "long",
  "dialect": {
    "delimiter": "comma",
    "decimal_mark": ".",
    "header": true,
    "quote": "rfc4180",
    "encoding": "utf-8",
    "line_ending": "lf"
  },
  "columns": [
    { "field": "characteristic_id", "header": "id", "required": true },
    { "field": "characteristic_name", "header": "name", "required": false },
    { "field": "nominal", "header": "nominal", "required": false },
    { "field": "lower_limit", "header": "lower", "required": false },
    { "field": "upper_limit", "header": "upper", "required": false },
    { "field": "actual", "header": "actual", "required": true },
    { "field": "unit", "header": "unit", "required": true }
  ]
}
```

On Windows, write `"line_ending": "crlf"` in place of `"line_ending": "lf"`.
That is how lines end in a file from Notepad. When the two do not agree, `fid` answers `malformed at byte 0`.

```sh
fid import results-csv --source root:in/results.csv --map root:in/columns.json --create-missing true --source-software "Spreadsheet"
```

```text
import.results_csv@1: committed
journal entry: sha256:…
result: {"dropped":[],…"entity_counts":{"results.transcribed_result":"3","results.transcription_record":"1"},…"warnings":[],…}
```

All three rows are in the project and nothing was dropped. This answer does not compare them with their limits either.

## 8. Take something back, and check the record

`fid` writes down every step in the journal of the project. The last step can be taken back, and brought back:

```sh
fid journal undo
```

```text
journal.undo@1: committed
journal entry: sha256:…
result: {"from":"sha256:…","to":"sha256:…"}
```

```sh
fid journal redo
```

```text
journal.redo@1: committed
journal entry: sha256:…
result: {…}
```

This finds damage and simple changes to the journal. Somebody who rewrites all of it is not found this way:

```sh
fid journal verify-chain
```

```text
journal.verify_chain@1: computed
result: {…"ok":true}
```

## 9. The report

Make a report from a template that lists every characteristic:

```sh
fid report apply-template --template tmpl:char-table --title "Block"
```

```text
report.apply_template@1: committed
journal entry: sha256:…
result: {…"report_id":"<report>"…}
```

Write it as a PDF into the folder `projects`:

```sh
fid report export-pdf --root root:work --name block.pdf --resolved <report>
```

```text
report.export_pdf@1: committed
journal entry: sha256:…
result: {…"name":"block.pdf"…"warning_count":0…}
```

Open `block.pdf`. It says that 1 of 4 values is outside its limits: the width, 60.14 mm, where 60.1 mm is the most
that is allowed. The other three are inside: the height and the hole diameter from the table of step 7, and the height
that `fid` measured itself in step 6. For each value, the report says where it comes from.

- **The report does not decide whether the block is good**, because the uncertainty of the values is not known.
- At its end it names what the project has and the report does not show, such as the points and the fitted planes.

The first page also names what nobody stated yet: the drawing, the serial number, who measured and the measuring device.
Say it once for the project, for example with
`fid project set-metadata --target project --set '{"drawing_number":"D-12","drawing_revision":"C","serial_number":"SN 8","measured_by":"M. Weber","device":"CMM 3"}'`.
There is also `part_number`. In PowerShell before version 7.3, put the text after `--set` into a file instead:
`fid project set-metadata --help` shows how.

To leave a value out of the report, for example one from a wrong file, name it and say why:
`fid report exclude-result --result "Width" --reason "wrong file"`. The value stays in the project, and the first page
says who left out what and why. `fid report include-result --result "Width"` puts it back.

The same report for other programs:

- `fid report export-html --root root:work --name block.html --resolved <report>` for a browser.
- `fid report export-spreadsheet --root root:work --name block.xlsx --resolved <report>` for a spreadsheet.
- `fid report export-csv --root root:work --base block --resolved <report>` for a file of plain text for each table.
  A spreadsheet that is set to decimal commas, as in Germany, reads `20.013` in such a file as 20013. For it, take the
  `.xlsx` file, or add `--decimal-mark comma`.

## When something does not work

- An answer with `failed` changed nothing. Read the line that begins with `error`, correct the command and send it again.
- `fid <group> --help` lists the commands of a group, for example `fid project --help`. With a command too, for
  example `fid fit ls-plane --help`, it explains what you can give it.
- `fid doctor` checks the computer and the installation.
- More about projects: [Your first project](first-project.md).
