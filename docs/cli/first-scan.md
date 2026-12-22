# Compare your first scan

This page takes a scan and its nominal from two files to deviations. It needs a project: see [Your first project](first-project.md), sections 1 and 2.

## 1. Approve the folder of your files

`fid` reads files only from a folder of the kind `import`. The folder of your projects is of the kind `export`, so files in it are refused with `root work is an export root`. Add a second folder to `bus.fs_roots` in the settings file, as in section 1 of the first page:

```json
{ "id": "scans", "kind": "import", "path": "/home/ada/scans" }
```

A file in it is then `root:scans/<name>`.

## 2. Import the nominal and the scan

```sh
fid import cad-step --source root:scans/bracket.stp
fid import mesh-stl --source root:scans/scan.stl --unit mm --role actual
```

An STL file does not say its unit, so you have to: `mm`, `cm`, `in` or another. PLY and OBJ files need it too; STEP and 3MF files have a unit of their own.

The role says what a mesh or a cloud is: `actual` for a scan, `nominal` for the design. A comparison refuses the two the wrong way round, and it can only do that if you state them. A STEP file is always the design and takes no role.

Each import prints a line about what it made:

```text
created nominal CAD body "block" (ID b053b9d2-1a7f-542c-ab15-edf9ba88f056), 6 faces, 100 x 60 x 40 mm
created measured mesh "scan" (ID 0a133953-a6fe-5ada-8ac9-1b193446d650), 5760 triangles, 100.26 x 60.425 x 39.278 mm
```

Check the size: a wrong unit shows there first. The name is that in the file, or the name of the file if it has none, and a second one of the same name gets a number. With `--name` you choose it yourself. The ID is what the next commands need, here `<nominal>` and `<scan>`. If your nominal is a mesh, import it with the command of its format and `--role nominal`, and use its ID in the same way.

`fid import list-formats` shows the formats that can be read.

## 3. Align the scan

```sh
fid align run-bestfit --measured <scan> --reference <nominal> --metric point_to_plane
```

The result has the ID of the alignment, and its `status` should be `ok`. The fit starts from where the scan is. If that is far from the nominal, bring it near first and give the ID of that alignment to `run-bestfit` as `--parent`:

- `fid align run-prealign --measured <scan> --reference <nominal>` finds the position without help, if the nominal is a mesh. It cannot use a CAD body yet.
- `fid align run-pick-pairs` uses points that you name on both, and works with any nominal.

If the status is `not_converged`, the alignment cannot be used for a comparison.

A best fit moves the scan to where the deviations are smallest on the whole, so it hides a part of a real offset. To keep the datums of the drawing, align by them, for example with `fid align run-rps-vector`.

## 4. Compare

```sh
fid compare surface-cad --actual <scan> --nominal <nominal> --alignment <alignment> --method shortest --max-distance "1 mm" --max-angle "45 deg"
fid compare surface-bin --field <field> --bands "-0.00005,0.00005"
```

The first command makes a field of deviations, whose ID is `element` under `outputs`. The second counts how much of the surface is below, within and above the limits, which are in metres.
