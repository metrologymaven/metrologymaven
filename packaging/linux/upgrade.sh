#!/bin/sh
# Upgrades an installed program from one version to the next, in a container without a network (spec
# node ECO.REL.PKG.LINUX): the .tar.gz as an ordinary user, the .deb or .rpm as root. The new program
# runs, `fid doctor` finds its install intact, files of the user stay, the old package is refused, and
# a removal leaves nothing.
#
#   packaging/linux/upgrade.sh <image> <old package dir> <new package dir> <package>
#
# The programs have to say their version with --version. For two versions of one commit see
# packaging/next-version.sh.
set -eu

fail() {
    echo "upgrade.sh: $1" >&2
    exit 1
}

if [ "${1:-}" = inside ]; then
    package=$3
    archive() { ls /"$1"/metrologymaven-"$package"-[0-9]*.tar.gz; }
    version() { basename "$(archive "$1")" | sed "s/^metrologymaven-$package-//; s/-[a-z]*-[a-z0-9_]*\.tar\.gz\$//"; }
    old=$(version old) new=$(version new)
    [ "$old" != "$new" ] || fail "both packages are version $old"
    # check <program> <version>
    check() {
        said=$("$1" --version)
        case "$said" in
        "$package $2"[!0-9]*) ;;
        *) fail "expected version $2, the program says: $said" ;;
        esac
        [ "$package" = fid ] || return 0
        report=$("$1" doctor --check-install --json) || true
        case "$report" in
        *'"counts":{"extra":'"$3"',"missing":0,"modified":0}'*) ;;
        *) fail "fid doctor on $2: $report" ;;
        esac
    }
    if [ "$2" = user ]; then
        [ "$(id -u)" -ne 0 ]
        mkdir -p "$HOME/.config/fiducial" "$HOME/unpacked/old" "$HOME/unpacked/new"
        echo '{}' >"$HOME/.config/fiducial/settings.json"
        for v in old new; do tar -xzf "$(archive $v)" -C "$HOME/unpacked/$v"; done
        installer() { ls "$HOME"/unpacked/"$1"/*/install.sh; }
        "$(installer old)"
        check "$HOME/.local/bin/$package" "$old" 0
        root=$(dirname "$(dirname "$(readlink "$HOME/.local/bin/$package")")")
        echo mine >"$root/mine.txt"
        "$(installer new)"
        # The file of the user is the one that is extra.
        check "$HOME/.local/bin/$package" "$new" 1
        ! "$(installer old)" 2>/dev/null || fail "the old version replaced the new one"
        check "$HOME/.local/bin/$package" "$new" 1
        "$(dirname "$root")/receipts/$package/uninstall.sh"
        left=$(cd "$HOME" && find . ! -path './unpacked*' ! -type d | sort | tr '\n' ' ')
        [ "$left" = "./.config/fiducial/settings.json .${root#"$HOME"}/mine.txt " ] || fail "left: $left"
        [ "$(cat "$root/mine.txt")" = mine ]
    else
        exe=/usr/bin/$package name=metrologymaven-$package
        if command -v dpkg >/dev/null; then
            install() { dpkg -i "$(archive "$1" | sed 's/\.tar\.gz$/.deb/')"; }
            known() { dpkg-query -W -f '${Version}' "$name"; }
            older() { install old 2>&1 | grep -q 'downgrading' && install new; }
            remove() { dpkg -r "$name"; }
        else
            install() { rpm -U --define '_pkgverify_level digest' "$(archive "$1" | sed 's/\.tar\.gz$/.rpm/')"; }
            known() { rpm -q --qf '%{VERSION}' "$name"; }
            older() { ! install old 2>/dev/null; }
            remove() { rpm -e "$name"; }
        fi
        install old
        check "$exe" "$old" 0
        install new
        check "$exe" "$new" 0
        [ "$(known)" = "$new" ] || fail "the package manager knows version $(known)"
        # rpm refuses the older one. dpkg does what it is told and says that it goes back; then the new
        # one is installed again.
        older || fail "nothing was said about the older version"
        check "$exe" "$new" 0
        remove
        for left in /opt/metrologymaven "$exe" "/usr/share/doc/$name"; do
            if [ -e "$left" ] || [ -L "$left" ]; then fail "$left is left after the removal"; fi
        done
    fi
    echo "upgrade.sh: $package $old to $new as $2 passed"
    exit 0
fi

[ $# -eq 4 ] || {
    echo "usage: upgrade.sh <image> <old package dir> <new package dir> <package>" >&2
    exit 2
}
old=$(cd "$2" && pwd) new=$(cd "$3" && pwd) here=$(cd "$(dirname "$0")" && pwd)
run() {
    docker run --rm --network none -v "$old:/old:ro" -v "$new:/new:ro" -v "$here/upgrade.sh:/upgrade.sh:ro" "$@"
}
run --user 1234:1234 --tmpfs /home/tester:uid=1234,exec -e HOME=/home/tester "$1" sh /upgrade.sh inside user "$4"
run --user 0:0 "$1" sh /upgrade.sh inside root "$4"
