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

for f in "$here/payload/bin/$binary" "$here/FILES" "$here/uninstall.sh"; do
    [ -f "$f" ] || fail "the archive is incomplete: $f is missing"
done
if [ -e "$link" ] || [ -L "$link" ]; then
    if [ ! -L "$link" ] || [ "$(readlink -- "$link")" != "$root/bin/$binary" ]; then
        fail "$link exists and belongs to something else; move it away first"
    fi
fi
if [ -e "$root" ] && [ ! -f "$receipt/files" ]; then
    fail "$root exists but was not made by this installer; move it away first"
fi

# A beta comes before its release: `~` sorts before the end of the text, `-` after it.
installed=''
[ ! -f "$receipt/version" ] || installed=$(cat "$receipt/version")
if [ -n "$installed" ] && [ "$installed" != "$version" ] && [ "$downgrade" = no ]; then
    newest=$(printf '%s\n' "$installed" "$version" | tr - '~' | sort -V | tail -n 1 | tr '~' -)
    [ "$newest" = "$version" ] ||
        fail "version $installed is installed, which is newer than $version; use --downgrade to replace it"
fi

# Copy everything next to its final place first, so a full disk leaves the old version working.
mkdir -p "$app/receipts" "$bin"
new="$app/.new-$package-$$"
trap 'rm -rf -- "$new"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$new"
cp -R "$here/payload" "$new/root"
mkdir "$new/receipt"
cp "$here/uninstall.sh" "$new/receipt/uninstall.sh"
printf '%s\n' "$version" >"$new/receipt/version"
{
    while IFS= read -r f; do
        [ -f "$new/root/$f" ] || fail "the archive is incomplete: payload/$f is missing"
        printf '%s\n' "$root/$f"
    done <"$here/FILES"
    printf '%s\n' "$link"
    if [ -n "$desktop" ]; then
        printf '%s\n' "$data/applications/$desktop" "$data/mime/packages/$mime" "$data/@REG_DIR@/$package.toml"
    fi
} >"$new/receipt/files"

if [ -f "$receipt/files" ]; then
    sh "$receipt/uninstall.sh" >/dev/null || fail "the installed version could not be removed"
fi
mkdir -p "$receipt"
mv "$new/receipt/files" "$new/receipt/version" "$new/receipt/uninstall.sh" "$receipt/"
if [ -e "$root" ]; then
    # Files the user added to the program folder outlive an upgrade.
    cp -R "$new/root/." "$root/"
else
    mv "$new/root" "$root"
fi
ln -s "$root/bin/$binary" "$link"
if [ -n "$desktop" ]; then
    mkdir -p "$data/applications" "$data/mime/packages" "$data/@REG_DIR@"
    sed "s|@EXE@|$(printf '%s' "$link" | sed 's/[&|]/\\&/g')|" "$here/integration/app.desktop" >"$data/applications/$desktop"
    cp "$here/integration/mime.xml" "$data/mime/packages/$mime"
    {
        printf 'id = "%s"\n' "$package"
        printf 'version = "%s"\n' "$version"
        printf 'exe = "%s"\n' "$link"
        printf 'scope = "user"\n'
    } >"$data/@REG_DIR@/$package.toml"
fi

echo "Installed @TITLE@ $version in $root"
case ":${PATH:-}:" in
*":$bin:"*) echo "Run it with: $binary" ;;
*) echo "Run it with: $link (add $bin to PATH to use the short name)" ;;
esac
echo "Remove it with: $receipt/uninstall.sh"
