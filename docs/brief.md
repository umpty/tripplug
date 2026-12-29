# Brief

| Field | Value |
|---|---|
| Size | tool |
| Blueprint | [security-tool.md](https://github.com/umpty/handbook/blob/main/blueprints/security-tool.md) and [cli.md](https://github.com/umpty/handbook/blob/main/blueprints/cli.md) |
| Stack | rust |
| Owner | ssl |

## Problem

A laptop that is taken, or a port that somebody plugs a device into while you are away, is the shortest way into a computer that is on and unlocked. Locking or switching off the moment that happens closes it. The tools that do this each leave something out: one is a kernel module for a single system, one polls and is old, one blocks but does not lock. This tool is for the owner of one computer who wants it to protect itself.

## Users

People who run their own computer on Linux, macOS or Windows and know a terminal: journalists, researchers, people who work in public places, anyone with a laptop that holds more than they want to lose. They know what a disk encryption key is.

## Prior art

Run on 2026-12-29 in a Debian container with a scripted `lsusb` in place of real ports, never on this machine's ports.

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| usbkill (Python, master of 2016 and its README) | Used: started with `--no-shut-down` and a scripted `lsusb`. Its settings file must be in `/etc` or next to it, or it stops | The idea: the list of devices of now is the known set, a change is the trigger. Names the actions that are not a shutdown in its settings | Runs `lsusb` and compares again every 0.25 s, so it costs a process each time. Knows a device only by vendor and product, so a second mouse of the same make is the first. Linux, macOS and BSD only | The known set as the starting point |
| USBGuard 1.1.3 | Used: installed, its version and daemon read. Not used with devices: a container has none | Rules per device, blocks a device before anything uses it, a policy that is generated from the devices of now | Linux only. Blocks, does not lock or switch off. A rule language to learn | Telling devices apart by vendor, product and serial number |
| silk-guardian (kernel module) | Read: its README and source. Not built, because it needs the headers of one kernel | Reacts in the kernel at once | Linux only and built again for each kernel. Any change of a device triggers it, with no list of known ones | The goal of reacting at once |

## What makes this one worth using

1. One program for Linux, macOS and Windows, without a kernel module, a daemon of another project or a build per kernel.
2. It knows the owner's own devices by vendor, product and serial number, so the mouse and the dock do not trigger it, and it says what it can not tell apart.
3. `test` shows what would happen for each real change, and the program in this first slice contains no code that locks or switches off, which a test checks.

This slice reads the devices and their changes. Locking, switching off, the service and `status` are the next slices.

## Stack

Rust: one binary for three systems, no runtime, and the notices of the system are read by the same code on each. `nusb` gives the list of devices and the notices: udev on Linux, IOKit on macOS and the device manager on Windows, with no `unsafe` in this crate. The code that needs a real machine is one file, `src/system.rs`, and the rest runs on scripted sources. Python and Go were ruled out because a security tool that has to be on every system is best one static file.

## Scope

- `tripplug list` shows the devices that are plugged in, and those that the system has and that cannot be read.
- `tripplug learn` takes them as the known ones, with their functions, and names what the old list had and the new one does not.
- `tripplug watch` shows each change, with the time it was seen.
- `tripplug test` shows what a guard would do for each change (`--unknown lock`, `--cord DEVICE lock`), with the same checks at the start, and does nothing.
- `tripplug on` guards the computer with the same rules. Lock is the default. Off only when the settings allow it and the user confirmed it once, never within 300 s after the start or after waking up, 10 s before it happens, and it locks when off fails. `status` asks the system whether it runs and when it last read the list. `pause` stops it for a time. `allow-off` records the confirmation. A log is kept.
- Locking and switching off are never really done by a test: the tests of the repository refuse the commands of the system, and the live script names a recorder.

## Rules of the base

- A device is present, gone or unknown. Gone needs two looks 250 ms apart that both miss it. A failed look is named, tried again every second, and never counts as gone. A device that cannot be read is unknown, named as such after 1.5 s.
- Controllers and built-in hubs never trigger. A device that is there at the start never triggers; it is named.
- A cord has a serial number that no other device shares, is on the list of known devices, and is plugged in. Otherwise `test` refuses to start, and `learn --cord` writes nothing.
- What a change calls for is decided before any line about it is written. A reader of the output that does not read, or that goes away, does not hold anything up.
- `learn` keeps the functions of a device, so a stick that comes back as a keyboard is not the known one.

## The guard as a state machine

The guard is in one of four phases. `src/guard.rs` holds the table, and its tests play it row by row.

| Phase | Means | Goes to | When |
|---|---|---|---|
| not guarding | Something asked for is not true: no rule can fire, a cord is away (also in a pause), or no device can be read | guarding | The cord is seen plugged in again, or a look works again |
| guarding | Watching, nothing called for an action | triggered | A rule fires: it locks at once, and a switch off waits for its time |
| guarding | | paused | `pause` |
| triggered | A reason is open: the lock is not confirmed yet, or a switch off waits | triggered | Another reason: it locks again at once. A reason that is over takes away only itself |
| triggered | | triggered | A lock that failed is tried three times, 3 s apart, then once a minute, for ever; after the third the log and `status` say that the system does not confirm it |
| triggered | | guarding | The lock is confirmed and no switch off waits (or the cord is back, or a stranger is gone, or the switch off was decided against) |
| triggered | | not guarding | The lock is confirmed and a cord is still away, or no device can be read |
| triggered | | paused | `pause`: what waits is cancelled, the trigger is not forgotten |
| paused | Nothing is done, nothing new is remembered; a cord that goes is not armed any more | guarding, triggered or not guarding | The pause ends, by the time awake or by the clock, whichever is first; a lock that was not done is done at once, and a cord that went is named |
| any | A switch off waits | any, locked | The computer wakes up or the clock jumps: the wait is over, it stays locked and does not switch off |

- **Locks come first.** Every trigger locks at once. Switching off is a second step, after the wait, and happens only when: the settings allow it now (read again), it is not within 300 s after the start or after waking up (decided when it fires), the cord is plugged in nowhere (every place is looked at once more), and nothing paused it.
- **Gone is two looks.** A device is gone when two looks 250 ms apart both miss it and the same device, by all it states, is not in another place. A look that fails is named and tried again; a device that cannot be read stays present.
- **A device is known by all it stored**: vendor, product, serial number and functions. One seen for too short a time to read is unknown, named, and never calls for anything by itself. A controller is known by its name, a hub by what the system runs its driver of hubs on, and neither calls for anything.
- **What answers is the truth.** `status` and `pause` ask the running `on` and nothing else. No answer is `not guarding`, and so is a cord that is not there and a list of devices that cannot be read.
- **The service is the user's.** It runs as the user who is signed in, so that it can lock that session and be reached. Whoever is signed in as that user can stop it.

## Non goals

- Destroying files. On an SSD a deletion is not reliable, and one false alarm would cost the owner's own data. Disk encryption with the machine off protects better. The README says it.
- Bluetooth, Thunderbolt, SD cards, network and power as triggers. Later.
- Blocking a device before it is used.
- Telling a device from a copy that carries the same vendor, product and serial number.

## Updates

The umpty installer and Homebrew, as for the other tools. The list of known devices is the only thing kept, in the standard place for settings, as a file with a version. A later version reads the older one.

## Budgets

| Budget | Target | Measured by |
|---|---|---|
| Start, 99th percentile of 200 runs of `--version` | under 50 ms | `benches/budgets.rs` |
| Plug to the line `watch` writes, Linux, 50 devices of the kernel | slowest under 2 s. The unplug includes the 250 ms that two looks must be apart | `tests/live/measure.sh` on a worker of GitHub |

## Entry points

| Input | Defended against |
|---|---|
| Arguments | Parsed into types before anything else. A device is vendor and product in hexadecimal and at most 255 characters of serial number without control characters. Times are whole seconds within limits |
| What a device calls itself | Vendor, product, serial number and names come from the device and can hold anything. Text for people writes control, direction and invisible characters out as `\u{..}`. JSON carries them exactly. All are cut at 255 characters |
| The notices of the system | On Linux the kernel's and udev's messages, from the kernel or udev as sender only. A notice only says that something changed: the list is read again. A change that is missed is found by the new look every `--rescan` seconds, and shown with that said |
| The list of known devices | Read at most 1 MiB and 4096 devices, by version, with no field that is not known and the same check of a serial number as for an argument. A file that is not that is an error that names it, and nothing runs on it. A file that others can write to is refused by `test`. Written next to the old one and renamed, the old one kept, a link followed, readable by the owner only |
| Environment | Only the places of settings: `XDG_CONFIG_HOME`, `HOME` and `APPDATA`, and only as absolute paths |

Out of scope: a device that copies the identity of a known one, a hostile process of the same user that edits the list, and a computer that is already taken over.

## Deviations

- The blueprint asks for a scope guard and findings. This tool does not scan anything. The list of known devices is its scope, and a change is its finding.
- Windows and macOS were never tried with a real device, see the README.

## Done

- Every change of a device that the kernel makes on Linux is shown once, from the notice, in time (budget above).
- `test` never does anything and the program contains no way to.
- Hostile device names and a damaged list of known devices change nothing and say what is wrong.
- `list`, `learn`, `watch` and `test` run on all three systems in CI.
