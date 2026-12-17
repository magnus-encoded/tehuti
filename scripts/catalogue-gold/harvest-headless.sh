#!/bin/bash
set -eu
root=$(git rev-parse --show-toplevel)
cd "$root"
out=$(realpath -m "${1:?usage: harvest-headless.sh OUTPUT_DIRECTORY}")
mkdir -p "$out"
export OUT963=$out
export LC_ALL=C
export HOME=$out/home
export XDG_RUNTIME_DIR=$out/runtime
export XDG_CONFIG_HOME=$HOME/.config XDG_CACHE_HOME=$HOME/.cache XDG_DATA_HOME=$HOME/.local/share
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
Xvfb -displayfd 3 -screen 0 1280x720x24 3> "$out/display" > "$out/xvfb.log" 2>&1 &
xpid=$!
trap 'kill "$xpid" 2>/dev/null || true' EXIT
for i in {1..50}; do [ -s "$out/display" ] && break; sleep .1; done
export DISPLAY=:$(cat "$out/display")
export QT_QPA_PLATFORM=xcb QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 QT_ACCESSIBILITY=1
unset NO_AT_BRIDGE
dbus-run-session -- bash <<'INNER'
set -eu
out=$OUT963
/usr/lib/at-spi2-registryd > "$out/registry.log" 2>&1 &
rpid=$!
printf 'Research document\n' > "$HOME/document.txt"
mkdir -p "$HOME/Files"
printf 'sample\n' > "$HOME/Files/example.txt"
dolphin "$HOME/Files" > "$out/file-manager.log" 2>&1 &
dpid=$!
kate --new "$HOME/document.txt" > "$out/editor.log" 2>&1 &
kpid=$!
trap 'kill "$dpid" "$kpid" "$rpid" 2>/dev/null || true' EXIT
for app in dolphin kate; do
  for i in {1..30}; do
    if /usr/bin/python3 scripts/catalogue-gold/action_snapshot.py harvest "$app" > "$out/$app.snapshot.json" 2> "$out/$app.err"; then break; fi
    sleep 1
  done
  test -s "$out/$app.snapshot.json"
  printf '%s: ' "$app"
  /usr/bin/python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))))' "$out/$app.snapshot.json"
done
INNER
