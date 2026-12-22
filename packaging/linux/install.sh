#!/bin/sh
# Installs @TITLE@ @VERSION@ for the current user. Needs no root rights and no network.
#
#   ./install.sh                install, or upgrade the installed version
#   ./install.sh --downgrade    replace a newer installed version
#   ./uninstall.sh              remove it again (a copy is kept with the install receipt)
#
# Files go to $XDG_DATA_HOME (default ~/.local/share) and ~/.local/bin.
set -eu
umask 022

package='@PACKAGE@'
binary='@BINARY@'
version='@VERSION@'
desktop='@DESKTOP@'
mime='@MIME@'

fail() {
    echo "install.sh: $1" >&2
    exit 1
}

downgrade=no
case "$#:${1:-}" in
0:) ;;
1:--downgrade) downgrade=yes ;;
*) fail "the only option is --downgrade" ;;
esac
[ -n "${HOME:-}" ] || fail "HOME is not set"

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
data="${XDG_DATA_HOME:-}"
# A relative XDG_DATA_HOME is invalid and is ignored.
case "$data" in
/*) ;;
*) data="$HOME/.local/share" ;;
esac
while [ "${data%/}" != "$data" ] && [ "$data" != / ]; do data=${data%/}; done
bin="$HOME/.local/bin"
# These paths are written into a desktop entry and a TOML file.
nl='
'
case "$data$bin" in
*[\"\\\`\$%]* | *"$nl"*) fail "the install path holds a character a desktop entry cannot hold" ;;
esac
case "$bin" in
/*) ;;
*) fail "HOME is not an absolute path" ;;
esac

app="$data/@APP_DIR@"
root="$app/$package"
receipt="$app/receipts/$package"
link="$bin/$binary"

# An install or upgrade is prepared in a folder of its own, $app/.new-<package>-<process>:
#   items        the paths it replaces, one a line; the first is the program folder
#   put/<line>   what goes there; nothing, for a file only the installed version had
#   old/<line>   what was there, and none/<line> if there was nothing
#   started      the paths are being replaced
#   done         all of them are
# Undoes a replacement that began and did not finish, and removes the folder.
undo() {
    [ -d "$1" ] || return 0
    if [ -e "$1/started" ] && [ ! -e "$1/done" ]; then
        n=0
        while IFS= read -r to; do
            n=$((n + 1))
            if [ -e "$1/old/$n" ] || [ -L "$1/old/$n" ]; then
                if ! rm -rf -- "$to" || ! mv -- "$1/old/$n" "$to"; then
                    echo "install.sh: $to could not be restored; it is kept in $1/old/$n" >&2
                    return 1
                fi
            elif [ -e "$1/none/$n" ]; then
                rm -rf -- "$to" || return 1
            fi
        done <"$1/items"
    fi
    rm -rf -- "$1"
}
# One that was killed is undone by the next run.
for d in "$app/.new-$package-"*; do
    pid=${d##*/.new-"$package"-}
    case "$pid" in
    '' | *[!0-9]*) continue ;;
    esac
    if [ -d "$d" ] && { [ "$pid" = "$$" ] || ! kill -0 "$pid" 2>/dev/null; }; then
        undo "$d" || fail "an earlier install could not be undone"
    fi
done

for f in "$here/payload/bin/$binary" "$here/FILES" "$here/uninstall.sh"; do
    [ -f "$f" ] || fail "the archive is incomplete: $f is missing"
done
if [ -e "$link" ] || [ -L "$link" ]; then
    if [ ! -L "$link" ] || [ "$(readlink -- "$link")" != "$root/bin/$binary" ]; then
        fail "$link exists and belongs to something else; move it away first"
    fi
fi
if [ -L "$root" ] || { [ -e "$root" ] && [ ! -f "$receipt/files" ]; }; then
    fail "$root exists but was not made by this installer; move it away first"
fi
# Whether the installed version put a file there.
ours() { [ -f "$receipt/files" ] && grep -qxF -e "$1" "$receipt/files"; }
# Files the user added to the program folder stay, so none of them may be in the way.
free() {
    if { [ -e "$1" ] || [ -L "$1" ]; } && { [ -L "$1" ] || [ ! -f "$1" ] || ! ours "$1"; }; then
        fail "$1 exists but was not made by this installer; move it away first"
    fi
}
real_folders() {
    d=$(dirname -- "$1")
    while [ "$d" != "$root" ]; do
        if [ -L "$d" ] || { [ -e "$d" ] && [ ! -d "$d" ]; }; then
            fail "$d was replaced by something else; move it away first"
        fi
        d=$(dirname -- "$d")
    done
}
while IFS= read -r f; do
    real_folders "$root/$f"
    free "$root/$f"
done <"$here/FILES"
if [ -n "$desktop" ]; then
    free "$data/applications/$desktop"
    free "$data/mime/packages/$mime"
    free "$data/@REG_DIR@/$package.toml"
fi

# A beta comes before its release: `~` sorts before the end of the text, `-` after it.
installed=''
[ ! -f "$receipt/version" ] || installed=$(cat "$receipt/version")
if [ -n "$installed" ] && [ "$installed" != "$version" ] && [ "$downgrade" = no ]; then
    newest=$(printf '%s\n' "$installed" "$version" | tr - '~' | sort -V | tail -n 1 | tr '~' -)
    [ "$newest" = "$version" ] ||
        fail "version $installed is installed, which is newer than $version; use --downgrade to replace it"
fi

# Prepare everything first, so that a full disk changes nothing.
mkdir -p "$app/receipts" "$bin"
new="$app/.new-$package-$$"
finish() {
    code=$?
    set +e
    [ "$code" -eq 0 ] || [ ! -e "$new/started" ] || echo "install.sh: the install failed and is undone" >&2
    undo "$new"
    exit "$code"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
mkdir "$new" "$new/put" "$new/old" "$new/none"
printf '%s\n' "$root" "$receipt" "$link" >"$new/items"
if [ -d "$root" ]; then
    # What the user added goes along.
    cp -RPp "$root" "$new/put/1"
    while IFS= read -r f; do
        case "$f" in
        */../*) fail "the receipt lists a path outside the install folders: $f" ;;
        "$root"/*)
            real_folders "$f"
            rm -f -- "$new/put/1/${f#"$root"/}"
            d=$(dirname -- "$new/put/1/${f#"$root"/}")
            while [ "$d" != "$new/put/1" ] && rmdir -- "$d" 2>/dev/null; do d=$(dirname -- "$d"); done
            ;;
        esac
    done <"$receipt/files"
else
    mkdir "$new/put/1"
fi
cp -R "$here/payload/." "$new/put/1/"
mkdir "$new/put/2"
cp "$here/uninstall.sh" "$new/put/2/uninstall.sh"
printf '%s\n' "$version" >"$new/put/2/version"
{
    while IFS= read -r f; do
        [ -f "$new/put/1/$f" ] || fail "the archive is incomplete: payload/$f is missing"
        printf '%s\n' "$root/$f"
    done <"$here/FILES"
    printf '%s\n' "$link"
} >"$new/put/2/files"
ln -s "$root/bin/$binary" "$new/put/3"
if [ -n "$desktop" ]; then
    mkdir -p "$data/applications" "$data/mime/packages" "$data/@REG_DIR@"
    printf '%s\n' "$data/applications/$desktop" "$data/mime/packages/$mime" "$data/@REG_DIR@/$package.toml" |
        tee -a "$new/items" >>"$new/put/2/files"
    sed "s|@EXE@|$(printf '%s' "$link" | sed 's/[&|]/\\&/g')|" "$here/integration/app.desktop" >"$new/put/4"
    cp "$here/integration/mime.xml" "$new/put/5"
    {
        printf 'id = "%s"\n' "$package"
        printf 'version = "%s"\n' "$version"
        printf 'exe = "%s"\n' "$link"
        printf 'scope = "user"\n'
    } >"$new/put/6"
fi
if [ -f "$receipt/files" ]; then
    # Files outside the program folder that only the installed version had.
    while IFS= read -r f; do
        case "$f" in
        "$root"/* | */../*) ;;
        "$data"/*) [ -L "$f" ] || grep -qxF -e "$f" "$new/items" || printf '%s\n' "$f" >>"$new/items" ;;
        esac
    done <"$receipt/files"
fi

# From here on, whatever fails is undone.
: >"$new/started"
n=0
while IFS= read -r to; do
    n=$((n + 1))
    if [ -e "$to" ] || [ -L "$to" ]; then
        mv -- "$to" "$new/old/$n"
    else
        : >"$new/none/$n"
    fi
    if [ -e "$new/put/$n" ] || [ -L "$new/put/$n" ]; then mv -- "$new/put/$n" "$to"; fi
done <"$new/items"
: >"$new/done"

echo "Installed @TITLE@ $version in $root"
case ":${PATH:-}:" in
*":$bin:"*) echo "Run it with: $binary" ;;
*) echo "Run it with: $link (add $bin to PATH to use the short name)" ;;
esac
echo "Remove it with: $receipt/uninstall.sh"
