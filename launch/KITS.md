# Checking an offline demo kit

Use [the synthetic kit](../fixtures/outr/launch/kit/ok/kit.toml) as a manifest
example. Put each real kit in `kits/<name>/`. The offline workflow reads its
author handle from the sibling file `kits/<name>.author` and the reviewer
handles from `brand/reviewers.txt`, one per line. Supply these records when
adding a kit. Keep independent review evidence inside the kit.

In `kit.toml` set `version = 1`, the release tag, the review record path,
the material paths and a device list. Use `devices = []` if no devices appear.
Otherwise add a `[[device]]` per class. A simulator names a listed
`simulator_file`. An operator needs an `operator_role` and
`approval_station = true`. Record each hardware item and positive quantity.
Name the example project, journal and executable in `[demo]`.

List each file other than the manifest with its relative path and SHA-256
digest, including every file in the example project. Use forward slashes and
regular files. The checker rejects links and bounds the inventory to 8,192
entries, 32 directory levels and 32 GiB of file data.

Run a static check before executing any program. Only run a trusted kit
in an isolated environment with networking disabled. A digest alone does
not establish who supplied a program.

```sh
fid-outreach kit-check --kit kits/scan-inspect \
  --rules crates/fid-brand-lint/rules/claim-rules.toml \
  --roster brand/reviewers.txt --checklist brand/trade-dress-checklist.toml \
  --author "$(cat kits/scan-inspect.author)"
```

Add `--run` to replay with the kit’s executable on a temporary project copy.
Only `IDENTICAL` passes. The CI job runs the synthetic example and each kit
in its own container with networking disabled and read-only input mounts.
