<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/header-dark.svg">
    <img src="assets/header-light.svg" width="344" alt="Vindu">
  </picture>
</p>

Vindu (Norwegian for "window") sets up a Windows machine declaratively from a YAML file. System settings, apps, debloat tweaks and more.

Inspired by [Nix](https://nixos.org) and
[Home Manager](https://github.com/nix-community/home-manager): the machine is
described in a file kept in Git and applied with one command.

```yaml
packages:
  winget:
    Git.Git: true
settings:
  taskbar:
    alignment: left
  explorer:
    showFileExtensions: true
    showHidden: true
```

```
> vindu plan
  + package winget:Git.Git: install
  ~ settings.taskbar.alignment: center -> left
  ~ settings.explorer.showHidden: false -> true

3 to change, 1 already ok, 0 failed
```

## Install

Download `vindu-setup-<version>.exe` from the
[latest release](https://github.com/lmrisdal/Vindu/releases/latest). It installs
per user and adds Vindu to your PATH; no admin rights needed. Or with
[scoop](https://scoop.sh):

```
scoop install https://github.com/lmrisdal/Vindu/releases/latest/download/vindu.json
```

Vindu is only tested on Windows 11.

## Building

Vindu is written in Rust and cross-compiles from Linux or WSL with mingw-w64:

```
sudo apt install build-essential mingw-w64
rustup target add x86_64-pc-windows-gnu
cargo build --release
```

The result is `target/x86_64-pc-windows-gnu/release/vindu.exe`. From WSL it runs
directly, on Windows as your user, and so does `cargo test`.
`scripts/build-installer.sh` builds the setup wizard (needs `nsis`).
[AGENTS.md](AGENTS.md) describes the code layout and conventions.
