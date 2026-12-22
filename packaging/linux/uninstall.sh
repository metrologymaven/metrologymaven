#!/bin/sh
# Removes the files install.sh wrote for @TITLE@, listed in its install receipt, and nothing
# else. Projects and settings stay. Needs no root rights and no network.
set -eu

fail() {
    echo "uninstall.sh: $1" >&2
    exit 1
}

[ $# -eq 0 ] || fail "this script takes no options"

@COMMON@

[ -d "$app" ] || fail "@TITLE@ is not installed in $app"
take_lock
trap leave EXIT
trap 'exit 1' HUP INT TERM
# An install that was interrupted: first back to what was installed before it.
unfinished=no
[ ! -d "$work" ] || unfinished=yes
undo || fail "$(cannot_undo)"
if [ ! -f "$receipt/files" ]; then
    [ "$unfinished" = yes ] || fail "@TITLE@ is not installed in $app"
    echo "Removed an unfinished install of @TITLE@. Projects and settings were not touched."
    exit 0
fi

while IFS= read -r f; do
    case "$f" in
    "$root"/* | "$data"/* | "$bin"/*) ;;
    *) fail "the receipt lists a path outside the install folders: $f" ;;
    esac
    case "$f" in
    */../* | */..) fail "the receipt lists a path outside the install folders: $f" ;;
    esac
    # A command link that was replaced by something else is not ours any more.
    case "$f" in
    "$bin"/*)
        [ -L "$f" ] || continue
        case "$(readlink -- "$f")" in
        "$root"/*) ;;
        *) continue ;;
        esac
        ;;
    "$root"/*)
        if moved "$f"; then
            echo "uninstall.sh: left alone, a folder above it was replaced: $f" >&2
            continue
        fi
        ;;
    # Nor is an entry that the user made a link.
    *) [ ! -L "$f" ] || continue ;;
    esac
    rm -f -- "$f"
done <"$receipt/files"
while IFS= read -r f; do
    case "$f" in
    "$bin"/*) ;;
    *) prune "$(dirname -- "$f")" ;;
    esac
done <"$receipt/files"

rm -f -- "$receipt/version" "$receipt/uninstall.sh" "$receipt/files"
echo "Removed @TITLE@. Projects and settings were not touched." || true
