#!/bin/sh
# Installs and removes built packages with the commands for administrators (docs/deploy/silent-install.md;
# spec node PLAT.DEPLOY.SILENT.UNIX): a .tar.gz as another, ordinary user, a .dmg as root. Run it as an
# administrator on a throw-away machine: it writes the settings and the policy of the machine if there are
# none.
#
#   packaging/macos/unattended.sh <user> <fid-xtask program> <package>...
#
# Everything has to be readable for that user, this folder and `platform` beside it as well.
set -eu
[ $# -ge 3 ] || {
    echo "usage: unattended.sh <user> <fid-xtask program> <package>..." >&2
    exit 2
}
user=$1 xtask=$(realpath "$2") root=$(cd "$(dirname "$0")/../.." && pwd)
shift 2
machine="/Library/Application Support/Fiducial"
sudo mkdir -p "$machine"
for f in settings.json policy.toml; do
    [ -e "$machine/$f" ] || printf '\n' | sudo tee "$machine/$f" >/dev/null
done
logs=$(mktemp -d /tmp/mm-unattended.XXXXXX)
chmod 777 "$logs"
for package in "$@"; do
    package=$(realpath "$package")
    case "$package" in
    *.dmg) as=root ;;
    *) as=$user ;;
    esac
    (cd "$root" && sudo -H -u "$as" "$xtask" plat-deploy silent-unix --package "$package" --logs "$logs")
done
echo "unattended.sh: passed"
