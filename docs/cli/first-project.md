# Your first project

`fid` reads and writes only in folders that the administrator of the computer has approved. So there is one step to do once, with administrator rights, before the first project.

## 1. Approve a folder

Choose the folder that will hold your projects, and create it. Then add it to the settings file of the computer:

| System | File |
|---|---|
| Linux | `/etc/fiducial/settings.json` |
| macOS | `/Library/Application Support/fiducial/settings.json` |
| Windows | not possible yet; it will be `C:\Program Files\Fiducial\settings.json` |

```json
{
  "format": "fid-settings/1",
  "values": {
    "bus.fs_roots": [
      { "id": "work", "kind": "export", "path": "/home/ada/metrology" }
    ]
  }
}
```

- `id` is the name you use for the folder. A project in it is then `root:work/<name>`.
- `kind` is `export` for a folder that `fid` may write to, and `import` for one that it may only read. Projects are created in an `export` folder.
- `path` is the full path of a folder that exists.

If the file exists already, add your folder to its list.

`fid` uses the file only if nobody but an administrator can change it, and says so if that is not the case. No `fid` command changes this setting, so whoever can only run commands of `fid`, such as an agent that is connected to it, cannot approve a folder.

The setting is no protection against programs that run under your user account. They can read and write your files without `fid`, and can start `fid` with other settings.

**Linux and macOS:** the file and the folder `fiducial` have to belong to `root`, without write permission for a group or for others, and must not be links. Files that `root` creates are like that as a rule. If they are not (on macOS write `/Library/Application Support` in place of `/etc`):

```sh
sudo chown root /etc/fiducial /etc/fiducial/settings.json
sudo chmod go-w /etc/fiducial /etc/fiducial/settings.json
```

If the file cannot be used, no command runs, because `fid` cannot know what the administrator wanted. `fid settings list-values`, `fid doctor` and the help still work, and the message says what is wrong. After a change, run `fid settings list-values` to see that the file is used.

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

- What is in `values` is a default for the computer. A user can change it where the setting allows that; the approved folders are a setting that only the administrator sets.
- What is in `locked` holds before everything else. `fid settings list-values` shows such a setting with the source `managed` and names the file.
- To lock something in a file with the format `fid-settings/1`, change the format to `fid-settings/2` too.
- A setting can be in one of the two only. A name that is no setting, or a wrong value in `locked`, stops `fid` with a message that names it.

**Windows:** this version does not read the settings file on Windows, because it cannot check yet that only an administrator can change it. So `fid` cannot create or open a project there. A file in `C:\ProgramData` will not be used later either: ordinary users can put files there.

## 2. Create the project

```sh
fid project create-project --target root:work/housing --label "Housing"
export FID_PROJECT=root:work/housing
```

`FID_PROJECT` names the project for the commands that follow. You can also give `--project root:work/housing` with each command, which wins over the variable.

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

**Inches and radians.** Results are shown in millimetres and degrees. Each user can change that for themselves; the project and its values stay the same:

```sh
fid settings set-value --key units.length --scope user --value '"in"'
fid settings set-value --key units.angle --scope user --value '"rad"'
```

`--si` shows every number in SI, and `--json` always is SI. What you type is never taken from these settings: a length, an area or an angle needs its unit, so that a script means the same for everyone. Write `--max-distance 0.5mm` or `--max-distance 0.02in`, and a list as `--bands -0.3mm,0,0.3mm`. `0.5` alone is refused, and the message says what to type; only `0` may stand alone. In JSON, as in `--params` or in a list of points such as `[[0,0,0.05]]`, a number is in SI: metres, square metres or radians.

## 4. Undo and check

```sh
fid journal undo
fid journal redo
fid journal verify-chain
```

Undo adds an entry to the journal and deletes none. It does not undo the creation of the project, and it does not go back past a `save-project-as` of the project: what you did before the copy stays.

## 5. Open, copy and close

```sh
fid project open-project --source root:work/housing
fid project save-project-as --target root:work/housing-copy
fid project close-project
fid project list-projects
```

`open-project` checks the project and shows what it is. It does not change which project the next command uses: `FID_PROJECT` and `--project` do. Every command opens the project and closes it again, so `close-project` is only needed to add a checkpoint before you copy or archive the folder.

`list-projects` shows the projects that you created, opened or copied on this computer, the latest first.

A new project and a copy go into a folder of their own. `fid` refuses a target inside another project.
