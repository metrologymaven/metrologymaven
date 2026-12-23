#!/bin/sh
# Smoke test of built macOS packages (spec node ECO.REL.PKG.MAC AC-2). Run it as a user who is not
# an administrator:
#
#   packaging/macos/smoke.sh <package dir> <package> <program> <check option>
#
# Copying and running happen in a sandbox that refuses every network operation, so a program or
# package that needs the network fails here. A .dmg is mounted, its app copied to ~/Applications,
# run and removed; a .tar.gz is installed as its docs/INSTALL.md says, run and removed.
set -eu
[ $# -eq 4 ] || {
    echo "usage: smoke.sh <package dir> <package> <program> <check option>" >&2
    exit 2
}
dist=$1 package=$2 program=$3 check=$4
if id -Gn | tr ' ' '\n' | grep -qx admin; then
    echo "smoke.sh: run this as a user who is not an administrator" >&2
    exit 2
fi
# Any network operation kills the process that tries it, so an attempt cannot go unnoticed: the
# step that made it fails with signal 9 (exit code 137).
offline() {
    sandbox-exec -p '(version 1)(allow default)(deny network* (with send-signal SIGKILL))' "$@"
}
# That proves something only if the sandbox does stop a connection that works without it.
port=$((20000 + $$ % 20000))
/usr/bin/nc -kl 127.0.0.1 "$port" >/dev/null &
listener=$!
mount=''
cleanup() {
    kill "$listener" 2>/dev/null || true
    [ -z "$mount" ] || hdiutil detach -quiet "$mount" || true
}
trap cleanup EXIT
tries=0
until /usr/bin/nc -z -w 2 127.0.0.1 "$port"; do
    tries=$((tries + 1))
    [ "$tries" -lt 20 ] || {
        echo "smoke.sh: the control listener cannot be reached" >&2
        exit 1
    }
    sleep 1
done
code=0
offline /usr/bin/nc -z -w 2 127.0.0.1 "$port" || code=$?
if [ "$code" -ne 137 ]; then
    echo "smoke.sh: the sandbox did not stop the control connection (exit code $code)" >&2
    exit 1
fi
echo "control: reachable without the sandbox, killed in it"

image=$(find "$dist" -name "metrologymaven-$package-[0-9]*.dmg")
if [ -n "$image" ]; then
    mount=$(mktemp -d)
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mount" "$image"
    [ "$(readlink "$mount/Applications")" = /Applications ]
    app=$(basename "$mount"/*.app)
    plutil -lint "$mount/$app/Contents/Info.plist"
    mkdir -p "$HOME/Applications"
    offline cp -R "$mount/$app" "$HOME/Applications/"
    offline "$HOME/Applications/$app/Contents/MacOS/$program" "$check"
    rm -r "$HOME/Applications/$app"
else
    archive=$(find "$dist" -name "metrologymaven-$package-[0-9]*.tar.gz")
    work=$(mktemp -d)
    tar -xzf "$archive" -C "$work"
    cd "$work"/*
    # The commands of the install note itself.
    # shellcheck disable=SC2016 # the backticks are Markdown fences
    block() { sed -n "/^\`\`\`$1\$/,/^\`\`\`\$/p" docs/INSTALL.md | sed '/^```/d'; }
    block sh >"$work/install"
    block 'sh remove' >"$work/remove"
    [ -s "$work/install" ] && [ -s "$work/remove" ]
    # Another program of the same name stays, and nothing is left behind.
    mkdir -p "$HOME/.local/bin"
    echo other >"$HOME/.local/bin/$program"
    if offline sh -eu "$work/install"; then
        echo "smoke.sh: the install replaced another program" >&2
        exit 1
    fi
    [ "$(cat "$HOME/.local/bin/$program")" = other ]
    [ ! -e "$HOME/.local/opt/$package" ]
    rm "$HOME/.local/bin/$program"
    offline sh -eu "$work/install"
    # The same lines update: nothing of the version before stays, and no folder of the change.
    echo old >"$HOME/.local/opt/$package/old.txt"
    offline sh -eu "$work/install"
    [ ! -e "$HOME/.local/opt/$package/old.txt" ]
    update="$HOME/.local/opt/.$package-update"
    [ ! -e "$update" ]
    # One that does not start replaces nothing.
    (
        mkdir "$work/broken" && cp -R . "$work/broken" && cd "$work/broken"
        printf '#!/bin/sh\nexit 1\n' >"bin/$program"
        ! offline sh -eu "$work/install"
    )
    offline "$HOME/.local/bin/$program" "$check"
    [ ! -e "$update" ]
    # An update that was interrupted between its two moves, and then again with one that does not start.
    mkdir "$update" && mv "$HOME/.local/opt/$package" "$update/old"
    (cd "$work/broken" && ! offline sh -eu "$work/install")
    offline "$HOME/.local/bin/$program" "$check"
    [ ! -e "$update" ]
    # Outside the unpacked folder nothing happens.
    (cd "$HOME" && ! offline sh -eu "$work/install")
    [ ! -e "$update" ]
    # A `fid` that has the doctor must find its own install as the archive shipped it. (The exit
    # code also judges the computer, so the report is what counts.)
    if offline "$HOME/.local/bin/$program" doctor --help >/dev/null 2>&1; then
        report=$(offline "$HOME/.local/bin/$program" doctor --check-install --json) || true
        case "$report" in
        *'"counts":{"extra":0,"missing":0,"modified":0}'*) echo "doctor --check-install: intact" ;;
        *)
            echo "smoke.sh: fid doctor does not find the install intact: $report" >&2
            exit 1
            ;;
        esac
    fi
    # The removal leaves a program that is not from the package.
    mv "$HOME/.local/bin/$program" "$work/link"
    echo other >"$HOME/.local/bin/$program"
    cp -R "$HOME/.local/opt/$package" "$work/copy"
    offline sh -eu "$work/remove"
    [ "$(cat "$HOME/.local/bin/$program")" = other ] && [ ! -e "$HOME/.local/opt/$package" ]
    mv "$work/copy" "$HOME/.local/opt/$package"
    mv -f "$work/link" "$HOME/.local/bin/$program"
    offline sh -eu "$work/remove"
    [ ! -e "$HOME/.local/opt/$package" ] && [ ! -L "$HOME/.local/bin/$program" ]
    rm -r "$work"
fi
echo "smoke.sh: $package passed"
