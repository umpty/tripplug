<img src=".github/logo.svg" width="72" height="72" alt="">

# tripplug

Locks or switches off your own computer when an unknown USB device appears or a device you wear as a cord disappears.

Not released yet.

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

```sh
tripplug
```

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
