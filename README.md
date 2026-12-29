<img src=".github/logo.svg" width="72" height="72" alt="">

# tripplug

Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord disappears.

Not released yet. This version lists the USB devices, learns which ones are yours, shows each change, and `test` shows what a guard would do for each change. It does nothing itself: locking and switching off come with the next version. Nothing in it deletes, wipes or overwrites anything but its own list of known devices.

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

Show what a guard would do for each change, with nothing done. A cord is a device you wear: when it goes, the action happens.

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

`--json` gives one object per line for a program. `--for SECONDS` ends `watch` and `test` after that time. `tripplug help list` and the other commands describe every option and field. `tripplug completions <shell>` prints a completion script and `tripplug man` the manual page.

### A device is present, gone or unknown

- **Present** and **gone** are only said after the system said so and it was checked. A device is gone when two looks at the list, 250 ms apart, both do not find it. One look that misses it, or a look that fails, is not an unplug.
- **Unknown** is a device that is not on your list, and also a device that the system has and tripplug cannot read completely (for example a serial number that cannot be read). That is the most unknown one, and it is shown as `not readable` with the reason. A device that is still being set up is given 1.5 s before it is named.
- A device that stays in its place and is read differently twice in a row, by its vendor, product, serial number or functions, counts as one that went and another that came.
- A look that fails is named once, tried again every second and never counts as a device that is gone. When it works again, that is said. `watch` and `test` end at `--for`, when you end them, or when their output is closed (exit 1). The first look at the start has to work.
- A device that came and went before it could be read is shown as `plugged gone`, and is unknown.
- The system sends a notice for each change. Every `--rescan` seconds (10) the list is read again as well, and a change that came without a notice is shown with `found by a new look`. After a sleep, which a jump of the clock shows, it looks at once.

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

### Measured

Linux, in a virtual machine of GitHub, with 50 plugs and unplugs of a device that exists only in the kernel (usbip, 127.0.0.1): the line appears a median of 401 ms and at most 437 ms after the plug begins, almost all of it the time the kernel needs to bring the device up. From the notice of udev, which `udevadm monitor` saw too, to the line takes a median of 21 ms and at most 25 ms: tripplug waits 30 ms so that a device is complete. An unplug takes a median of 296 ms and at most 300 ms, and 272 ms (at most 274 ms) after the notice, because two looks 250 ms apart have to agree that the device is gone. `tests/live/measure.sh` repeats it.

On macOS and Windows this was never tried with a real device being plugged or unplugged. On macOS the tests passed in a virtual Mac (macOS 27.3) and on a Mac, and `list` in the virtual Mac shows its two virtual devices with their names, and no device that the system has and the library could not read. There is nothing to plug there. On Windows `list`, `learn`, `watch` and `test` only run in tests of GitHub where no device is plugged in. What is read and how fast on those two systems is not known. On Windows a device that the system has and the library cannot read is not counted and not shown, and `watch` says so.

### Why it does not delete files

Some tools of this kind wipe files when they trip. tripplug does not and will not. On an SSD an overwritten file is not reliably gone, and one false alarm, such as a stick you plugged in by mistake, would cost you your own data. Disk encryption with the machine off protects better: without the key the disk is noise. Lock or switch off the machine, and encrypt the disk.

## Configuration

Exit codes: 0 done, 1 refused to start, or the devices cannot be read or watched, or a file of this program cannot be used, or the output was closed, 2 wrong usage.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
