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

export HOME=$work XDG_CONFIG_HOME=$work XDG_STATE_HOME=$work/state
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
# udevadm sees the same notices of the kernel, and shows how long tripplug needs for them.
python3 -I "$here/stamp.py" stdbuf -oL udevadm monitor --kernel --subsystem-match=usb --property > "$work/udev.txt" &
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
    if len(parts) >= 5 and parts[1].startswith("KERNEL"):
        for number, word in enumerate(parts[2:4], start=2):
            if word in ("add", "remove") and ":" not in parts[number + 1].rsplit("/", 1)[-1]:
                reference.append((word, int(parts[0])))
assert len(reference) >= len(changes), (len(reference), len(changes))
after_udev = [change["unix_micros"] - when for change, (_, when) in zip(changes, reference[-len(changes):])]
for change, (action, _) in zip(changes, reference[-len(changes):]):
    assert (change["event"], action) in (("plugged", "add"), ("unplugged", "remove")), (change, action)
show("tripplug after the kernel notice, plug", after_udev[0::2])
show("tripplug after the kernel notice, unplug", after_udev[1::2])

limit = 2000.0
assert worst < limit, f"slowest {worst} ms is over the {limit} ms budget"
PY

# Phase 2: what a test says for the real changes of the same device. A list with one
# device that is not it, so that it is a stranger.
mkdir -p "$work/tripplug"
printf '{"version":1,"devices":[{"vendor":4660,"product":22136,"serial":"HOME-1","name":null,"classes":[3],"hub":false,"copies":1}]}' > "$work/tripplug/known.json"
chmod 600 "$work/tripplug/known.json"
"$program" test --unknown lock --json --rescan 3600 > "$work/test.json" 2> /dev/null &
watcher=$!
sleep 1
"$here/gadget.sh" plug
waitfor "$work/test.json" 1
"$here/gadget.sh" unplug
waitfor "$work/test.json" 2
kill -9 "$watcher"
watcher=
python3 -I - "$work/test.json" << 'PY'
import json, sys

lines = [json.loads(line) for line in open(sys.argv[1])]
assert len(lines) == 2, lines
plugged, unplugged = lines
assert plugged["event"] == "plugged" and plugged["known"] is False, plugged
assert plugged["would"] == {"action": "lock", "reason": "unknown device", "after_seconds": 0, "instead_of_off_because": None}, plugged
assert unplugged["event"] == "unplugged" and unplugged["would"] is None, unplugged
print("test: an unknown device would lock, and it going again calls for nothing")
PY

# Phase 3: a device that is learned while it is plugged in is known, and as a cord its
# going calls for the action, once two looks agree. It is there at the start of the test
# and is not acted on.
"$here/gadget.sh" plug
for _ in $(seq 1 400); do
  listed=$("$program" list --json)
  case $listed in *TRIPPLUGTEST1*) break ;; esac
  sleep 0.05
done
"$program" learn --cord "$id" > "$work/learned.txt" 2> "$work/learned.err"
grep -q "TRIPPLUGTEST1" "$work/learned.txt"
"$program" test --unknown lock --cord "$id" lock --json --rescan 3600 > "$work/cord.json" 2> "$work/cord.err" &
watcher=$!
sleep 1
"$here/gadget.sh" unplug
waitfor "$work/cord.json" 1
"$here/gadget.sh" plug
waitfor "$work/cord.json" 2
kill -9 "$watcher"
watcher=
python3 -I - "$work/cord.json" << 'PY'
import json, sys

lines = [json.loads(line) for line in open(sys.argv[1])]
assert len(lines) == 2, lines
gone, back = lines
assert gone["event"] == "unplugged" and gone["would"]["reason"] == "cord gone" and gone["would"]["action"] == "lock", gone
assert back["event"] == "plugged" and back["known"] is True and back["would"] is None, back
print("cord: its going would lock, its return is known and calls for nothing")
PY
grep -q "not acted on" "$work/cord.err" && { echo "a device that was there at the start was named as unknown"; exit 1; }

# Phase 4: a device that calls itself by names that want to rewrite the screen.
"$here/gadget.sh" unplug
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
    raw = open(path, "rb").read()
    assert b"\x1b" not in raw and "\u202e".encode() not in raw, raw
    devices = [json.loads(line) for line in open(path)]
    ours = [device for device in devices if device.get("vendor") == 0x1209]
    assert len(ours) == 1, devices
    assert ours[0]["serial"] == "HOSTILE\x1b[2J\u202eX", ours[0]
    assert ours[0]["manufacturer"] == "Evil\x1b]0;title\x07", ours[0]
    assert ours[0]["known"] is known, ours[0]
print("hostile names: written out in text and in JSON, exact for a program, known after learn")
PY
"$here/gadget.sh" unplug

# Phase 5: the guard, with a recorder in place of the last step. Locking and switching off
# are never really done here: the settings name a program that writes down what it was asked.
"$here/gadget.sh" remove
"$here/gadget.sh" create
cat > "$work/recorder.sh" << REC
#!/bin/sh
echo "\$1" >> "$work/actions.txt"
REC
chmod +x "$work/recorder.sh"
printf '{"commands":{"lock":[["%s","lock"]],"off":[["%s","off"]]}}' "$work/recorder.sh" "$work/recorder.sh" > "$work/tripplug/settings.json"
"$program" allow-off --yes 2> "$work/allow.txt" || { cat "$work/allow.txt"; exit 1; }
"$here/gadget.sh" plug
for _ in $(seq 1 400); do
  listed=$("$program" list --json)
  case $listed in *TRIPPLUGTEST1*) break ;; esac
  sleep 0.05
done
"$program" learn --cord "$id" > "$work/learn5.txt" 2>&1 || { echo "learn --cord: $(cat "$work/learn5.txt")"; exit 1; }

waitaction() {
  local count=$1 limit=$((SECONDS + 15))
  while [ "$(cat "$work/actions.txt" 2> /dev/null | grep -c .)" -lt "$count" ]; do
    [ $SECONDS -lt $limit ] || { echo "no action $count" >&2; cat "$work/actions.txt" >&2; cat "$work/state/tripplug/tripplug.log" >&2; exit 1; }
    sleep 0.05
  done
}
waitgrep() {
  local file=$1 pattern=$2 limit=$((SECONDS + 15))
  until grep -q "$pattern" "$file" 2> /dev/null; do
    [ $SECONDS -lt $limit ] || { echo "no line with $pattern in $file" >&2; cat "$file" >&2; exit 1; }
    sleep 0.05
  done
}
rm -f "$work/actions.txt"
"$program" on --unknown lock --cord "$id" off --rescan 3600 > "$work/on.out" 2> "$work/on.err" &
watcher=$!
sleep 2
test ! -e "$work/actions.txt" || { echo "it acted at the start"; exit 1; }
"$program" status > "$work/status.txt" || { cat "$work/status.txt"; exit 1; }
head -n 1 "$work/status.txt" | grep -qx "guarding"
"$here/gadget.sh" unplug
waitaction 1
test "$(head -n 1 "$work/actions.txt")" = lock
waitgrep "$work/on.out" "instead of switching off"
"$here/gadget.sh" plug
sleep 2
test "$(grep -c . "$work/actions.txt")" = 1
"$program" pause 10m 2> /dev/null
"$here/gadget.sh" unplug
sleep 2
test "$(grep -c . "$work/actions.txt")" = 1
waitgrep "$work/on.out" "paused"
"$program" pause --end 2> /dev/null
kill -9 "$watcher"
watcher=
grep -q "started, pid" "$work/state/tripplug/tripplug.log"
"$program" status > "$work/status.txt" && { echo "status says it runs, and it does not"; exit 1; }
head -n 1 "$work/status.txt" | grep -q "^not guarding"
echo "on: the cord going locks (off is held back after the start), nothing at the start, a pause stops it, status asks the running on and says the truth"

# An unknown device while it guards.
printf '{"version":1,"devices":[{"vendor":4660,"product":22136,"serial":"HOME-1","name":null,"classes":[3],"hub":false,"copies":1}]}' > "$work/tripplug/known.json"
chmod 600 "$work/tripplug/known.json"
"$here/gadget.sh" plug
sleep 1
rm -f "$work/actions.txt"
"$here/gadget.sh" unplug
"$program" on --unknown lock --rescan 3600 > "$work/on2.out" 2> "$work/on2.err" &
watcher=$!
sleep 2
"$here/gadget.sh" plug
waitaction 1
test "$(head -n 1 "$work/actions.txt")" = lock
kill -9 "$watcher"
watcher=
echo "on: an unknown device that is plugged in locks"
"$here/gadget.sh" unplug
