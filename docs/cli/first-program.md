# Your first program

A program does the steps of one measurement again on the next part. This page records one, checks it, and runs it on a second part. It needs a project ([first-project.md](first-project.md)), here `root:work/bracket` in `FID_PROJECT`, and a folder with the files of the parts, here `root:parts`.

Every command prints the IDs that the next one needs. `fid <domain> <command> --help` says what each parameter is.

Whoever may write in the project may do every step here, a script and an AI assistant too. The project notes under each step who did it.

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
fid program run --trial --program <program_id> --inputs '{"input_1":"root:parts/part2.csv"}'
fid program adopt-steps --all-unadopted --program <program_id> --reviewed-digest <draft_digest>
fid program register --program <program_id> --expected-digest <draft_digest>
fid program release --program <program_id> --expected-digest <draft_digest>
```

The first command tries the program out on another part. `adopt-steps` says that somebody has looked at the steps and stands for them, under the name of whoever sends it. Do it before you register: a registered program is not changed any more, and `unregister` makes it a draft again. `fid` counts what is typed here as done by a script, because it cannot check that a person sits at the computer, so all steps need it.

## 4. Run it on the next part

```sh
fid program list-operator-programs
fid program run --program <program_id> --serial SN-2 --inputs '{"input_1":"root:parts/part2.csv"}'
fid program show-results --run <run_id>
```

A program with a step that asks something, such as a reading from a gauge, does not run from the command line, which cannot ask. The kiosk screen asks it, and an assistant gets the question with its unit and limits. The report says who entered the answer. The last lines of the answer say how the run ended, and why if it failed. Read `warnings` too: they say if the same file was measured before for another serial, if the file names another part than the serial, if a new version of `fid` calculates a step otherwise than in the last run or does not say whether it does, and what the import warned of. `list-runs` and the report say all but the last again.

The report that a step of the program exports, here `bracket-<run_id>.pdf`, shows the part of the run and nothing of the recorded one. Its export comes last in a program, so that a run that fails before it leaves no report. If one of several exports failed, the others are there: ask `fid program get-run-state --run <run_id>` whether the run succeeded.

The results of a run are kept apart from those of every other part, in a place of their own, so `project list-elements` does not show them. `show-results` does, for characteristics and for elements with a value, such as fitted features. Look at `origin` and `same_outside`: a value that was typed in while recording is the same in every run and says nothing of the part. `list-runs` lists the runs, the newest first.

An assistant's program may give up on a long call. So `program.run` answers it after some 20 seconds at the latest: with the result, with the question that the program asks, or with how far it is. `program.get_run_state`, `program.answer_step` and `program.cancel_run` go on from there. An assistant works on a branch of its own, and its runs start from there; `whereabouts` in the answer says where the results are and how they get into `main`. `fid journal undo` takes what an assistant brought into `main` out again in one step, unless a release or a batch came with it.

## 5. Many parts

```sh
fid program run-batch --program <program_id> --table root:parts/batch.csv
fid program show-batch
```

The table has one row for each part. Its header names the parameters, and a column `{serial}` holds the serials. If the batch was interrupted, `fid program resume-batch` measures the parts that are left. A part whose run was cut off is measured again from its first step. Files that the cut run had written stay as they are, and the new run gives its own files a name with an ending, such as `SN-2-resumed-<end of the run_id>.pdf`. `show-batch` names the files that count. One without the ending is not among them, even if it looks finished. If a part that was never cut off finds a file with a name that it needs, the file stays, and the part fails with its name: move it to another folder and resume again. A part that failed because its files could not be written, such as on a full disk, is measured again too. Every other failed part is left as it is.

A program that is stopped by force while it writes a file can leave one named `.fid-tmp-...` in the folder. Nothing reads it, and the next export into the folder removes it once it is an hour old.
