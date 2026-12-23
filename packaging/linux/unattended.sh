#!/bin/sh
# Installs and removes built packages with the commands for administrators (docs/deploy/silent-install.md),
# in a container of one distribution without a network (spec node PLAT.DEPLOY.SILENT.UNIX): the .tar.gz as
# an ordinary user, the .deb or .rpm as root. Where there is dpkg, two broken packages have to fail as well.
#
#   packaging/linux/unattended.sh <image> <package dir> <fid-xtask program> <package>...
set -eu

if [ "${1:-}" = inside ]; then
    shift
    cd /repo
    mkdir "$HOME/logs"
    test_one() { /fid-xtask plat-deploy silent-unix --logs "$HOME/logs" "$@"; }
    one() { ls /dist/metrologymaven-"$1"-[0-9]*"$2"; }
    if [ "$(id -u)" -ne 0 ]; then
        for p in "$@"; do test_one --package "$(one "$p" .tar.gz)"; done
        exit 0
    fi
    if ! command -v dpkg >/dev/null; then
        # Nothing is signed yet, which rpm on this system does not take.
        echo '%_pkgverify_level digest' >/etc/rpm/macros.unsigned
        for p in "$@"; do test_one --package "$(one "$p" .rpm)"; done
        exit 0
    fi
    for p in "$@"; do test_one --package "$(one "$p" .deb)"; done
    # fails <broken package> <finding> [<option>...]
    fails() {
        file=$HOME/metrologymaven-$1-1.0.0-ubuntu-x86_64.deb
        cp -R "fixtures/plat/deploy/silent/deb-$1" "$HOME/$1"
        chmod -R go-w "$HOME/$1"
        dpkg-deb --root-owner-group -b "$HOME/$1" "$file" >/dev/null
        what=$2
        shift 2
        code=0
        said=$(test_one --package "$file" "$@") || code=$?
        echo "$said"
        case "$code $said" in
        "1 "*": $what {"*) ;;
        *)
            echo "unattended.sh: expected $what, exit code $code" >&2
            exit 1
            ;;
        esac
    }
    fails deletes-policy PolicyFileRemoved
    fails asks Blocked --timeout 5
    exit 0
fi

[ $# -ge 4 ] || {
    echo "usage: unattended.sh <image> <package dir> <fid-xtask program> <package>..." >&2
    exit 2
}
image=$1 dist=$(cd "$2" && pwd) xtask=$(realpath "$3") repo=$(cd "$(dirname "$0")/../.." && pwd)
shift 3
# What an administrator wrote for the machine, which an ordinary user cannot make.
machine=$(mktemp -d)
trap 'rm -rf "$machine"' EXIT
echo '{}' >"$machine/settings.json"
echo '[meta]' >"$machine/policy.toml"
chmod -R a+rX "$machine"
run() {
    docker run --rm --network none -v "$dist:/dist:ro" -v "$xtask:/fid-xtask:ro" -v "$repo/platform:/repo/platform:ro" \
        -v "$repo/packaging:/repo/packaging:ro" -v "$repo/fixtures/plat/deploy/silent:/repo/fixtures/plat/deploy/silent:ro" "$@"
}
run --user 1234:1234 --tmpfs /home/tester:uid=1234,exec -e HOME=/home/tester -v "$machine:/etc/fiducial:ro" \
    "$image" sh /repo/packaging/linux/unattended.sh inside "$@"
run --user 0:0 "$image" sh /repo/packaging/linux/unattended.sh inside "$@"
echo "unattended.sh: $* passed on $image"
