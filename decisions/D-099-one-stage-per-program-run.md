---
id: D-099
title: One stage per program run
status: proposed
raised_by: AUTO.RUN.EXEC build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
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
2. The stage's ID is derived from the run ID, its label is `run/<run_id>`, and its serial is the run's `serial` if one was given. No clock is read.
3. The stage belongs to the same Run container as the stage that was active, since it is one more part measured against the same plan, and an import finds the plan's characteristics there. In a project without explicit stages the run ID stands for the container.
4. A **shared** element ([D-080](D-080-recorded-elements-and-draft-import.md)) keeps its value: `RunStageOpened` lists the shared elements that are current in the stage that was active, with their digests, and gives them these values in the run's stage. So does an element that the caller binds to a parameter. One that an operator names in an answer comes too late for this: a command that reads its value stops. A recorded element has no value there, so a command that reads values stops on it.
5. A run that fails or is cancelled keeps its branch, its stage and what it committed. Its outcome says `failed` or `cancelled`, and nothing removes the stage.

### Stages a program names

6. If a step names the stage the steps were recorded in, the conversion writes it into `meta.recorded_stage` (`{"id", "label"}`). Steps recorded in several stages refuse the conversion (`several_stages`); the first stage of a project, which only takes the place of the empty default one, is no other stage. Where a step names this stage, by ID or label, the run sends its own stage.
7. `active` is the run's own stage. It needs no declaration, which replaces the rule of D-080.
8. Any other stage must be shared, also one that the caller binds to a parameter: a caller who names the recorded stage means that one, so it is refused (`foreign_element`) and not replaced. A run only reads a shared stage: a command that writes into a named stage takes only the run's own (`stage_read_only`), and a run whose entry wrote into another stage stops.

### Commands that do not keep to the active stage

9. A program may not hold these, or only as said. `program.check@1` reports `not_stage_bound`, and a run does not send them.

| Command | What it does | In a program |
|---|---|---|
| `project.add_stage`, `set_active_stage`, `remove_stage`, `reorder_stages` | Change the stages | No; the conversion skips them |
| `export.results_aqdef`, `export.results_piweb` | A range `a..b` takes every stage between | One stage, no range |
| `migrate.fill_form`, `migrate.check_form_map` | A run ID takes every stage of the run | `run: active` only |
| `project.list_elements` | Lists the elements of every part | With `state: current` only |
| `project.list_stages`, `project.describe_element` | Return other stages | No |
| `view.pick_point`, `view.resolve_lasso`, `view.highlight` | Take every cloud and mesh of the project as the scene | No |
| `report.save_style`, `report.set_block_style` | Without `report`, take the last one touched | With `report` only |
| `report.generate_ppap` | Takes the latest reading of every part | No |
| `align.delete_alignment` | `cascade` and `re_parent` change alignments nobody named | `reject` only |
| `accept.show_study`, `accept.evaluate_gate`, `stats.query_results`, `view.list_views`, `view.list_proposals`, `view.show_proposal` | Collect over the project or over projects | No |

A test over the registry fails for a wired command that is in neither this table nor the list of commands somebody has looked at.

10. Clouds, meshes, alignments, reports, layers and CAD nominals have **no stage**. A command reaches them by ID or name only, and there the rule of D-080 guards them: made by this run, shared, or given by the caller.

### Files a program writes

11. In a file that a step names, `{run}` stands for the run ID and `{serial}` for the run's serial. Only the run replaces them, and only in file parameters. `program.run@1` takes `serial` (1 to 64 letters, digits, `.`, `_` or `-`). A program that uses `{serial}` does not start without one.
12. `program.lift_parameters@1` puts `-{run}` before the extension of every written file that has no placeholder, and lists these in its report. So a recorded program runs again without moving files. `program.check@1` warns (`fixed_output`) of a file without a placeholder. A command that writes into a folder names its files itself, and a PiWeb file of a run's stage carries the run ID. No export ever replaces a file, as before.

13. A step may read what an earlier step wrote, also through another root that leads to the same file. The conversion writes such a file into `meta.recorded_files` (the handle read, the step that writes it, and its target). Lifting gives both sides the same new name and makes no input of it. If the writing step is gone, comes later or writes another target, the check says `stale_file`: the handle would lead to the recorded part's file. A file read from a folder that a step wrote into cannot be followed and refuses the conversion.

## Consequences

- Two runs of the same file have different entity IDs, stages and labels. Each run's results are read on its branch, where its stage is active, so they can be told apart and compared.
- The recorded results are not in an export of the run's stage. A test reads the written file to show it.
- Without explicit stages, the first run's branch turns the default stage into an explicit one. This is on that branch only.
- A program that creates a layer, group or frame still stops if the working branch has one of that name: these names are unique in a project. The stop names the thing and says to rename it or to give the step another name.
- A batch gives its runs no serial yet. `{run}` keeps their files apart.
- `Stage::run` may name a program run, which is no container. `project.list_stages`, `add_stage` and `reorder_stages` refuse such an ID as a parameter; every other reader takes it.
