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
icon='@ICON_FILE@'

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
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)

@COMMON@

link="$bin/$binary"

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

take_lock
told=no
finish() {
    code=$?
    set +e
    if [ -e "$work/done" ]; then
        # Installed, whatever went wrong after that.
        code=0
    fi
    unfinished=no
    [ ! -d "$work" ] || [ "$code" -eq 0 ] || unfinished=yes
    if undo; then
        [ "$unfinished" = no ] || echo "install.sh: the install failed and is undone" >&2
    elif [ "$code" -ne 0 ] && [ "$told" = no ]; then
        echo "install.sh: $(cannot_undo)" >&2
    fi
    leave
    exit "$code"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
undo || {
    told=yes
    fail "$(cannot_undo)"
}

for f in "$here/payload/bin/$binary" "$here/FILES" "$here/uninstall.sh"; do
    [ -f "$f" ] || fail "the archive is incomplete: $f is missing"
done
while IFS= read -r f; do
    case "/$f/" in
    *//* | */./* | */../*) fail "the archive is damaged: FILES names \"$f\"" ;;
    esac
    [ -f "$here/payload/$f" ] || fail "the archive is incomplete: payload/$f is missing"
done <"$here/FILES"

if [ -e "$link" ] || [ -L "$link" ]; then
    if [ ! -L "$link" ] || [ "$(readlink -- "$link")" != "$root/bin/$binary" ]; then
        fail "$link exists and belongs to something else; move it away first"
    fi
fi

# A beta comes before its release: `~` sorts before the end of the text, `-` after it.
installed=''
[ ! -f "$receipt/version" ] || installed=$(cat "$receipt/version")
if [ -n "$installed" ] && [ "$installed" != "$version" ] && [ "$downgrade" = no ]; then
    newest=$(printf '%s\n' "$installed" "$version" | tr - '~' | sort -V | tail -n 1 | tr '~' -)
    [ "$newest" = "$version" ] ||
        fail "version $installed is installed, which is newer than $version; use --downgrade to replace it"
fi

# Prepare everything first, so that a full disk changes nothing: from then on files only change their
# names.
mkdir "$work" "$work/put" "$work/sum" "$work/old" "$work/none"
: >"$work/items"
count=0
# add <file> <path>: the file goes to the path. Nothing that is there may be of somebody else.
add() {
    count=$((count + 1))
    printf '%s\n' "$2" >>"$work/items"
    ! moved "$2" || fail "a folder above $2 was replaced by something else; move it away first"
    case "$(what "$2")" in
    nothing) ;;
    link\ *) [ "$2" = "$link" ] || fail "$2 exists but was not made by this installer; move it away first" ;;
    file\ *)
        case "$2" in
        "$receipt"/*) ;;
        *)
            { [ -f "$receipt/files" ] && grep -qxF -e "$2" "$receipt/files"; } ||
                fail "$2 exists but was not made by this installer; move it away first"
            ;;
        esac
        ;;
    *) fail "$2 exists but was not made by this installer; move it away first" ;;
    esac
    cp -P -- "$1" "$work/put/$count"
    what "$work/put/$count" >"$work/sum/$count"
}
while IFS= read -r f; do
    add "$here/payload/$f" "$root/$f"
done <"$here/FILES"
if [ -n "$desktop" ]; then
    sed "s|@EXE@|$(printf '%s' "$link" | sed 's/[&|]/\\&/g')|" "$here/integration/app.desktop" >"$work/entry"
    add "$work/entry" "$data/applications/$desktop"
    add "$here/integration/icon.png" "$data/icons/hicolor/256x256/apps/$icon"
    # Only an app that opens files has a type for them.
    [ -z "$mime" ] || add "$here/integration/mime.xml" "$data/mime/packages/$mime"
    {
        printf 'id = "%s"\n' "$package"
        printf 'version = "%s"\n' "$version"
        printf 'exe = "%s"\n' "$link"
        printf 'scope = "user"\n'
    } >"$work/registration"
    add "$work/registration" "$data/@REG_DIR@/$package.toml"
fi
ln -s "$root/bin/$binary" "$work/link"
add "$work/link" "$link"
cp "$work/items" "$work/files"
printf '%s\n' "$version" >"$work/version"
for f in files version; do add "$work/$f" "$receipt/$f"; done
add "$here/uninstall.sh" "$receipt/uninstall.sh"
if [ -f "$receipt/files" ]; then
    # Files that only the installed version has. One that the user replaced is none of ours any more.
    while IFS= read -r f; do
        case "$f" in
        */../*) continue ;;
        "$root"/* | "$data"/*) ;;
        *) continue ;;
        esac
        if ! grep -qxF -e "$f" "$work/items" && [ ! -L "$f" ] && [ -f "$f" ] && ! moved "$f"; then
            printf '%s\n' "$f" >>"$work/items"
        fi
    done <"$receipt/files"
fi

# From here on, whatever fails is undone.
n=0
while IFS= read -r to; do
    n=$((n + 1))
    if [ -e "$to" ] || [ -L "$to" ]; then
        # A second name for the file needs no room. On another file system it has to be a copy.
        ln -P -- "$to" "$work/old/$n" 2>/dev/null || {
            cp -Pp -- "$to" "$work/old/part"
            mv -- "$work/old/part" "$work/old/$n"
        }
    else
        : >"$work/none/$n"
    fi
    if [ -f "$work/sum/$n" ]; then
        mkdir -p "$(dirname -- "$to")"
        place "$work/put/$n" "$to"
    else
        rm -f -- "$to"
    fi
done <"$work/items"
: >"$work/done"
while IFS= read -r to; do
    [ -e "$to" ] || [ -L "$to" ] || prune "$(dirname -- "$to")"
done <"$work/items"

echo "Installed @TITLE@ $version in $root"
case ":${PATH:-}:" in
*":$bin:"*) echo "Run it with: $binary" ;;
*)
    echo "Run it with: $link"
    # Ubuntu looks for the folder only at a login, so a new terminal window alone does not help.
    echo "The short name $binary works at the latest after you have logged out and in again."
    echo "If it does not, as with zsh or fish: add $bin to the PATH of your shell."
    echo "For this terminal: export PATH=\"$bin:\$PATH\""
    ;;
esac
echo "Remove it with: $receipt/uninstall.sh"
