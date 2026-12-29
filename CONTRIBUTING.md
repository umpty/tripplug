# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- Rust through [rustup](https://rustup.rs); the toolchain is pinned in `rust-toolchain.toml`
- make
- `make setup` installs the remaining tools

## Files that are not covered

`src/system.rs` is left out of the coverage floor. It asks the operating system for the devices and for notices of changes, which needs a real machine. What it returns is decided on in the other files, and those run on scripted sources. On Linux `tests/live/measure.sh` plugs and unplugs a device that exists only in the kernel (the `dummy_hcd` module) and runs against the real binary. `.github/workflows/live-linux.yml` does that on a worker of GitHub.

## The release

`.github/workflows/release.yml` belongs to this project (`.github/unmanaged`): its release job stops when the program for one of Linux, macOS or Windows is missing.

## The action

Locking and switching off exist in `src/action.rs` only. Every test starts the program with `TRIPPLUG_FORBID_SYSTEM_ACTIONS` set, which makes it refuse the commands of the system, and `tests/cli/common.rs` refuses to run `on` without a limit of time. A unit test that reaches the real action panics. Really carrying them out is only done in a container, in a virtual Mac (`macvm`) or on a worker of GitHub, never on the computer you work on.

## Tests that need a real device

Nothing here locks, switches off or starts another program, and `tests/cli/source.rs` fails when code appears that does. The live script needs root, loads kernel modules and plugs a device in the kernel of the machine it runs on. Run it on a worker or in a virtual machine, never on the computer you work on.
