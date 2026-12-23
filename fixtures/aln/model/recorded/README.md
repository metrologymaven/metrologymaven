# Recorded alignment events

`runs-366946e56.jsonl` holds the journal events of seven alignments, one per line, as commit 366946e56 wrote them: the calls of the test `exact_replay_restore_and_reports_on_demand` in `crates/fid-align/tests/runs.rs`, run at that commit. Its surface best-fits are version 1.0.0 of their algorithms, from before D-092.

`rps-66993f337.jsonl` holds five events of the iterative 3-2-1 and the vector RPS, as commit 66993f337 wrote them: the calls that `crates/fid-align/tests/rps_run.rs` replays, and the last one without its iteration limit. They are version 1.0.0 of their algorithms, from before D-091.

`runs-5d69d1289.jsonl` holds the same calls as commit 5d69d1289 wrote them, with version 1.1.0 of the best-fits. `runs.rs` solves them again.

`project-98f8ef799` is a whole project that the program of commit 98f8ef799 made: three planes, a 3-2-1 of version 1.0.0 on them with the origin 24 and 20 mm from the corner, and a comparison of three points in it. `crates/fid-compose/tests/first_report.rs` copies and opens it.

The files are never written again. They show that a project of that time still opens. All data is made up. CC-BY-4.0.
