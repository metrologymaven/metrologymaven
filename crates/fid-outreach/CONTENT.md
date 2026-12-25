# Checking a public guide

Run the following commands from the repository root after building `cargo build --locked -p fid-outreach`. The examples use synthetic content. No application release or survey is implied.

## Verify a collection

```sh
target/debug/fid-outreach content-check --root fixtures/outr/content/ok --rules crates/fid-brand-lint/rules/claim-rules.toml --json
target/debug/fid-outreach tut-check --root fixtures/outr/tut/ok/content --apps fixtures/outr/tut/ok/apps.toml --app-status fixtures/outr/tut/ok/apps-status.json
target/debug/fid-outreach book-check --src fixtures/outr/docs/book/ok/book --apps fixtures/outr/docs/book/apps.toml --parity fixtures/outr/docs/book/ok/parity.json --rules crates/fid-brand-lint/rules/claim-rules.toml
```

A content root contains Markdown sources, example journal files and their assets. Each journal path is relative to that root. Use one scalar per line in the front matter. The tutorial prerequisites can be dotted keys or an indented map. Topics accept an inline list or one item per line. See [the core example](../../fixtures/outr/tut/ok/content/core.md).

Supply `--run --fid <trusted binary> --examples <project directory>` to execute tutorial or book steps. A fenced `sh step` block contains one direct fid invocation. The next `text expected` fence, when present, supplies stdout to compare after [normalisation](normalise.toml). Each source gets its own scratch copy of its project. Commands run in order without a shell. Use trusted inputs and an offline environment for running binaries. A cleared environment and temporary directory do not isolate the program from the host.

## Replay a release

Use a separate, empty output directory outside the source tree. Set the release tag to the candidate being tested and use a trusted build of that candidate.

```sh
target/debug/fid-outreach content-replay --root "$CONTENT" --examples "$EXAMPLES" --fid "$FID" --release "$TAG" --out "$REPORTS" --json
target/debug/fid-outreach content-status --report "$REPORTS/repro-$TAG.json" --root "$CONTENT" --out "$REPORTS" --json
```

The adapter uses the [cross-version argument template](replay.args). A failing replay still writes results. Inspect the failures before publishing. Exit 1 means findings, while 2 indicates invalid or unreadable inputs. Run `content-status` with `--update-manifests` only when ready to advance verified releases. It only changes matching sources with identical or equivalent outcomes.

## Include registered guides in an edition

```sh
target/debug/fid-outreach docs-build --src fixtures/outr/docs/slot/ok --ref "$REF" --guides fixtures/outr/docs/slot/ok/guides.toml --content-status fixtures/outr/docs/slot/ok/status.json --release v0.3.0 --out "$SITE"
```

Use a directory for reference HTML fragments, which can be empty. Each guide path is relative to the source root or the registration file's directory. Use the same relative paths as the replay inventory. Register only the guides ready for publication. Each outdated guide links to the local report for that edition. Draft guides outside the list stay out of search and navigation.
