#!/bin/sh
# Removes the files install.sh wrote for @TITLE@, listed in its install receipt, and nothing
# else. Projects and settings stay. Needs no root rights and no network.
set -eu

package='@PACKAGE@'

fail() {
    echo "uninstall.sh: $1" >&2
    exit 1
}

[ $# -eq 0 ] || fail "this script takes no options"
[ -n "${HOME:-}" ] || fail "HOME is not set"
data="${XDG_DATA_HOME:-}"
case "$data" in
/*) ;;
*) data="$HOME/.local/share" ;;
esac
while [ "${data%/}" != "$data" ] && [ "$data" != / ]; do data=${data%/}; done
app="$data/@APP_DIR@"
root="$app/$package"
receipt="$app/receipts/$package"
[ -f "$receipt/files" ] || fail "@TITLE@ is not installed in $app"

# Removes a folder and its parents while they are empty, up to but not including the data root.
prune() {
    dir=$1
    while [ "$dir" != "$data" ] && [ "$dir" != "$HOME" ] && [ "$dir" != / ]; do
        rmdir -- "$dir" 2>/dev/null || return 0
        dir=$(dirname -- "$dir")
    done
}

# Whether a folder between the program folder and a file in it is a link, which leads elsewhere.
moved() {
    d=$(dirname -- "$1")
    while :; do
        [ ! -L "$d" ] || return 0
        [ "$d" != "$root" ] || return 1
        d=$(dirname -- "$d")
    done
}

while IFS= read -r f; do
    case "$f" in
    "$root"/* | "$data"/* | "$HOME/.local/bin"/*) ;;
    *) fail "the receipt lists a path outside the install folders: $f" ;;
    esac
    case "$f" in
    */../* | */..) fail "the receipt lists a path outside the install folders: $f" ;;
    esac
    # A command link that was replaced by something else is not ours any more.
    case "$f" in
    "$HOME/.local/bin"/*)
        [ -L "$f" ] || continue
        case "$(readlink -- "$f")" in
        "$root"/*) ;;
        *) continue ;;
        esac
        ;;
    "$root"/*)
        if moved "$f"; then
            echo "uninstall.sh: left alone, a folder above it is a link: $f" >&2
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
    "$HOME/.local/bin"/*) ;;
    *) prune "$(dirname -- "$f")" ;;
    esac
done <"$receipt/files"

rm -f -- "$receipt/files" "$receipt/version" "$receipt/uninstall.sh"
# What an interrupted install left is of no use any more.
for d in "$app/.new-$package-"*; do
    pid=${d##*/.new-"$package"-}
    case "$pid" in
    '' | *[!0-9]*) continue ;;
    esac
    [ ! -d "$d" ] || kill -0 "$pid" 2>/dev/null || rm -rf -- "$d"
done
prune "$receipt"
echo "Removed @TITLE@. Projects and settings were not touched."
