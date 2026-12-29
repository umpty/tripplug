<img src=".github/logo.svg" width="72" height="72" alt="">

# tripplug

Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord disappears.

Not released yet. `tripplug on` guards your computer: when a device that is not known appears, or a cord goes, it locks. It can switch the computer off too, but only when you wrote that in the settings and confirmed it once. Nothing in it deletes, wipes or overwrites anything but its own files.

## Install and update

Not released yet. Build it with `cargo build --release`, or wait for the release. After the release:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- tripplug
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name tripplug
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/tripplug` and `brew upgrade`.

## Usage

Unplug what you do not know, then take the devices that are plugged in as yours:

```sh
tripplug learn
```

```
046d:c52b#C2A04F11  keyboard or mouse  usb 1-2  "Logitech USB Receiver"
8087:0033  wireless  usb 1-3  "Intel Corp. AX211 Bluetooth"
2 devices are known now, in /home/you/.config/tripplug/known.json
```

Show what is plugged in, and whether it is known:

```sh
tripplug list
```

Show each change as it happens:

```sh
tripplug watch
```

```
2026-12-29T12:00:01.234Z  plugged    1234:5678#A1  storage  usb 1-4  unknown  "Acme Stick"
2026-12-29T12:00:09.870Z  unplugged  1234:5678#A1  storage  usb 1-4  unknown  "Acme Stick"
```

Show what a guard would do for each change, with nothing done. A cord is a device you wear: when it goes, the action happens. `test` runs the same checks as `on`, and says what `on` would do, also when `on` would refuse.

```sh
tripplug test --unknown lock --cord 046d:c52b#C2A04F11 lock
```

```
testing: nothing is locked or switched off
watching 2 devices, known list /home/you/.config/tripplug/known.json (2 entries)
when a device that is not known, or cannot be read, appears: lock
when the cord 046d:c52b#C2A04F11 goes: lock
2026-12-29T12:00:01.234Z  plugged    1234:5678#A1  storage  usb 1-4  unknown  "Acme Stick"  would lock (unknown device)
```

Guard the computer. The default action is `lock`:

```sh
tripplug on --unknown lock --cord 046d:c52b#C2A04F11 lock
```

```
on: guarding this computer
watching 2 devices, known list /home/you/.config/tripplug/known.json (2 entries)
when a device that is not known, or cannot be read, appears: lock (command: loginctl lock-sessions, or xdg-screensaver lock, or gnome-screensaver-command --lock)
when the cord 046d:c52b#C2A04F11 goes: lock (command: loginctl lock-sessions, or xdg-screensaver lock, or gnome-screensaver-command --lock)
not safe on this machine: no disk encryption was found: whoever takes the computer can read the disk without a password
```

Run it as a service of the system, so that it starts with the computer. Ask whether it really runs, and when it last saw the list of devices:

```sh
tripplug status
```

```
running
pid 4021, last saw the list of devices 3 s ago
guards: a device that is not known, or cannot be read, appears: lock; the cord 046d:c52b#C2A04F11 goes: lock
```

`--json` gives one object per line for a program. `--for SECONDS` ends `watch` and `test` after that time. `tripplug help list` and the other commands describe every option and field. `tripplug completions <shell>` prints a completion script and `tripplug man` the manual page.

### A device is present, gone or unknown

- **Present** and **gone** are only said after the system said so and it was checked. A device is gone when two looks at the list, 250 ms apart, both do not find it. One look that misses it, or a look that fails, is not an unplug.
- **Unknown** is a device that is not on your list, and also a device that the system has and tripplug cannot read completely (for example a serial number that cannot be read). That is the most unknown one, and it is shown as `not readable` with the reason. A device that is still being set up is given 1.5 s before it is named.
- A device that stays in its place and is read differently twice in a row, by its vendor, product, serial number or functions, counts as one that went and another that came.
- A look that fails is named once, tried again every second and never counts as a device that is gone. When it works again, that is said. `watch` and `test` end at `--for`, when you end them, or when their output is closed (exit 1). The first look at the start has to work.
- A device that came and went before it could be read is shown as `plugged gone`, and is unknown.
- The system sends a notice for each change. Every `--rescan` seconds (10) the list is read again as well, and a change that came without a notice is shown with `found by a new look`. After a sleep, which a jump of the clock shows, it looks at once.

### What `on` does

- **Lock is the default.** Switching off happens only when a rule says `off`, and only after `tripplug allow-off` was run and confirmed once (`--yes` in a script, `--revoke` takes it back). Without that `on` refuses to start.
- **Off waits.** Never within 300 s after the start of `on` or after waking up (it locks then, and says why), and 10 s before it happens: a cord that is back, a stranger that is gone again, or a pause stops it. When switching off fails, it says so and locks.
- **Pause.** `tripplug pause 10m` stops everything for that time, at most 12 hours. `tripplug pause --end` ends it.
- **A look that fails** is tried again every second and named. It never counts as a device that is gone, and `on` goes on.
- **The output never holds it up.** What a change calls for is done before a line about it is written, and a reader of the output that does not read, or that goes away, changes nothing. The lines also go to a log, `tripplug.log` in the directory of the state, which starts again at 1 MiB.
- **status asks the system.** It reads what `on` left (its process, when it last read the list of devices), asks the system whether that process exists and is this program, and says `not running` or `not working` when it is not, or when `on` has not read the list for more than three times `--rescan` and 30 s, or cannot.
- **What it runs.** Locking: `loginctl lock-sessions` (Linux), `pmset displaysleepnow` (macOS: it locks only when the password is asked at once), `rundll32.exe user32.dll,LockWorkStation` (Windows: from a service in session 0 it does not reach your session). Off: `systemctl poweroff` or `shutdown -h now`, `shutdown -h now`, `shutdown /s /t 0`. `settings.json` can name other commands, each a program and its arguments, for `lock` and `off`: they are tried in order until one works, and each is stopped after 20 s.
- **Not safe on this machine.** `on` says at the start what it found: no disk encryption (Linux: no encrypted block device; macOS: FileVault off), and sleep that keeps the key of the disk in memory. It cannot tell this on Windows, and says so. A computer that is locked and takes the disk key into sleep can be read by someone who has the tools; encrypt the disk and let the computer hibernate instead of sleeping.

### What does not trigger

- A device that is plugged in when the watching starts is named (`not acted on`) and never triggers. You decide: unplug it, or run `learn`.
- The computer's own controllers and hubs have a kind of their own. They are shown, stored as hubs by `learn`, and never trigger.
- A refused start: no list of known devices, an empty list, a list that others can write to, and a cord that cannot be used (below).

### How a device is told apart

By its vendor, product, serial number and the kinds of functions it has, as the device states them. A device that is learned as storage and then states a keyboard is not the known device. A device that has no serial number is known as its model: every device of that model is the same to it, and `learn` says so. A device can also be built to state the identity of another one, so a known device can be copied. Take that into account when you decide what a stranger's plug can do.

### A cord

A cord has to be recognised without doubt: it has a serial number that no other device shares, it was learned, and it is plugged in. `test` refuses to start otherwise, and says which of these is missing. `tripplug learn --cord DEVICE` checks a device before you rely on it, and writes nothing when it is not fit. Write the device as `list` shows it: a serial number with a space, a backslash or an invisible character is shown written out, and is read back the same.

### What names cannot do

A device can call itself anything. In text, control characters, characters that turn the direction of the text, invisible ones, wide blanks and every run of spaces are written as `\u{..}`, a name stands in quotes and after the mark `known` or `unknown`, so it cannot imitate either. In JSON the same characters are written as `\uXXXX`, so a program reads the exact text and a terminal has nothing to obey.

### The list of known devices

`known.json` in `$XDG_CONFIG_HOME/tripplug`, or `~/.config/tripplug` on Linux, `~/Library/Application Support/tripplug` on macOS and `%APPDATA%\tripplug` on Windows. `--known FILE` names another one. It is readable by its owner only, is written next to the old one and renamed, and a link stays a link. `learn` replaces the list, names what falls out, and keeps the old one as `known.json.old`; `learn --add` keeps what was there. A file with a misspelt or extra field, an empty serial number, a wrong version or a wrong type stops every command and is named in the message.

### The settings

`settings.json` next to the list: whether switching off is allowed (written by `allow-off`, with the time it was confirmed) and the commands for lock and off. A file with a field that is not known, a command that is empty or too long, or the wrong version stops `on` and is named. `--settings FILE` names another one.

### Measured

Linux, in a virtual machine of GitHub, with 50 plugs and unplugs of a device that exists only in the kernel (usbip, 127.0.0.1): the line appears a median of 401 ms and at most 437 ms after the plug begins, almost all of it the time the kernel needs to bring the device up. From the notice of udev, which `udevadm monitor` saw too, to the line takes a median of 21 ms and at most 25 ms: tripplug waits 30 ms so that a device is complete. An unplug takes a median of 296 ms and at most 300 ms, and 272 ms (at most 274 ms) after the notice, because two looks 250 ms apart have to agree that the device is gone. `tests/live/measure.sh` repeats it.

`on` was run with a recorder in place of the last step (the settings name a program that writes down what it was asked), on that same machine with real changes: it did nothing at the start, locked when the cord went and when an unknown device was plugged in, did nothing during a pause, and `status` said `running` and then `not running`. Locking and switching off were never really done by a test, here or in the tests of the repository.

On macOS and Windows this was never tried with a real device being plugged or unplugged. On macOS the version before `on` passed its tests in a virtual Mac (macOS 27.3), where `list` shows its two virtual devices with their names, and no device that the system has and the library could not read. This version builds and passes the lint on a Mac. `on` was never started on a Mac, and nothing there can be plugged in. On Windows `list`, `learn`, `watch` and `test` only run in tests of GitHub where no device is plugged in. What is read and how fast on those two systems is not known. On Windows a device that the system has and the library cannot read is not counted and not shown, and `watch` says so.

### Why it does not delete files

Some tools of this kind wipe files when they trip. tripplug does not and will not. On an SSD an overwritten file is not reliably gone, and one false alarm, such as a stick you plugged in by mistake, would cost you your own data. Disk encryption with the machine off protects better: without the key the disk is noise. Lock or switch off the machine, and encrypt the disk.

## Configuration

Exit codes: 0 done (and `status`: running), 1 refused to start (no list, an empty list, a list that others can write to, off that is not allowed, a cord that cannot be used), or the devices cannot be read or watched, or a file of this program cannot be used, or the output of `watch` or `test` was closed, or `status`: not running, 2 wrong usage.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
