<!-- Generated from crates/fid-cli/src/exit.rs (spec node AUTO.CLI.OUT). Do not edit by hand. -->
<!-- Regenerate: FID_BLESS=1 cargo test -p fid-cli --test out -->

# `fid` exit codes

Every `fid` command exits with exactly one of these codes, so scripts and CI can branch on the
outcome without parsing text. With `--json`, stdout holds exactly one result envelope
(`schema/envelope-v1.json`) and everything else goes to stderr.

`fid doctor` is the exception (decision D-084): it prints its report instead of an envelope and exits
with the outcome of the check. `fid doctor --help` lists its codes.

| Code | Name | Meaning |
|---:|---|---|
| 0 | `success` | The command committed, computed or completed a dry run (outcome `committed`, `computed` or `dry_run`); a program run or batch also succeeded. |
| 1 | `internal_error` | Internal error: outcome `failed` with `internal_error`, an envelope that could not be encoded or written, or an outcome the CLI cannot end on (`accepted` or unknown). |
| 2 | `usage_error` | Usage error: the invocation was malformed (`usage_error`, `dry_run_unsupported`). Nothing ran. |
| 3 | `policy_refused` | Refused by side-effect policy (`policy_refused`, `raw_path_refused`), including motion, signing and the settings of the administrator, which the CLI refuses. Nothing ran. |
| 4 | `failed` | The command failed with any other error code, or a program run or an entry of a batch did not succeed. |
| 5 | `cancelled` | The command, or the program run it started, was cancelled (outcome `cancelled`, or `failed` with `cancelled`). |
| 6 | `not_run` | Timeout with outcome `not_run`: the command did not start. |
| 7 | `no_reply` | Timeout with outcome `no_reply`: the command may or may not have run; check the journal. |
| 8 | `request_filed` | A request was filed for somebody to decide (outcome `request_filed`); the command has not run yet. |
| 9 | `replay_differs` | `journal.replay_exact` or `journal.replay_verify` found an entry that comes out different, or a journal that does not end with the trusted head. |
| 10 | `replay_incomplete` | `journal.replay_exact` or `journal.replay_verify` found no difference, but could not check every entry. This is not a success. |
