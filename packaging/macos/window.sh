#!/bin/sh
# Copies an app from its disk image, starts its window, waits for the first picture and removes it (spec node
# ECO.REL.PKG.MAC). Run it as the user whose desktop is on the screen.
#
#   packaging/macos/window.sh <package dir> <package> <program>
set -eu
[ $# -eq 3 ] || {
    echo "usage: window.sh <package dir> <package> <program>" >&2
    exit 2
}
dist=$1 package=$2 program=$3
image=$(ls "$dist"/metrologymaven-"$package"-[0-9]*.dmg)
mount=$(mktemp -d)
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mount" "$image"
trap 'hdiutil detach -quiet "$mount" 2>/dev/null || true' EXIT
name=$(basename "$mount"/*.app)
mkdir -p "$HOME/Applications"
app="$HOME/Applications/$name"
[ ! -e "$app" ]
cp -R "$mount/$name" "$app"
plutil -lint "$app/Contents/Info.plist"
[ -s "$app/Contents/Resources/$(plutil -extract CFBundleIconFile raw "$app/Contents/Info.plist").icns" ]
[ -s "$app/Contents/Resources/licences/THIRD-PARTY.txt" ]
# A package that lacks a licence text says so beside the app and in it.
if [ -e "$mount/NOT-FOR-RELEASE.txt" ] || [ -e "$app/Contents/Resources/licences/NOT-FOR-RELEASE.txt" ]; then
    cmp "$mount/NOT-FOR-RELEASE.txt" "$app/Contents/Resources/licences/NOT-FOR-RELEASE.txt"
    cat "$mount/NOT-FOR-RELEASE.txt"
fi
echo "installed: $(du -sh "$app" | cut -f1) $name"

exe="$app/Contents/MacOS/$program"
# A program that has no start screen says itself that it needs a project; a click opens nothing then. Only
# installing and removing is tried, and the result says so.
if "$exe" --help 2>&1 | grep -qF "usage: $program <root:"; then
    echo "::warning title=window not on this base yet::$program asks for a project and has no start screen"
    rm -r "$app"
    echo "window.sh: $package installed and removed; its window was not tried"
    exit 0
fi

# As a click starts it.
open "$app"
tries=0
until pgrep -xq "$program"; do
    tries=$((tries + 1))
    [ $tries -lt 30 ] || {
        echo "window.sh: $name did not start" >&2
        exit 1
    }
    sleep 1
done
sleep 10
pgrep -xq "$program" || {
    echo "window.sh: $name ended by itself" >&2
    exit 1
}
echo "$name: started by a click, still running after 10 s"
pkill -x "$program"

for _ in 1 2 3 4 5; do
    "$exe" --exit-after-first-frame >"$mount.txt" &
    run=$!
    n=0
    while kill -0 $run 2>/dev/null; do
        n=$((n + 1))
        [ $n -lt 60 ] || {
            kill $run
            echo "window.sh: no first picture within a minute" >&2
            exit 1
        }
        sleep 1
    done
    wait $run
    grep '^first frame after [0-9]* ms' "$mount.txt"
done
rm -r "$app"
echo "window.sh: $package passed"
