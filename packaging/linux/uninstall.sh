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
app="$data/@APP_DIR@"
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

while IFS= read -r f; do
    case "$f" in
    "$app/$package"/* | "$data"/* | "$HOME/.local/bin"/*) ;;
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
        "$app/$package"/*) ;;
        *) continue ;;
        esac
        ;;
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
prune "$receipt"
echo "Removed @TITLE@. Projects and settings were not touched."
