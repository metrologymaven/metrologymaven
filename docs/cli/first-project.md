# Your first project

`fid` reads and writes only in folders that the administrator of the computer has approved. So there is one step to do once, with administrator rights, before the first project.

## 1. Approve a folder

Choose the folder that will hold your projects, and create it. Then add it to the settings file of the computer:

| System | File |
|---|---|
| Linux | `/etc/fiducial/settings.json` |
| macOS | `/Library/Application Support/fiducial/settings.json` |
| Windows | `C:\ProgramData\fiducial\settings.json`, or where Windows itself has its program data folder. The variable `ProgramData` does not change it. **Not used yet**, see below |

**Windows:** `fid` does not read this file yet, so no folder can be approved there and no project can be made. An ordinary user can create that folder too, and `fid` cannot yet check who did.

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

If the file exists already, add your folder to its list. Only an administrator should be able to change the file. No `fid` command changes this setting, so a script or an agent cannot approve a folder for itself.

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
