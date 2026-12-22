Sources of two broken `.deb` packages for the test of unattended installs (spec node
PLAT.DEPLOY.SILENT.UNIX, AC-3 and AC-4). `packaging/linux/unattended.sh` builds them with `dpkg-deb` in a
container. Written for this project; same licence as the code.

- `deb-asks`: waits for an answer while it is installed.
- `deb-deletes-policy`: deletes `/etc/fiducial/policy.toml` when it is removed.
