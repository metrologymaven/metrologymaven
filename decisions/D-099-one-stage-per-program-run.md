---
id: D-099
title: One stage per program run
status: accepted
raised_by: AUTO.RUN.EXEC build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-23
---

# D-099: One stage per program run

## Question

1. How can a part whose file the project already holds be inspected again?
2. How do a run's results stay apart from those of the recorded part, when the run's branch starts from a state that holds them?
3. How can a program that writes a file run twice?

## Context

An importer derives an entity's ID from the project, the file, the target **stage** and an index. A run starts from the working branch's head and imported into the same stage, so a file already imported there was `id_collision`, and an export of the active stage held the recorded results too. An element has one value slot per stage, and a new stage's slots are empty. An export never replaces a file ([D-080](D-080-recorded-elements-and-draft-import.md)).

## Options

| Option | For | Against |
|---|---|---|
| Count imports in the ID | One small change | The same file can be imported twice by accident; the results still mix |
| Fork a run from an empty state | Nothing recorded is there | The nominal, the plan and the characteristics are missing too |
| **A stage of its own for every run** | No change of ID rules; a recorded value is not in the stage | Data that has no stage needs another guard |

## Decision

### The stage

1. The first entry of `run/<run_id>`, `program.run@1`, also opens the run's stage and makes it active. It holds two events: `RunStarted` and `RunStageOpened`. One entry, so no run is without its stage and no step runs before it. `RunStageOpened` is reserved for `program.run@1`.
2. The stage's ID is the UUIDv5 of the project namespace and the run ID, its label is `run/<run_id>`, and its serial is the run's `serial` if one was given. No clock is read. The event carries `adopts`, the empty default stage whose place it takes, or null, and a fold computes the rest again. The run record and the parameters of `program.run@1` made from it carry `serial` and `use_recorded_inputs`, or the ledger would refuse the run. Records of older builds have neither, nor `shared_files` and `step_files`, and still read.
3. The stage belongs to the same Run container as the stage that was active, since it is one more part measured against the same plan, and an import finds the plan's characteristics there. In a project without explicit stages the run ID stands for the container.
4. A **shared** element ([D-080](D-080-recorded-elements-and-draft-import.md)) keeps its value: `RunStageOpened` lists the shared elements that are current in the stage that was active, with their digests, and gives them these values in the run's stage. So does an element that the caller binds to a parameter. One that an operator names in an answer comes too late for this: a command that reads its value stops. **Only geometry can be shared or bound**: point sets, features and meshes, which may be nominal. Anything else with a value, such as a recorded result (`results.*`, `qif.*`) or a relation, is refused (`not_shareable`), also an element type that is new: its copied value would be exported as measured on this part. A recorded element has no value there, so a command that reads values stops on it.
5. A run that fails or is cancelled keeps its branch, its stage and what it committed. Its outcome says `failed` or `cancelled`, and nothing removes the stage.

### Stages a program names

6. If a step names the stage the steps were recorded in, the conversion writes it into `meta.recorded_stage` (`{"id", "label"}`). Steps recorded in several stages refuse the conversion (`several_stages`); the first stage of a project, which only takes the place of the empty default one, is no other stage. Where a step names this stage, by ID or label, the run sends its own stage.
7. `active` is the run's own stage. It needs no declaration, which replaces the rule of D-080. Nothing recorded is copied into it, so a program that only exports has nothing to export and fails.
8. Any other stage must be shared, also one that the caller binds to a parameter: a caller who names the recorded stage means that one, so it is refused (`foreign_element`) and not replaced. The same holds for a stage an operator names in an answer. A run only reads a shared stage, and exports and forms do not even that: they take the run's own stage only. To write, a command takes only the run's own (`stage_read_only`), and a run whose entry wrote into another stage stops.

### Commands that do not keep to the active stage

9. A program may not hold these, or only as said. `program.check@1` reports `not_stage_bound`, and a run does not send them. The same holds for a command that nobody has looked at: `fid_program::stage` lists those that keep to the run's stage, and a wired command that is in no list is refused. A list names a command with its major version, since another version is another handler.

| Command | What it does | In a program |
|---|---|---|
| `project.add_stage`, `set_active_stage`, `remove_stage`, `reorder_stages` | Change the stages | No; the conversion skips them |
| `export.results_aqdef`, `export.results_piweb` | A range `a..b` takes every stage between | The run's own stage, no range |
| `migrate.fill_form`, `migrate.check_form_map` | A run ID takes every stage of the run | `run: active` only |
| `project.list_elements` | Lists the elements of every part | With `state: current` only |
| `project.list_stages`, `project.describe_element` | Return other stages | No |
| `report.apply_template`, `report.show_template` | Without `version`, take the latest one, which may change between two runs | With `version` only |
| `stats.register_catalog`, `unregister_catalog`, `reindex_catalog`, `save_query_catalog` | Change a catalogue outside the project | No |
| `view.pick_point`, `view.resolve_lasso`, `view.highlight` | Take every cloud and mesh of the project as the scene | No |
| `report.save_style`, `report.set_block_style` | Without `report`, take the last one touched | With `report` only |
| `report.generate_report`, `report.export_pdf`, `export_html`, `export_csv`, `export_spreadsheet` | Collect over the project | Yes: on the branch of a run they show the run alone ([D-125](D-125-the-report-of-a-program-run.md)) |
| `report.generate_ppap` | Takes the latest reading of every part | No |
| `align.delete_alignment` | `cascade` and `re_parent` change alignments nobody named | `reject` only |
| `compare.surface_cad` | Without `alignment`, takes the active alignment, which may be the one of the recorded part | With `alignment` only; `none` is one |
| `align.run_bestfit`, `run_pick_pairs`, `run_point_pairs`, `run_rps`, `run_prealign` | `measured_selection`, `weights`, `roi`, and a measured `index` or `set` count the points of one part; `candidate_index` takes the pose that was right for it | Without these |
| `construct.infer_feature_type` | `normals` has one for each point of one part | Without it |
| `fit.select_points` | `indices`, `ranges` and `tags` count the points of one part | No |
| `mesh.fill_hole` | `loop_id` counts the holes of one part | Without it: `boundary_edge` or `mesh.fill_holes` |
| `mesh.select_patch` | `seed_triangle`, which it needs, counts the triangles of one part | No; select by curvature or by the distance from a nominal |
| `cloud.split_cloud` | `by: grid` gives cells that depend on where the part lies, and a later step takes them by their place in the list | By scan or by selection only |
| `compare.thickness_create_points` | `indices` counts the points of one part | With `at` only |
| `compare.point_evaluate` | `excluded` counts the points of one part; with `actual` and without `alignment` it takes the active alignment | Without `excluded`; with `alignment` whenever there is an `actual` |
| `align.save_alignment`, `align.recall_alignment` | A saved way to align goes by its name and may be replaced by anybody; without `parent`, a recall is placed in whatever alignment stands for the saved one | No |
| `align.list_alignments`, `align.list_frames` | List what every part has | No |
| `doctor.run_check`, `doctor.show_report`, `rdl.run_suite` | Examine this computer or this build and not a part | No |
| `settings.add_folder`, `list_folders`, `remove_folder` | The folders belong to the user, not to a part | No |
| `accept.show_study`, `accept.evaluate_gate`, `stats.query_results`, `view.list_views`, `view.list_proposals`, `view.show_proposal` | Collect over the project or over projects | No |
| `project.delete_element`, `project.show_uses` | Take elements out of every stage; look for what needs them in every stage | No |
| `project.show_dependencies`, `project.set_recompute_mode` | Follow the inputs through every stage; set how the whole project is recomputed | No |
| `geo.set_transform` | Moves a frame, and with it what every part has in it | No |
| `geo.create_selection`, `geo.resolve_selection` | Name points by their numbers, or by a view on the recorded part | No; a query finds them anew |
| `geo.query_selection` | `ids` counts the points of one part | Without `ids` |
| `geo.reevaluate_selection` | Asks a stored query again, which may count the points of the element that it was made for | No, until the check looks into the stored query |
| `request.*`, `settings.*`, `sign.*`, `job.*`, `device.show_devices`, `validate.show_record` | About the requests, the settings, the profile or the computer, and not a part | No |
| `project.create_project`, `open_project`, `close_project`, `save_project_as`, `list_projects`, `list_templates` | Work on other projects or end the session | No |
| `decide.evaluate_rule`, `decide.explain_decision`, `unc.explain_result`, `unc.propagate_auto`, `unc.compare_methods` | Take a result by its ID, in whichever stage it is | Yes: on the branch of a run they know the results of the run alone ([D-125](D-125-the-report-of-a-program-run.md), 8) |
| `unc.propagate_commit` | Takes the digest of a statement, which another part does not have | Yes, with the digest from the step before; the conversion of a recording makes that step |
| `unc.show_statement` | Shows a statement by its digest, whichever part it is of | No |
| `decide.change_rule`, `decide.set_default_rule` | Mark the results of every part | No |
| `decide.bind_rule` | Says a rule for the characteristics of a plan, not of a run, and refuses once results are there | No |
| `decide.adopt_rule`, `unc.adopt_model`, `align.adopt_alignment`, `rdl.freeze_release`, `view.reject_proposal`, `correlate.declare_study` | Somebody answers for one thing, once | No |
| `gdt.adopt_rules`, `gdt.set_plan_spec`, `gdt.set_governing_spec`, `gdt.edit_characteristic` | Change what the results of every part rest on | No |
| `gdt.list_results`, `gdt.list_characteristics` | Collect over the project | No |
| `check.decide_result`, `check.record_decision`, `gdt.get_result` | `stage` can name the result of another piece | With `stage: active` or without it. A run then decides only on what its own stage measured (D-113) |
| `check.eval_*` | Add the result of the active stage | Yes. A second measurement of the same characteristic in one run is refused (`second_measurement_in_run`): the stage is one piece, and the result of a bad one would give way to the next |
| `unc.create_model`, `unc.import_instrument_model`, `unc.derive_instrument_model`, `unc.validate_model` | Read a model file that is not declared `path_like`, so points 13 and 14 cannot guard it | No; a program names a model of the project |

The table comes from reading the handlers of all wired commands with the same questions: does it read or write by ID, in the active stage, across stages, or outside the project? A test over the registry fails for a wired command that is in neither this table nor the list of commands somebody has looked at.

`import.results_csv` and `import.results_aqdef` stay allowed. They link a row to a characteristic by ID or name across the stages of the same Run container: they read what is measured there, and no value of it.

10. Clouds, meshes, alignments, reports, layers and CAD nominals have **no stage**. A command reaches them by ID or name only, and there the rule of D-080 guards them: made by this run, shared, or given by the caller.

### Files a program writes

11. In a file that a step names, `{run}` stands for the run ID and `{serial}` for the run's serial. Only the run replaces them, and only in file parameters. `program.run@1` takes `serial`: 1 to 64 letters, digits, `.`, `_` or `-`, first and last a letter or digit, no `..`, and no device name of Windows. A program that uses `{serial}` does not start without one. Before the first entry, every output name that is known is checked: the file does not exist, its folder does, a name has at most 255 bytes, and no two steps of the main program write it (`output_unusable`).
12. `program.lift_parameters@1` puts `-{run}` before the extension of every written file that has no placeholder, and lists these in its report. So a recorded program runs again without moving files. `program.check@1` warns (`fixed_output`) of a file without a placeholder. A command that writes into a folder names its files itself, and a PiWeb file of a run's stage carries the run ID. No export ever replaces a file, as before.

13. A step may read what an earlier step wrote, also through another root that leads to the same file. The conversion writes such a file into `meta.recorded_files` (the handle read, the step that writes it, and its target). Lifting gives both sides the same new name and makes no input of it, so the later step gets the same placeholder. If the writing step is gone, comes later or writes another target, the check says `stale_file`: the handle would lead to the recorded part's file. A file that lies directly in a folder a step wrote into may be that step's or the part's own; it refuses the conversion, and the message asks for another folder rather than for sharing. Where a handle leads is compared with every link in the path followed. A link in the program is only a claim: the check compares the file names of its two sides, and before the first entry the run compares the places.

### Files a program reads

14. **A run names every input file.** A file that comes from the recording, as the default of a parameter or as a literal in a step, is refused (`recorded_input`, with the names) unless `use_recorded_inputs` is set. Before this decision a forgotten input stopped as `id_collision`; with a stage of its own the run would succeed, on the old part. Three kinds need no name: a file that the caller gives, a file that an earlier step of the run writes, and a shared file (below). A file that a variant names is the variant's, unless the recording has it too, as a default or in a step: that one counts as recorded. A default that no step reads is not asked for, opened or recorded. A step may read a name with a placeholder, and lifting leaves it there: it is never a shared one. The run record lists every file that a step names and that is neither bound nor shared nor written by the run, under its name in the run (`step_files`). A parameter has no placeholder (`placeholder_input`), since its file is opened before the run has a name for it. A variant may leave a file open, and then the caller names it beside the variant. A file handle written into a **call** of a subroutine is refused by the check and by every run (`file_in_call`), because the call does not say whether the file is read or written; the file belongs into a parameter. `program.run_batch@1` takes the same flag, for every row.

    A **shared** file says how to read others, as a column map does. The conversion is told of it with `shared`, and it stays in its step.
    - A file that a command reads is the file of a part and never shared (`not_shareable`), unless it is listed as one that only says how to read or judge others (`fid_program::output::AUXILIARY_FILES`). The default of a parameter is one part's too.
    - The program fixes the digest of each shared file in `meta.shared_files`, as the file is when the program is made. The check refuses a shared file without one (`unpinned_file`), and a run refuses a file that holds something else (`shared_file_changed`). The journal has no digest of these files, so a file changed between the recording and the conversion is not noticed.
    - A step reads the bytes that the run recorded when it started, or it stops (`shared_file_changed`, `input_changed`): an operator step in between can take hours. On the bus of a run, a recorded file that a step opens is copied to a scratch file without a name while its digest is taken, and the step gets that copy. A file that is gone or cannot be read stops the step with the same codes; a copy that cannot be written has its own (`scratch_copy_failed`). So a change after the comparison does not matter. The copy needs the space of the file for the time of the step.
    - `program.check@1`, `program.release@1` and the run record list the shared files with their digests.
    - A step may open a file that the program names nowhere, because a list of files or an expression does. A command that only reads gets it, and the outcome of the run lists it (`unrecorded_files`: handle, digest, step). A command that writes into the project is refused (`unrecorded_file`): the file has to become a parameter. Files that a command finds in a folder are not seen here.
    - What a step of the run wrote is held in the same way: its digest is taken when the step is done, and a later step that finds something else stops (`input_changed`).
    - Every file that a step names must be there when the run starts, also that of a step behind a condition that turns out false. Otherwise the run would start without knowing what it reads.

15. **Coordinates and readings in a step** come from no file. `geo.create_point_set` and `construct.build_point` with literal coordinates give the same points in every run: right for nominal points, wrong for points measured on the recorded part. Only a person knows which, so `program.check@1` warns (`recorded_data`) and nothing is refused. It warns of a measured point given by its coordinates, and of the matrix or the three points of an alignment. It warns of the `U` of `unc.declare_uncertainty`, which may have been found on the recorded part, of the uncertainty and the point error of `check.decide_result` and `check.record_decision`, and of `report.enter_reading` and `report.enter_series_reading` too, once they are wired. It warns of a place in the coordinates of the scan too: the planes, boxes and curves that cut a mesh, the planes of a slice of a cloud and of a section without a nominal, the eye of `mesh.select_visible`, and `at` of a label or of a point on a thickness. Such a place is the same one on another part only if both lay in the same way before the scanner, as they do in a fixture; these commands have no alignment that would move it. Other literals, such as the shift of a frame, are settings and get no warning.

## Consequences

- `use_recorded_inputs` covers all files of a run at once. Who sets it for one file is not asked for another; the refusal without it lists them all.
- A nominal that an `import.*` command reads as `source` is no shared file either: a run names it, or uses the imported element, which may be shared.
- Two commands a program may hold have a file in a parameter that is not declared `path_like`, so points 13 and 14 do not see it: `migrate.fill_form.form`, which takes only the imported form by its digest, and `report.add_drawing_balloon.file`, which is not wired. A test fails for another that is called `file` or `form` or speaks of a root, and for a command that works on files and declares none.
- Two runs of the same file have different entity IDs, stages and labels. Each run's results are read on its branch, where its stage is active, so they can be told apart and compared.
- The recorded results are not in an export of the run's stage. A test reads the written file to show it.
- Without explicit stages, the first run's branch turns the default stage into an explicit one. This is on that branch only.
- A program that creates a layer, group or frame still stops if the working branch has one of that name: these names are unique in a project. The stop names the thing and says to rename it or to give the step another name.
- The outputs of scan and mesh commands have IDs made from the command and its inputs, with no stage in them. The same file in two runs gives the same ID on two branches; within a branch D-080 guards them.
- A batch names the serial of every part in its table or list ([D-082](D-082-a-batch-is-three-events-and-the-runs-outcomes.md), 5 and 6).
- An agent starts runs and batches like everybody else ([D-072](D-072-who-counts-as-a-person.md)). Its run forks from the head of the agent's own branch, or of `main` as long as it has none, and the run's branch counts as the agent's own because the first entry there says that this agent started the run. The bus reads that entry; no parameter says it. Only the host that carries out a run makes a branch `run/<run_id>`, so nobody can take the name. A draft or registered program runs as a trial, and a withdrawn one with `override_deprecated`, whoever asks; this answers [D-100](D-100-trial-runs-without-a-confirmed-person.md).
- A run of an agent goes on beside its session, since the agent's program gives up a call after a minute or so. `program.run@1` and the batch commands answer when the run has ended, when it asks something, or after 20 s, in the last two cases with the member `going`. `program.get_run_state@1`, `program.answer_step@1` and `program.cancel_run@1` then answer in the same way; every other command is refused (`run_going`) until the run has ended, because a project has one port. If the session ends first, the run is cancelled and its outcome is written. While the call that started a run is still open, the client hears of each step (`notifications/progress`), and its wish to stop the call ends the run; a wish that comes after the answer touches no run.
- `Stage::run` may name a program run, which is no container. `project.list_stages`, `add_stage` and `reorder_stages` refuse such an ID as a parameter; every other reader takes it.
