<img src=".github/logo.svg" width="72" height="72" alt="">

# tripplug

Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord disappears.

Not released yet. Tried with devices only on Linux, and there with made up ones; on macOS and Windows no device was ever plugged in. `tripplug on` guards your computer: when a device that is not known appears, or a cord goes, it locks. It can switch the computer off too, but only when you wrote that in the settings and confirmed it once. Nothing in it deletes, wipes or overwrites anything but its own files.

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
when a device that is not known, or cannot be read, appears: lock (command: loginctl --no-ask-password lock-session c2, or xdg-screensaver lock)
when the cord 046d:c52b#C2A04F11 goes: lock (command: loginctl --no-ask-password lock-session c2, or xdg-screensaver lock)
not safe on this machine: no disk encryption was found: whoever takes the computer can read the disk without a password
```

Start it when you sign in, as a service of your own, with the same rules:

```sh
tripplug service install --unknown lock --cord 046d:c52b#C2A04F11 lock
```

Ask the `on` that runs, not a file, what is true now:

```sh
tripplug status
```

```
guarding
pid 4021, last saw the list of devices 2026-12-29T12:00:01.234Z
the cord 046d:c52b#C2A04F11 is there: armed
guards: a device that is not known, or cannot be read, appears: lock
guards: the cord 046d:c52b#C2A04F11 goes: lock
switching off is not allowed; 2 known devices
```

The first line is `guarding`, `triggered`, `paused` or `not guarding`, and it says what is true at this moment. It is `not guarding` when nothing answers, when a cord is not there (also during a pause), and when no device can be read. The exit code is 0 for guarding and triggered, 3 for paused and 1 for not guarding. It also says for how long switching off is still held back after the start or after waking up, and when the system does not confirm a lock.

`--json` gives one object per line for a program. `--for SECONDS` ends `watch` and `test` after that time. `tripplug help list` and the other commands describe every option and field. `tripplug completions <shell>` prints a completion script and `tripplug man` the manual page.

### A device is present, gone or unknown

- **Present** and **gone** are only said after the system said so and it was checked. A device is gone when two looks at the list, 250 ms apart, both do not find it. One look that misses it, or a look that fails, is not an unplug.
- **Unknown** is a device that is not on your list, and also a device that the system has and tripplug cannot read completely (for example a serial number that cannot be read). That is the most unknown one, and it is shown as `not readable` with the reason. A device that is still being set up is given 1.5 s before it is named.
- A device that stays in its place and is read differently twice in a row, by its vendor, product, serial number or functions, counts as one that went and another that came.
- A look that fails is named once, tried again every second and never counts as a device that is gone. When it works again, that is said. `watch` and `test` end at `--for`, when you end them, or when their output is closed (exit 1). The first look at the start has to work.
- A device that came and went before it could be read is shown as `plugged gone`, and is unknown.
- The system sends a notice for each change. Every `--rescan` seconds (10) the list is read again as well, and a change that came without a notice is shown with `found by a new look`. After a sleep, which a jump of the clock shows, it looks at once.

### What `on` does

It is a state machine, written in `docs/brief.md` and tested as a table: **guarding**, **triggered**, **paused**, **not guarding**.

- **Lock is the default, and it comes first.** A trigger locks at once, always. Switching off comes only after that, and only when a rule says `off` and `tripplug allow-off` was run and confirmed once (`--yes` in a script). It is read again just before: `allow-off --revoke` reaches the `on` that runs, and a switch off that was waiting does not happen.
- **Off waits, and looks again.** Never within 300 s after the start of `on` or after waking up: it locks then, and says why. A cord that goes that early only locks, and the switching off does not come later; `service install` and `status` say it. After that it waits 10 s. When the computer wakes up or the clock jumps in those 10 s, the wait is over: it stays locked and does not switch off. Just before, it looks once more at every place for the cord: a cord that is plugged in anywhere stops it, and so does a pause or a stranger that is gone again. When switching off fails, it says so and locks.
- **Triggered stays triggered** until the lock has worked. A lock that fails is said and tried three times, 3 s apart; after that once a minute, and the log and `status` say that the system does not confirm the lock. When a pause ends, a lock that was not done is done at once. Another device, a wait or a pause does not make it forget, and a reason that is over takes away only itself: a cord that was pulled is still gone when a stranger comes and goes.
- **A cord that moves** from one port to another is not gone: the same device, by all it states, in another place at the same look. On macOS a short loss in the same port is the same, because the place there is new each time.
- **Paused** is a state of its own, in the first line of `status`, in JSON and in the exit code. `tripplug pause 10m` is told to the `on` that runs (at most 12 hours), and ends by the time awake or by the clock, whichever is first, so a clock that is set back cannot make it longer. A pause does not forget a trigger. What is plugged in during a pause and stays is named when it ends, and not acted on. Without an `on` that answers, `pause` says that nothing was paused.
- **A cord that is away** is `not armed` in `status` until it is seen again. A service starts without it and arms it when it is seen; `on` itself refuses to start without it.
- **A device seen for a moment** (it came and went before it could be read) is named, and never calls for anything by itself, also not when it has the vendor and product of a device of yours. A controller never does, by its name. A device that stays unreadable locks and never switches off.
- **A hub** is what the system itself runs its driver of hubs on, in every function of the device (Linux), or a device of which every function is a hub (macOS, Windows). A device that says it is a hub and has a keyboard function is a device. An unknown real hub is only shown, never acted on: the devices behind it are.
- **A look that fails** is tried again every second and named. It never counts as a device that is gone, and `on` goes on.
- **The output never holds it up.** What a change calls for is done before a line about it is written, and a reader of the output that does not read, or that goes away, changes nothing. The lines go to a log, `tripplug.log` in the directory of the state, which starts again at 1 MiB, through a thread of its own.
- **status asks the `on` that runs.** It answers over a port of this computer that only answers to a program that can read a file of the owner, and has no state file that can say it runs when it does not. `test` does not answer, and never makes `status` say anything.
- **What it runs.** Locking, Linux: `loginctl --no-ask-password lock-session <your session>`, and after it ended well it asks the session whether it is locked (`LockedHint`); then `xdg-screensaver lock` and `gnome-screensaver-command --lock` if they exist. Never `lock-sessions`, which asks for the password of root. At the start it checks which of these exist for you, and refuses to start when none does. Each lock command has 2 s. macOS: `pmset displaysleepnow`, and at the start `sysadminctl -screenLock status` says whether the password is asked at once. When it is not, a lock is opened again without it, so `on` and `service install` refuse to start and name the place of the setting (System Settings > Lock Screen > Require password after screen saver begins or display is turned off: Immediately). `--accept-no-password` starts anyway. Windows: `rundll32.exe user32.dll,LockWorkStation`, which locks the session of the user and does not work from a service of the system. Off: `systemctl poweroff` or `shutdown -h now`, `shutdown -h now` (needs root: `on` says that it will lock instead), `shutdown /s /t 0`; 20 s each. A program that holds a shutdown (a `block` inhibitor on Linux) makes switching off fail, and `on` then locks. On Linux `allow-off`, `on` and `service install` ask logind whether this account may switch off, without switching off, and say "it will only lock" when it may not. `settings.json` can name other commands, each a program and its arguments, for `lock` and `off`; the file may not be writable by others.
- **Not safe on this machine.** `on` says at the start what it found: no disk encryption (Linux: no encrypted block device; macOS: FileVault off), a password that is not asked at once after a lock (macOS), and sleep that keeps the key of the disk in memory. It cannot tell the first on Windows, and says so. A computer that is locked and takes the disk key into sleep can be read by someone who has the tools; encrypt the disk and let the computer hibernate instead of sleeping.

### The service

`tripplug service install` writes a service for **you, not for the system**, and starts it: a unit of systemd for the user (`~/.config/systemd/user/tripplug.service`), an agent of launchd (`~/Library/LaunchAgents/org.umpty.tripplug.plist`) or a task at sign in on Windows. It checks everything that `on` checks first, and `--dry-run` shows what it would write and run. Installing again starts the service again with the new rules, and says that it runs with them only when the service answers `status` with exactly those rules; if it does not, install says so and ends with 1. `tripplug service remove` stops it and removes the file that install wrote. It names what stays (the list of known devices, the settings and the log) and removes those too with `--all`; the small file by which `status` finds the service always goes. On Linux look with `journalctl --user -u tripplug`, and with `tripplug status` everywhere.

It is a service of the user because a service of the system cannot lock the session of the user and cannot be reached by `status` and `pause` of the user. **Whoever is signed in as you can stop it, change it and pause it, and no password is asked**: also somebody at your open computer. It is restarted after a crash, never given up on, and a stranger that is plugged in while it is not running is named at its next start and not acted on.

### The safest first trial

Do this on your own computer, one step at a time, and never with `service` or `allow-off` at first.

1. Only looking. Plug in a stick that has a serial number, run `tripplug list`, then `learn`, then `watch --for 300`. Pull it, put it in another port, put it behind a hub, and let the computer sleep and wake with it. Each change must show once, with the same name. This cannot act.
2. The same with `test --unknown lock --cord <stick> lock --for 600`. It says what would happen and cannot act. Nothing may show as "would" while the stick is in, above all after waking.
3. `on` with a harmless command. Write a settings file of its own, with `"lock": [["/usr/bin/touch", "/tmp/tripplug-would-lock"]]` in `commands`, give it with `--settings`, and run `on` with `--for 600`. Pull the stick and look whether that file is there.
4. Then the real lock, with your work saved, the password setting at Immediately, the password known, and `--for 120`, so that it ends by itself whatever happens.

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

### What was tried, per system

Linux, in a virtual machine of GitHub, with 50 plugs and unplugs of a device that exists only in the kernel (usbip, 127.0.0.1): the line appears a median of 400 ms and at most 422 ms after the plug begins, almost all of it the time the kernel needs to bring the device up. After the kernel notice, which `udevadm monitor --kernel` saw too, a plug takes a median of 21 ms and an unplug 272 ms, because two looks 250 ms apart have to agree that the device is gone. `tests/live/measure.sh` repeats it.

Also on that machine, `on` was run with a recorder in place of the last step: it did nothing at the start, locked when the cord went and when an unknown device was plugged in, and did nothing during a pause. `status` and `pause` were answered by the running `on`. The tests of the repository also run the real program on Linux against a tree of made up devices (only a build for testing reads it), with a recorder as command: `on` does nothing at the start, locks for a stranger that comes, does nothing during a pause, and a cord that goes in the first five minutes only locks. The state machine, the choice of lock commands, the service files and the clock (sleep, wake, clock set back) are tested in the repository with stand-ins.

Linux, in a container with systemd and a user service that `tripplug service install` wrote and enabled, with a stand-in for the USB tree (a tmpfs over `/sys/bus`) and a stand-in for the screen locker of a desktop: `status` and `pause` reached the service; an unknown device that was plugged in locked; a lock that the stand-in refused was tried three times and then once a minute, `status` and the log said that the system does not confirm it, and the next try after the stand-in worked again locked; a cord that was away made `status` say `not guarding`, also during a pause; installing again with other rules restarted the service and said it ran with them; `service remove` named the three files that stay and `--all` removed them; `allow-off` said that this account may not switch off without a password until a rule of polkit allowed it; a cord that went in the first five minutes locked and did not switch off, and a cord that went later locked and 10 s afterwards switched the container off. Not tried: a real desktop session, so the lock of logind was never seen to lock a screen, a real USB device, and a real sleep and wake (the wait for switching off that ends at a jump of the clock is only tried with a scripted clock).

macOS 27.3, in a virtual Mac: the program builds, passes the lint and all tests. `on` and `service install` refused to start because the password is not asked at once there, named the place of the setting, and started with `--accept-no-password`. The launch agent was written, installed, installed again with other rules (the old one was stopped first, and the new service answered `status` with the new rules before install said so) and removed, with the files that stay named and `--all` removing them. The lock command, `pmset displaysleepnow`, ended well, started by the program itself; whether a screen was locked cannot be seen in a virtual Mac. No device can be plugged in or unplugged there, so the events that make `on` act came from tests with recorded events, not from a device. Switching off was not done. Nothing was tried on a real Mac, and macOS 15 was not tried again for this version.

Windows: the tests of GitHub run `list`, `learn`, `watch` and `test` with no device plugged in. `on`, the scheduled task and a real device were never tried. A device that the system has and the library cannot read is not counted and not shown, and `watch` says so.

### Why it does not delete files

Some tools of this kind wipe files when they trip. tripplug does not and will not. On an SSD an overwritten file is not reliably gone, and one false alarm, such as a stick you plugged in by mistake, would cost you your own data. Disk encryption with the machine off protects better: without the key the disk is noise. Lock or switch off the machine, and encrypt the disk.

## Configuration

Exit codes: 0 done (and `status`: guarding or triggered), 1 refused to start (no list, an empty list, a list that others can write to, off that is not allowed, a cord that cannot be used, no password asked at once on macOS, a service that does not run with the new rules), or the devices cannot be read or watched, or a file of this program cannot be used, or the output of `watch` or `test` was closed, or `status`: not guarding, 2 wrong usage, 3 `status`: paused.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
