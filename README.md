<img src=".github/logo.svg" width="72" height="72" alt="">

# tripplug

Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord disappears.

Not released yet. This first version lists the USB devices, learns which ones are yours and shows each change. `test` shows what a rule would do for each change and does nothing. Locking and switching off are not in it yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- tripplug
```

Windows:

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
046d:c52b#C2A04F11  keyboard or mouse  usb 1-2  Logitech USB Receiver
8087:0033  wireless  usb 1-3  Intel Corp. AX211 Bluetooth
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
2026-12-29T12:00:01.234Z  plugged    1234:5678#A1  storage  usb 1-4  Acme Stick  unknown
2026-12-29T12:00:09.870Z  unplugged  1234:5678#A1  storage  usb 1-4  Acme Stick  unknown
```

Show what would happen for each change under a rule, with nothing done:

```sh
tripplug test --unknown lock --cord 046d:c52b#C2A04F11 off
```

```
testing: nothing is locked or switched off
watching 2 devices
an unknown device would: lock
when 046d:c52b#C2A04F11 goes it would: off
2026-12-29T12:00:01.234Z  plugged    1234:5678#A1  storage  usb 1-4  Acme Stick  unknown  would lock (unknown device)
```

`--json` gives one object per line for a program. `--for SECONDS` ends `watch` and `test` after that time. `tripplug help list` and the other commands describe every option and field. `tripplug completions <shell>` prints a completion script and `tripplug man` the manual page.

### How a device is told apart

By its vendor, product and serial number, as the device states them. A device that has no serial number is known as its model: every device of that model is the same to it. A device can also be built to state the identity of another one, so a known device can be copied. Take that into account when you decide what a stranger's plug can do.

A device can call itself anything. In text, control characters, characters that turn the direction of the text and invisible ones are written as `\u{..}`. In JSON they are exact.

### When it sees a change

Linux, macOS and Windows each tell programs when a USB device comes or goes, and tripplug waits for that. It also reads the list again every 10 seconds (`--rescan`), and a change that the system did not announce is shown with `found by a new look`. A device that the system will not let it read is not shown, and nothing says so.

On Linux the notices come from udev. Without udev (some containers and minimal systems) there are none, and the new look every 10 seconds is all that sees a change: `watch` says so when it starts.

Measured on Linux, in a virtual machine of GitHub with 50 plugs and unplugs of a device that exists only in the kernel (usbip, 127.0.0.1): the line appears a median of 377 ms and at most 414 ms after the plug begins, almost all of it the time the kernel needs to bring the device up. From the notice of udev, which `udevadm monitor` saw too, to the line took a median of 0.0 ms and at most 1.6 ms. The unplug takes a median of 22 ms. `tests/live/measure.sh` repeats it.

On macOS and Windows this was never tried with a real device. The list and the notices are read through the same library on both, and `list`, `learn`, `watch` and `test` run on both in tests of GitHub, where no device is plugged in or out. On macOS `list` shows the virtual keyboard and pointer of a virtual Mac (macOS 27.3) with their names, and shows nothing on a Mac with no USB device. Whether a device that is plugged in on macOS or Windows shows up, with the right serial number, and how fast, is not known.

### Why it does not delete files

Some tools of this kind wipe files when they trip. tripplug does not and will not. On an SSD an overwritten file is not reliably gone, and one false alarm, such as a stick you plugged in by mistake, would cost you your own data. Disk encryption with the machine off protects better: without the key the disk is noise. Switch the machine off or lock it, and encrypt the disk.

## Configuration

The list of known devices is the only thing kept: `known.json` in `$XDG_CONFIG_HOME/tripplug`, or `~/.config/tripplug` on Linux, `~/Library/Application Support/tripplug` on macOS and `%APPDATA%\tripplug` on Windows. `--known FILE` names another one. It is readable by its owner only, and written next to the old one and renamed. A file that is not a list of devices stops every command and is named in the message.

Exit codes: 0 done, 1 the devices cannot be read or watched or the list cannot be used, 2 wrong usage.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
