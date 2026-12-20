# Catalog workflow checks

These synthetic fixtures are project-authored and available under CC-BY-4.0. The three counts are initial committed journal sizes in project order. The CSV contains a header and three runs in source order. The generator in `tests/workflows.rs` uses seed 42 and the source position to cycle over five part numbers and ten characteristics. The timestamp is held constant to test tie breaking.

Run `cargo test -p fid-catalog --test workflows`. For the reference benchmark run `cargo test --release -p fid-catalog --test workflows query_1m -- --ignored --nocapture`. Record the host and elapsed time with the release artifacts. The reference-machine target is unverified until measured.

## Release matrix for shared catalogs

On two clients of each approved SMB and NFS mount, run the share probe in a disposable folder and record protocol, mount options, clients, server and classification. Race two writers under distinct owner IDs. Confirm only one holds the lease, publish a snapshot, and confirm both readers see the same digest. Interrupt a second publication before renaming the manifest. Confirm the previous digest remains readable. Tamper with a disposable snapshot and check refusal. Require the snapshot-only policy if client locks do not conflict. Reject the mount if exclusive creation or rename checks fail.

| Mount | Classification | Cross-client observations |
| --- | --- | --- |
| SMB | Unverified | No release mount tested |
| NFS | Unverified | No release mount tested |
