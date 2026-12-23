# Your first project

New here? [From installation to the first report](first-report.md) takes you through one small job.

## 1. Your folders

`fid` reads and writes only in folders that you have allowed. You have two from the start, below `Metrology Maven` in your documents. The first project makes them:

| Folder | In commands | For |
|---|---|---|
| `projects` | `root:projects/<name>` | Your projects, and files that `fid` writes |
| `incoming` | `root:incoming/<file>` | Files that `fid` reads, such as scans and CAD models |

To use another folder, allow it. No administrator is needed:

```sh
fid settings add-folder --kind export --path /data/metrology
fid settings list-folders
fid settings remove-folder --id metrology
```

- `--kind` is `export` for a folder that `fid` writes to, and `import` for one that it only reads. Projects are created in an `export` folder. For a folder that serves both, add it twice, once with each kind; each has a name of its own.
- `--path` is the full path. The folder is made if it is not there.
- `--id` is the name in commands, here `root:metrology/`. Without it, `fid` makes one from the name of the folder.
- `remove-folder` deletes nothing on the disk. `fid` only stops using the folder.

An assistant that is connected to `fid` can do the same. Who added a folder, and when, is in your settings, and `list-folders` shows it. An app or an assistant that is running uses a new folder at once.

Some folders cannot be allowed: a whole disk, folders of the system and of programs, your home folder as a whole and the folders in it where programs keep their settings. If a link is put in the place of a folder later, `fid` does not use the folder any more.

If your documents are kept in step with a cloud service such as OneDrive or iCloud, allow a folder outside of them for your projects. The end of this page says why.

If the settings file is damaged, `list-folders` says so. The next `add-folder` starts a new list, keeps the damaged file beside the new one and tells you its name.

The list is no protection against programs that run under your user account. They can read and write your files without `fid`, and can start `fid` with other settings. A program that exchanges folders while `fid` opens a project can also make it open another folder than the one that you allowed.

### For administrators: folders for everybody, and limits

What is in the settings file of the computer holds for everybody who uses it:

| System | File |
|---|---|
| Linux | `/etc/fiducial/settings.json` |
| macOS | `/Library/Application Support/fiducial/settings.json` |
| Windows | `C:\Program Files\Fiducial\settings.json` |

```json
{
  "format": "fid-settings/1",
  "values": {
    "bus.fs_roots": [
      { "id": "work", "kind": "export", "path": "/srv/metrology" },
      { "id": "in", "kind": "import", "path": "/srv/incoming" }
    ],
    "bus.folder_limit": "any"
  }
}
```

`bus.fs_roots` lists folders, with the same meaning of `id`, `kind` and `path` as above. They have to exist. `bus.folder_limit` says which folders users may allow themselves:

| `bus.folder_limit` | Users may allow |
|---|---|
| `"any"` | every folder, as without a settings file |
| `["/srv", "/data"]` | folders in these |
| `[]` | none |
| not there, but `bus.fs_roots` is | none |

Write the place itself in both settings. `fid` follows a link in such a path only if the link and every folder above it belong to `root` and nobody else can write to these folders, as with `/tmp` on macOS. On Windows it follows none. With any other link the folder allows nothing, because whoever can change the link could move your limit; the refusal names the link. For `bus.fs_roots` that holds unless `bus.folder_limit` is `"any"`.

A name that no setting has, such as `bus.folder_limits`, has no effect in `values`, and in a folder of the limit that is not there nobody can have one. `fid settings list-folders`, under `notes`, and `fid doctor` say so.

`fid` uses the file only if nobody but an administrator can change it, and says so if that is not the case. No `fid` command changes these settings.

**Linux and macOS:** the file and the folder `fiducial` have to belong to `root`, without write permission for a group or for others, and must not be links. What `root` creates there is like that as a rule. On Linux:

```sh
sudo mkdir /etc/fiducial
sudo nano /etc/fiducial/settings.json
sudo chmod 755 /etc/fiducial
sudo chmod 644 /etc/fiducial/settings.json
```

On macOS, where the quotation marks are needed because of the blank in the name:

```sh
sudo mkdir "/Library/Application Support/fiducial"
sudo nano "/Library/Application Support/fiducial/settings.json"
sudo chmod 755 "/Library/Application Support/fiducial"
sudo chmod 644 "/Library/Application Support/fiducial/settings.json"
```

The last two lines let everybody read the file. Without that, `fid` stops with "permission denied" for everybody but `root`.

If the file cannot be used, no command runs, because `fid` cannot know what the administrator wanted. `fid settings list-values`, `fid doctor` and the help still work, and the message says what is wrong. After a change, run `fid settings list-values` to see that the file is used.

**If `fid` says that others can change the file or the folder,** do not just correct the owner and the permissions. Somebody may have written to the file already, and a program that opened it before can still write to it. Make both anew. On macOS write `"/Library/Application Support/fiducial"` in place of `/etc/fiducial`, with the quotation marks:

1. Move the old folder away: `sudo mv /etc/fiducial /etc/fiducial.old`
2. Create the folder and the file as above. Look at the old file, and take over only the folders and destinations that you know and want. Do not copy or move the file itself.
3. If `fid` still says it, set the permissions of the new ones: `sudo chmod 755 /etc/fiducial` and `sudo chmod 644 /etc/fiducial/settings.json`
4. Delete the old folder: `sudo rm -r /etc/fiducial.old`

### Settings that nobody may change

An administrator can lock settings for everybody on the computer. Write them under `locked`, and use the format `fid-settings/2`:

```json
{
  "format": "fid-settings/2",
  "description": "Fleet settings 7",
  "values": {
    "bus.fs_roots": [{ "id": "work", "kind": "export", "path": "/home/ada/measurements" }]
  },
  "locked": {
    "report.grid_pitch": 25
  }
}
```

- What is in `values` is a default for the computer. A user can change it where the setting allows that; `bus.fs_roots` and `bus.folder_limit` only the administrator sets, so they hold in either of the two.
- What is in `locked` holds before everything else. `fid settings list-values` shows such a setting with the source `managed` and names the file.
- A locked `bus.own_folders` is the list of folders of every user, and nobody can add to it. `[]` allows none but those of `bus.fs_roots`.
- To lock something in a file with the format `fid-settings/1`, change the format to `fid-settings/2` too.
- A setting can be in one of the two only. A name that is no setting, or a wrong value in `locked`, stops `fid` with a message that names it. A wrong `bus.fs_roots` or `bus.folder_limit` stops it in `values` too. An assistant or an app that runs already opens no file any more from then on.
- A project that is open when you forbid its folder stays open and can be changed until the program that has it open closes it or ends. End such programs if the change has to hold at once, `fid mcp` too.

**A file `policy.toml`** in the same folder is not read by any version of `fid`. `fid` does not run while it is there. Move what it locks into `locked` of `settings.json`, and remove it.

**Containers:** a container often does not know the user `root` of the computer. Without the folder `fiducial` everything works there, with the folders of the user. With it, the settings are not used if the container cannot show who can change them. Run `fid` outside of the container then, or start the container so that it knows that user.

**Windows:** the folder `Fiducial` and the file have to belong to the group Administrators, and nobody but administrators may change them. That is so for what an administrator makes in a command window or a PowerShell window that was opened with "Run as administrator":

```bat
mkdir "C:\Program Files\Fiducial"
notepad "C:\Program Files\Fiducial\settings.json"
```

In the file, write a path with two backslashes: `"path": "C:\\Users\\ada\\metrology"`.

Create the file there and do not move it there from another folder, because a moved file keeps the rights that it had. What was said above about making both anew holds on Windows too. A file in `C:\ProgramData` is not used, because ordinary users can put files there.

If `fid` says that users who are not administrators can change a folder that you made yourself, it was made in another way, for example from Git Bash, and belongs to your account alone. If nobody else can have written there, correct it in a window that was opened with "Run as administrator":

```bat
icacls "C:\Program Files\Fiducial" /setowner *S-1-5-32-544 /T
icacls "C:\Program Files\Fiducial" /reset /T
```

## 2. Create the project

```sh
fid project create-project --target root:projects/housing --label "Housing"
export FID_PROJECT=root:projects/housing
```

In PowerShell on Windows the second line is `$env:FID_PROJECT = "root:projects/housing"`.

`FID_PROJECT` names the project for the commands that follow. You can also give `--project root:projects/housing` with each command, which wins over the variable.

## 3. Work in it

Each command prints the ID of what it made. Use it in the next command in place of `<part>`, `<revision>` and `<plan>`. With `--json` the answer is one line of JSON.

```sh
fid project create-part --label "Housing"
fid project create-revision --part <part> --label A
fid project create-plan --revision <revision>
fid project create-run --plan <plan> --revision <revision>
fid project add-stage --run <run> --label "1"
fid geo create-point-set --name Top --unit mm --coordinates "0 0 0; 100 0 0; 0 50 0"
fid project list-elements
```

`--dry-run` shows what a command would do and writes nothing.

### Compare a scan with its nominal

Files are read only from a folder of kind `import`, such as `incoming`. Put both files there.

```sh
fid import file --source root:incoming/nominal.stl --unit mm
fid import file --source root:incoming/scan.stl --unit mm
fid project list-elements
```

`import file` finds the format from the content of the file: STL, PLY, OBJ and 3MF for meshes, STEP for CAD parts, and E57, LAS, LAZ, PTX, PTS, XYZ and CSV for point clouds. A file that does not say its unit of length, such as an STL, needs `--unit`. A table of points also needs `--role actual` or `--role nominal`, and which column is which if it has no headings; the refusal says so with an example. `fid import list-formats` lists the formats, and each has a command of its own with its options, such as `fid import mesh-stl --help`.

The list shows both meshes with the name they have in their file, which can be the same. If you list the elements after each import, you see which one is new.

```sh
fid align run-prealign --measured <scan> --reference <nominal>
fid align run-bestfit --measured <scan> --reference <nominal> --parent <alignment> --metric point_to_plane
fid align set-active --alignment <best fit>
```

`run-prealign` brings the scan near the nominal. If its `status` in `fid align list-alignments` is `ambiguous`, the part fits in more than one way, as a box does. Run it again with `--candidate-index` and the `rank` of the candidate that is right. To find it, look at `t` under `transform`: it is how far the candidate moves the origin of the scan, in metres. If the scan lay nearly where the nominal is, the right candidate has a small `t` and the others one of about the size of the part. This does not help when the origin is in the middle of the part or the scan lay somewhere else. Then say what you know: with `--up` and `--up-tolerance` which side was on top, and with `--allowed-axes` about which axes the part was turned. If two candidates are still left, take one, run the comparison, and check on a place that you know, such as a mark or a hole; if it is on the wrong side, take the other.

```sh
fid compare surface-cad --actual <scan> --nominal <nominal> --method normal --max-distance 2mm --max-angle 45deg
fid compare surface-bin --field <comparison> --bands -0.1mm,0.1mm
fid compare extreme-search --field <comparison> --count 1 --separation 5mm
fid compare point-add-labels-extremes --extremes <extremes>
```

Positive values are outside the material. The bands say which share of the surface is below, within and above the limits. The last two commands find and label the worst place on each side. To look at a place of your choice, give its position on the nominal, the direction out of the material and the limits. Three numbers are one text with commas, each length with its unit:

```sh
fid compare point-create --nominal <nominal> --position 15mm,15mm,20mm --direction 0,0,1 --search-radius 6mm --lower -0.1mm --upper 0.1mm --name Top
fid compare point-evaluate --points <point> --actual <scan>
```

`comparison` says whether the value lies within the limits. `statement` says in words what is in the file there: how many points taken for this face lie within and outside the limits, and how many the program cannot attribute, for example "All 212 points in the file that are taken for this face lie within the limits, in this alignment, which was fitted to this same scan." This is no decision that the part is good: a scan samples a surface, and nobody knows what lies between its points; and a best fit to a damaged scan spreads the damage over the part. `speaks_against` lists why not to rely on the value.

A report has the comparison and the places:

```sh
fid report apply-template --template tmpl:deviation-summary --title "First scan"
fid report export-pdf --resolved <report_id> --root root:projects --name first-scan.pdf
```

The PDF is in the folder `projects` of step 1. It names the places outside their limits first. The table `Places on scans` has the value, the limits, this statement and what speaks against the value. Each comparison has a picture in colours, with the highest deviation at `A` and the lowest at `B`. If the project has no colour map for the comparison, the report chooses the scale: the colours then show where the deviations are, not whether they are allowed. `--pictures false` leaves the pictures out.

Results are shown in millimetres, and with `--json` in metres. `--help` after each command says what it needs and what to do with what it made.

**Inches and radians.** Results are shown in millimetres and degrees. Each user can change that for themselves; the project and its values stay the same:

```sh
fid settings set-value --key units.length --scope user --value '"in"'
fid settings set-value --key units.angle --scope user --value '"rad"'
```

`--si` shows every number in SI with all its digits, and `--json` always is SI. What you type is never taken from these settings: a length, an area or an angle needs its unit, so that a script means the same for everyone. Write `--max-distance 0.5mm` or `--max-distance 0.02in`, and a list as `--bands -0.3mm,0,0.3mm`. `0.5` alone is refused, and the message says what to type; only `0` may stand alone. That holds in JSON that you type, too: `--points '["0mm","0mm","50mm"]'`. In a file, as for `--params`, a number is in SI: metres, square metres or radians.

## 4. Undo and check

```sh
fid journal undo
fid journal redo
fid journal verify-chain
```

Undo adds an entry to the journal and deletes none. It does not undo the creation of the project, and it does not go back past a `save-project-as` of the project: what you did before the copy stays.

## 5. Open, copy and close

```sh
fid project open-project --source root:projects/housing
fid project save-project-as --target root:projects/housing-copy
fid project close-project
fid project list-projects
```

At a terminal, `create-project`, `open-project` and `save-project-as` show the name, the folder and the ID of the project, each in a line of its own, and `list-projects` shows a table; `--show-ids` adds the IDs to it:

```text
Projects (1):
  Label    Handle             Last opened
  Housing  root:work/housing  2026-12-22T18:58:13Z
```

In a pipe or a file there is one line for each project instead, before the result as JSON:

```text
project 01a29cf0-fc87-75b0-873f-d624d8084919 in root:projects/housing: Housing
```

`open-project` checks the project and shows what it is. It does not change which project the next command uses: `FID_PROJECT` and `--project` do. Every command opens the project and closes it again, so `close-project` is only needed to add a checkpoint before you copy or archive the folder.

`list-projects` shows the projects that you created, opened or copied on this computer, the latest first.

A new project and a copy go into a folder of their own. `fid` refuses a target inside another project.

If the computer or `fid` stops in the middle of one of these two, nothing is damaged, but `fid` does not say it when it runs the next time:

- **`save-project-as`**: the copy can be there and complete, while the project does not say that it was copied. You can use the copy, or delete its folder and copy again.
- **An export**: the project can say that a file was exported, while the file is not there. Export it again.

## 6. If a project stays locked

Only one process at a time writes to a project. If `fid` says that the project is open for writing in a process, close that program or wait for it.

If `fid` says that the project is locked and names a different computer, it cannot see whether the project is still open there. Close it there. If the program ended there without closing the project, run `fid project close-project` for the project on that computer: that clears the lock.

If that computer no longer exists, if it is this one under an older name, or if it has no name of its own but only `localhost`, a person can clear the lock by hand. No command does it.

1. Make sure that no computer has the project open. Think of shared disks, and of computers that are started again from a backup.
2. Copy the project folder to a safe place.
3. Delete the file `lock` in the project folder. Do not change any other file there.
4. Run `fid journal verify-chain` for the project.

**Keep projects on a local disk of one computer.** `fid` does not write to a project on a network drive that it recognises. It does not recognise every kind; for some it says, once per project, that it does not know the drive. It cannot recognise a folder that a program such as Dropbox, OneDrive or Syncthing keeps the same on several computers. The lock does not reach the other computers there, so two of them can write at the same time and damage the project. If you use such a folder, only one computer may use the project, and only after the folder has finished copying. To pass a project on, close it and copy its folder.

## 7. If a project does not open

`fid` names the cause, and it does not change the folder. Keep the folder as it is until you know the cause: also a file that looks left over can belong to the project.

| The message contains | What it means | What to do |
|---|---|---|
| `not_a_project` | The folder has neither a file `format` nor a `project.db`. | Check the name of the folder. If the message names a folder `blobs`, a project may not have been copied completely: copy it again. |
| `not_permitted` | The operating system does not let you open the part that the message names. The project itself may be sound. | Ask the owner of the folder for access. |
| `part_missing` | A part of the project is not there, or `project.db` is empty. | If the project is still being copied, wait. If not, copy the whole project again. |
| `format_invalid` | Another program changed the file `format`. | Copy the file `format` again from where the project came from. |
| `leftover_journal` | Another program wrote to the database, or was interrupted while it did. Whether the project is damaged is not known. | Close that program and keep the file with the project. Use an earlier copy of the project. If there is none, copy the folder, let that program repair the copy, and run `fid journal verify-chain` for it. |
| `read_only_unavailable` | You may read the project but not write in its folder, and reading needs a small file there. | Copy the project to a folder of your own. |
| `schema_invalid` | `fid` read the database, and it is damaged, was changed by another program or was not copied completely. | Copy the whole project again, or use an earlier copy. |

The empty folders `tmp` and `kernels` may be missing after a copy. `fid` makes them again when it opens the project for writing. It says so for `kernels`: this version puts nothing there, but if a later version did, those files are missing after the copy.

## 8. Next

[first-program.md](first-program.md) records the steps of a measurement and runs them on the next part.

[first-scan.md](first-scan.md) brings a scan and the design into a project and compares them.
