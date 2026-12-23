# Helpers to walk the window without a screen: `R=/a/new/folder APP=/path/to/fid-desktop . ui.sh`, then `start 1440x900`.
# Needs Xvfb, openbox, xdotool and ImageMagick. $R/etc.json names the folders $R/projects and $R/parts; it is put
# over /etc/fiducial/settings.json for the program alone (its own mounts), so nothing of the machine changes.
export DISPLAY=:77
start(){ mkdir -p "$R"/{home,pics,projects,parts}
  printf '{"format":"fid-settings/1","values":{"bus.fs_roots":[{"id":"projects","kind":"export","path":"%s/projects"},{"id":"parts","kind":"import","path":"%s/parts"}]}}' "$R" "$R" > "$R/etc.json"
  Xvfb :77 -screen 0 "${1:-1440x900}x24" >/dev/null 2>&1 & echo $! > "$R/xvfb.pid"; sleep 1
  openbox >/dev/null 2>&1 & echo $! > "$R/openbox.pid"; sleep 1; }
app(){ (unshare -m bash -c 'mount --bind "$0/etc.json" /etc/fiducial/settings.json && HOME="$0/home" exec "$@"' "$R" "$APP" "$@" > "$R/app.log" 2>&1 & echo $! > "$R/app.pid"); sleep 5; }
finish(){ for p in app openbox xvfb; do kill "$(cat "$R/$p.pid")" 2>/dev/null; done; }
shot(){ sleep "${2:-0.8}"; import -window root "$R/pics/$1.png"; }
clk(){ xdotool mousemove "$1" "$2"; sleep 0.15; xdotool click "${3:-1}"; sleep 0.3; }
typ(){ xdotool type --delay 25 "$1"; sleep 0.2; }
key(){ for k in "$@"; do xdotool key "$k"; sleep 0.12; done; }
