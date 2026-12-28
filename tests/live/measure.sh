#!/usr/bin/env bash
# Plugs and unplugs a device that exists only in the kernel, and measures the time from
# that to the line that tripplug writes. Run as root on Linux.
# usage: measure.sh <tripplug> <rounds>
set -euo pipefail

program=$(realpath "$1")
rounds=$2
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d /tmp/tripplug-live.XXXXXX)
id=1209:0001#TRIPPLUGTEST1
watcher=

cleanup() {
  [ -z "$watcher" ] || kill -9 "$watcher" 2> /dev/null || true
  "$here/gadget.sh" remove || true
  rm -rf "$work"
}
trap cleanup EXIT

export HOME=$work XDG_CONFIG_HOME=$work
"$here/gadget.sh" create

now_micros() { echo $(($(date +%s%N) / 1000)); }

waitfor() {
  local file=$1 count=$2 limit=$((SECONDS + 20))
  while [ "$(grep -c . "$file" || true)" -lt "$count" ]; do
    [ $SECONDS -lt $limit ] || { echo "no line $count in $file" >&2; cat "$file" >&2; exit 1; }
    sleep 0.005
  done
}

# Phase 1: the changes, with the new look every hour so that only notices can show them.
"$program" learn > /dev/null 2>&1
# udevadm sees the same notices from the kernel, and shows how long tripplug needs for them.
python3 -I "$here/stamp.py" stdbuf -oL udevadm monitor --udev --subsystem-match=usb --property > "$work/udev.txt" &
reference=$!
"$program" watch --json --rescan 3600 > "$work/changes.json" 2> "$work/watch.err" &
watcher=$!
sleep 1
: > "$work/times"
for round in $(seq 1 "$rounds"); do
  before=$(now_micros)
  "$here/gadget.sh" plug
  waitfor "$work/changes.json" $((round * 2 - 1))
  before_unplug=$(now_micros)
  "$here/gadget.sh" unplug
  waitfor "$work/changes.json" $((round * 2))
  echo "$before $before_unplug" >> "$work/times"
  sleep 0.3
done
kill -9 "$watcher" "$reference"
watcher=

python3 -I - "$work/changes.json" "$work/times" "$id" "$work/udev.txt" << 'PY'
import json, statistics, sys

changes = [json.loads(line) for line in open(sys.argv[1])]
times = [tuple(map(int, line.split())) for line in open(sys.argv[2])]
want = sys.argv[3]
assert len(changes) == 2 * len(times), (len(changes), len(times))
plug, unplug = [], []
for number, (before, after) in enumerate(times):
    plugged, unplugged = changes[2 * number], changes[2 * number + 1]
    for change, event in ((plugged, "plugged"), (unplugged, "unplugged")):
        assert change["event"] == event, change
        assert change["id"] == want, change
        assert change["via"] == "notice", change
        assert change["manufacturer"] == "tripplug test" and change["name"] == "stand-in", change
    plug.append(plugged["unix_micros"] - before)
    unplug.append(unplugged["unix_micros"] - after)

def show(name, values):
    values = sorted(value / 1000 for value in values)
    p95 = values[min(len(values) - 1, int(len(values) * 0.95))]
    print(f"{name}: n={len(values)} min={values[0]:.1f} median={statistics.median(values):.1f} p95={p95:.1f} max={values[-1]:.1f} ms")
    return values[-1]

worst = max(show("plug to line", plug), show("unplug to line", unplug))
assert min(plug) > 0 and min(unplug) > 0, "a line came before the change"

reference = []
for line in open(sys.argv[4]):
    parts = line.split()
    if len(parts) >= 4 and parts[1] == "UDEV" and parts[3] in ("add", "remove") and ":" not in parts[4].rsplit("/", 1)[-1]:
        reference.append((parts[3], int(parts[0])))
assert len(reference) >= len(changes), (len(reference), len(changes))
after_udev = [change["unix_micros"] - when for change, (_, when) in zip(changes, reference[-len(changes):])]
for change, (action, _) in zip(changes, reference[-len(changes):]):
    assert (change["event"], action) in (("plugged", "add"), ("unplugged", "remove")), (change, action)
show("tripplug after the udev notice", after_udev)

limit = 2000.0
assert worst < limit, f"slowest {worst} ms is over the {limit} ms budget"
PY

# Phase 2: what a test would do, for the real changes of the same device.
"$program" learn > /dev/null 2>&1
"$program" test --unknown lock --cord "$id" off --json --rescan 3600 > "$work/test.json" 2> /dev/null &
watcher=$!
sleep 1
"$here/gadget.sh" plug
waitfor "$work/test.json" 1
"$here/gadget.sh" unplug
waitfor "$work/test.json" 2
kill -9 "$watcher"
watcher=
python3 -I - "$work/test.json" "$id" << 'PY'
import json, sys

lines = [json.loads(line) for line in open(sys.argv[1])]
assert len(lines) == 2, lines
plugged, unplugged = lines
assert plugged["event"] == "plugged" and plugged["known"] is False, plugged
assert plugged["would"] == {"action": "lock", "reason": "unknown device"}, plugged
assert unplugged["event"] == "unplugged", unplugged
assert unplugged["would"] == {"action": "off", "reason": "cord gone"}, unplugged
print("test: an unknown device would lock, the cord going would switch off")
PY

# Phase 3: the same device, learned while it is plugged in, is known.
"$here/gadget.sh" plug
for _ in $(seq 1 400); do
  listed=$("$program" list --json)
  case $listed in *TRIPPLUGTEST1*) break ;; esac
  sleep 0.05
done
"$program" learn --json > "$work/learned.json" 2> /dev/null
grep -q "TRIPPLUGTEST1" "$work/learned.json"
"$program" test --unknown lock --json --for 1 --rescan 3600 > "$work/known.json" 2> /dev/null
test ! -s "$work/known.json"
"$here/gadget.sh" unplug
echo "known: a learned device does not trigger"

# Phase 4: a device that calls itself by names that want to rewrite the screen.
"$here/gadget.sh" remove
TRIPPLUG_SERIAL='HOSTILE\x1b[2J\xe2\x80\xaeX' TRIPPLUG_MANUFACTURER='Evil\x1b]0;title\x07' "$here/gadget.sh" create
"$here/gadget.sh" plug
for _ in $(seq 1 400); do
  listed=$("$program" list --json)
  case $listed in *HOSTILE*) break ;; esac
  sleep 0.05
done
"$program" list > "$work/hostile.txt"
"$program" list --json > "$work/hostile.json"
"$program" learn --json > /dev/null 2>&1
"$program" list --json > "$work/hostile-known.json"
python3 -I - "$work/hostile.txt" "$work/hostile.json" "$work/hostile-known.json" << 'PY'
import json, sys

text = open(sys.argv[1], "rb").read()
assert b"\x1b" not in text and "\u202e".encode() not in text and b"\x07" not in text, text
assert b"\\u{1b}" in text and b"\\u{202e}" in text, text
for path, known in ((sys.argv[2], False), (sys.argv[3], True)):
    devices = [json.loads(line) for line in open(path)]
    ours = [device for device in devices if device["vendor"] == 0x1209]
    assert len(ours) == 1, devices
    assert ours[0]["serial"] == "HOSTILE\x1b[2J\u202eX", ours[0]
    assert ours[0]["manufacturer"] == "Evil\x1b]0;title\x07", ours[0]
    assert ours[0]["known"] is known, ours[0]
print("hostile names: written out in text, exact in JSON, known after learn")
PY
"$here/gadget.sh" unplug
