# Vindu

Vindu (Norwegian for "window") sets up a Windows desktop from a YAML file. The file lists the apps,
Windows settings and WSL distros the machine should have; `vindu plan` shows
what differs from the real machine, and `vindu apply` changes only that, so
running it a second time does nothing.

Inspired by [Nix](https://nixos.org) and
[Home Manager](https://github.com/nix-community/home-manager): the machine is
described in a file kept in Git and applied with one command. Unlike Nix, Vindu
doesn't build the system from scratch; it checks each item on an existing
Windows install and changes the ones that don't match.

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

Vindu only manages what the config lists: an option left out is left alone,
not reset. Packages are the exception: one Vindu installed is uninstalled when
it leaves the config. `vindu export` writes a config from the machine's current
state.

Documentation: https://lmrisdal.github.io/vindu/

## What it manages

| Section    | What it covers                                                                                                  |
| ---------- | --------------------------------------------------------------------------------------------------------------- |
| `packages` | Apps installed with winget, from the winget repository or the Microsoft Store, with scoop, or from GitHub releases. |
| `programs` | Apps Vindu installs and configures, such as Git and Windows Terminal, or removes, such as Edge and OneDrive. Others can be added with `modules`. |
| `settings` | Windows settings, grouped and named like the pages of the Settings app.                                         |
| `tweaks`   | Changes without a page in Settings: policies, the classic right-click menu, hibernation, AI features and more.  |
| `services` | The startup type of Windows services.                                                                           |
| `registry` | Raw registry values, for anything `settings` and `tweaks` don't cover.                                          |
| `wsl`      | WSL and its distros, `.wslconfig`, and inside each distro its user, `wsl.conf`, apt packages and setup scripts. |
| `imports`  | Other config files to merge in.                                                                                 |

[examples/vindu.yaml](examples/vindu.yaml) shows every option.

## Install

Download `vindu-setup-<version>.exe` from the
[latest release](https://github.com/lmrisdal/vindu/releases/latest). It installs
per user and adds Vindu to your PATH; no admin rights needed. Or with
[scoop](https://scoop.sh):

```
scoop install https://github.com/lmrisdal/vindu/releases/latest/download/vindu.json
```

Vindu targets Windows 11.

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
