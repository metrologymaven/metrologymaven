#!/bin/sh
# Smoke test of built Linux packages in a container of one distribution, without a network
# (spec node ECO.REL.PKG.LINUX AC-2, AC-3, AC-4).
#
#   packaging/linux/smoke.sh <image> <package dir> <package> <program> <check option>
#
# For example: packaging/linux/smoke.sh ubuntu:24.04 dist fid fid --version
#
# 1. As a user without root rights: unpack the .tar.gz, install twice (the second run is an
#    upgrade in place), run the program, uninstall, and compare the home folder with before.
# 2. As root: install the .deb or .rpm with the distribution's own tool, run, remove.
set -eu

# A `fid` that has the doctor must find its own install as the package shipped it. (The exit code
# also judges the computer, so the report is what counts.)
intact() {
    if "$1" doctor --help >/dev/null 2>&1; then
        report=$("$1" doctor --check-install --json) || true
        case "$report" in
        *'"counts":{"extra":0,"missing":0,"modified":0}'*) ;;
        *)
            echo "smoke.sh: fid doctor does not find the install intact: $report" >&2
            exit 1
            ;;
        esac
        echo "$1 doctor --check-install: intact"
    fi
}

if [ "${1:-}" = inside ]; then
    shift
    step=$1 package=$2 program=$3 check=$4
    archive=$(ls /dist/metrologymaven-"$package"-[0-9]*.tar.gz)
    if [ "$step" = user ]; then
        [ "$(id -u)" -ne 0 ]
        mkdir -p "$HOME/projects/fixture" "$HOME/.config/fiducial" "$HOME/.local/bin"
        echo "a project" >"$HOME/projects/fixture/format"
        echo '{}' >"$HOME/.config/fiducial/settings.json"
        state() { (cd "$HOME" && find . ! -path './unpacked*' ! -type d -exec sha256sum {} + | sort); }
        before=$(state)
        mkdir "$HOME/unpacked"
        tar -xzf "$archive" -C "$HOME/unpacked"
        dir=$(ls -d "$HOME"/unpacked/*)
        "$dir/install.sh" </dev/null
        "$dir/install.sh" </dev/null
        "$HOME/.local/bin/$program" "$check"
        intact "$HOME/.local/bin/$program"
        share="$HOME/.local/share"
        if [ -d "$dir/integration" ]; then
            grep -q "^Exec=\"$HOME/.local/bin/$program\" %f\$" "$share"/applications/*.desktop
            grep -q "^exe = \"$HOME/.local/bin/$program\"\$" "$share/metrologymaven/apps.d/$package.toml"
            grep -q '^scope = "user"$' "$share/metrologymaven/apps.d/$package.toml"
        fi
        # The copy kept with the receipt works without the archive.
        rm -r "$HOME/unpacked"
        "$(ls "$share"/*/app/receipts/"$package"/uninstall.sh)" </dev/null
        if [ "$(state)" != "$before" ]; then
            echo "smoke.sh: the home folder differs after the uninstall" >&2
            state >&2
            exit 1
        fi
    else
        name="metrologymaven-$package"
        if command -v dpkg >/dev/null; then
            dpkg -i "${archive%.tar.gz}.deb"
        else
            rpm -i --define '_pkgverify_level digest' "${archive%.tar.gz}.rpm"
            rpm -V "$name"
        fi
        "/usr/bin/$program" "$check"
        intact "/usr/bin/$program"
        if command -v dpkg >/dev/null; then dpkg -r "$name"; else rpm -e "$name"; fi
        if [ -e /opt/metrologymaven ] || [ -L "/usr/bin/$program" ] ||
            [ -e "/usr/share/doc/$name" ]; then
            echo "smoke.sh: files are left after the removal" >&2
            exit 1
        fi
    fi
    exit 0
fi

[ $# -eq 5 ] || {
    echo "usage: smoke.sh <image> <package dir> <package> <program> <check option>" >&2
    exit 2
}
image=$1 dist=$(cd "$2" && pwd) here=$(cd "$(dirname "$0")" && pwd)
shift 2
run() {
    docker run --rm --network none -v "$dist:/dist:ro" -v "$here/smoke.sh:/smoke.sh:ro" "$@"
}
run --user 1234:1234 --tmpfs /home/tester:uid=1234,exec -e HOME=/home/tester "$image" sh /smoke.sh inside user "$@"
run --user 0:0 "$image" sh /smoke.sh inside root "$@"
echo "smoke.sh: $1 passed on $image"
