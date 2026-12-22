# SBOM policy

Every file the project ships has its own software bill of materials (SBOM): a list of all components
that went into it. This page says what such a list must hold. `policy.toml` is the same in a form that
`cargo xtask qual sbom-check` reads. The check runs on every release candidate and is independent of the
tool that writes the lists (`cargo xtask rel sbom`).

## Rules

1. **Format.** SPDX 2.3 as JSON.
2. **One list per file.** Each artefact of the package plan has exactly one SBOM. The list names its
   artefact by the SHA-256 of the file, so a list cannot pass for that of another build.
3. **Nothing is missing.** Every crate that `Cargo.lock` resolves for the programs in the artefact, on its
   target and with its features, is in the list. This includes crates that only run during the build. Every
   native component that `release/native-components.toml` assigns to the artefact is in it too.
4. **Every component is described.** It has a name, a version, a download location, a declared licence
   expression and a package URL. The project's own crates have no download location of their own and say
   `NOASSERTION`; a licence is never `NOASSERTION`.
5. **Checksums.** Where the lockfile or the native-component file knows the SHA-256 of a component, the
   list states the same one.

## When the check fails

It names the artefact, the component and the field in `sbom/completeness.json`, and the release does not go
on. Mend the input (the lockfile, the native-component file or the tool), never the list by hand: it is
written anew for each release.
