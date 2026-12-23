# A scan with labels and a report

The older version does this before an update, and the newer one has to go on with it. That is a test and no
instruction: `fid-xtask page-run` runs it in a folder in which docs/cli/first-report.md has been done, with
nominal.3mf and scan.3mf in `incoming`. The two files are from make.py. Later versions may say more, but what they
no longer read is a fault of the update.

The archives in `older` are such projects, each made by an older version and named after the commit of that version.
The walk of the update opens each of them with the newer version, since the two versions of a CI run are built from
one commit and store everything alike. Add one, as small as these, when a version changes what is stored:

- labels-b31e89d34: from before dd021ed30, which gave the labels more members.

```sh
fid project create-project --target root:projects/scan --label "Scan"
```

```text
project.create_project@1: committed
```

```sh
export FID_PROJECT=root:projects/scan
```

```powershell
$env:FID_PROJECT = "root:projects/scan"
```

```sh
fid import mesh-3mf --source root:incoming/nominal.3mf
```

```text
import.mesh_3mf@1: committed
```

```sh
fid project list-elements
```

```text
result: {"elements":[{"id":"<nominal>"…
```

```sh
fid import mesh-3mf --source root:incoming/scan.3mf
```

```text
import.mesh_3mf@1: committed
```

```sh
fid project list-elements
```

```text
result: {"elements":[{"id":"<nominal>"…{"id":"<scan>"…
```

```sh
fid compare surface-cad --actual <scan> --nominal <nominal> --method normal --max-distance 2mm --max-angle 45deg --alignment none
```

```text
compare.surface_cad@1: committed
result: …"element":"<comparison>"}]…
```

A label at a place, and one at the largest deviation.

```sh
fid compare point-add-label --source <comparison> --at 25mm --at 10mm --at 10mm
```

```text
compare.point_add_label@1: committed
```

```sh
fid compare extreme-search --count 1 --field <comparison> --separation 5mm
```

```text
compare.extreme_search@1: committed
result: …"element":"<extremes>"}]…
```

```sh
fid compare point-add-labels-extremes --extremes <extremes>
```

```text
compare.point_add_labels_extremes@1: committed
```

```sh
fid report apply-template --template tmpl:deviation-summary --title "Scan"
```

```text
report.apply_template@1: committed
result: …"report_id":"<report>"…
```

```sh
fid report export-csv --root root:projects --base scan --resolved <report>
```

```text
report.export_csv@1: committed
```
