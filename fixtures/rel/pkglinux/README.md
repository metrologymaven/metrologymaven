# `fixtures/rel/pkglinux/`

Test fixtures for spec node `ECO.REL.PKG.LINUX` (`cargo xtask rel pkg-linux`).

- `plan.json`: a package plan for release 1.4.0-beta.1 with the app `report`, the `fid` command
  line and `fid-verify` on Ubuntu x86_64, and a Windows entry the builder must skip.
- `registration.toml`: the app's registration, as `packaging/registration.toml` states it.
- `bin/`: stub programs (shell scripts); `report --self-check` prints one line and exits 0.

Licence: CC-BY-4.0 (project-authored).
