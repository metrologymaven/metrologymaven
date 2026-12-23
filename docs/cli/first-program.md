# Your first program

A program does the steps of one measurement again on the next part. This page records one, checks it, and runs it on a second part. It needs a project ([first-project.md](first-project.md)), here `root:work/bracket` in `FID_PROJECT`, and a folder with the files of the parts, here `root:parts`.

Every command prints the IDs that the next one needs. `fid <domain> <command> --help` says what each parameter is.

**Only a person can release a program.** `--confirm-human` asks the person at the computer to confirm. This version of `fid` cannot ask yet, so it refuses `--confirm-human` with `no_presence_provider`: you can record, change and check a program, but not try it out or release it.

## 1. Record

```sh
fid program record-start --title Bracket
fid import results-csv --source root:parts/part1.csv --map root:parts/map.json --create-missing true --source-software Caliper
fid export results-aqdef --stages active --target root:work/part1.dfq
fid report apply-template --template tmpl:char-table --title Bracket
fid report export-pdf --resolved <report_id> --root root:work --name bracket.pdf
fid program record-stop --shared root:parts/map.json
```

`record-stop` gives `program_id` and `draft_digest`. `--shared` lists what every part uses as it is, such as a nominal or a column map. Give it once for each of them. A file that you do not list belongs to the part, and every run names its own. An element that was in the project before you began to record, such as a nominal, has to be listed: without that `record-stop` refuses.

The digest stands for the state of the program that you have seen. Every command that changes the program needs the last one and gives a new one.

## 2. Make it fit for other parts

```sh
fid program lift-parameters --program <program_id> --expected-digest <draft_digest>
fid program check --program-id <program_id>
```

`lift-parameters` turns the files of the recorded part into parameters, such as `input_1`, and puts `{run}` into the names of the files that the program writes, so that a second run does not find them there. To have the serial in a name, write `{serial}` into the step with `fid program edit-update-step`: `fid program show --program <program_id> --view command` lists the steps with their `step_id`, and `--patch` takes the arguments of the step with the new name. It gives a new digest.

## 3. Release

```sh
fid program run --confirm-human --trial --program <program_id> --inputs '{"input_1":"root:parts/part2.csv"}'
fid program adopt-steps --confirm-human --all-unadopted --program <program_id> --reviewed-digest <draft_digest>
fid program register --confirm-human --program <program_id> --expected-digest <draft_digest>
fid program release --confirm-human --program <program_id> --expected-digest <draft_digest>
```

Steps that no confirmed person recorded have to be adopted: a person takes responsibility for them. Do it before you register. A registered program is not changed any more; `unregister` makes it a draft again.

## 4. Run it on the next part

```sh
fid program list-operator-programs
fid program run --program <program_id> --serial SN-2 --inputs '{"input_1":"root:parts/part2.csv"}'
fid program show-results --run <run_id>
```

Anybody can run a released program, unless one of its steps asks a person: then a person has to start it. The last lines of the answer say how the run ended, and why if it failed. Read `warnings` too: they say if the same file was measured before for another serial, if the file names another part than the serial, and what the import warned of. `list-runs` and the report say the first two again.

The report that a step of the program exports, here `bracket-<run_id>.pdf`, shows the part of the run and nothing of the recorded one. Its export comes last in a program, so that a run that fails before it leaves no report. If one of several exports failed, the others are there: ask `fid program get-run-state --run <run_id>` whether the run succeeded.

The results of a run are kept apart from those of every other part, in a place of their own, so `project list-elements` does not show them. `show-results` does, for characteristics and for elements with a value, such as fitted features. Look at `origin` and `same_outside`: a value that was typed in while recording is the same in every run and says nothing of the part. `list-runs` lists the runs, the newest first.

## 5. Many parts

```sh
fid program run-batch --program <program_id> --table root:parts/batch.csv
fid program show-batch
```

The table has one row for each part. Its header names the parameters, and a column `{serial}` holds the serials. If the batch was interrupted, `fid program resume-batch` measures the parts that are left. A part whose run was cut off is measured again from its first step. The files that the run had written get a new name, such as `SN-2-interrupted-<end of the run_id>.pdf`: no finished run stands behind them, so they count for nothing. A file with a name that the program needs and that no run of the batch has written stays as it is, and the part fails with its name: move it to another folder and resume again.
