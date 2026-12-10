# vindu

Declarative setup for a Windows desktop. Describe the machine in a YAML file;
`vindu` checks each item and changes only what doesn't match, so running it again
does nothing.

```yaml
packages:
  winget:
    Git.Git: true
settings:
  mouse:
    acceleration: false
  explorer:
    showFileExtensions: true
```

```
vindu plan  -c vindu.yaml    # show what would change, change nothing
vindu apply -c vindu.yaml    # make the machine match
vindu forget winget:Git.Git # keep a package vindu installed when it leaves the config
vindu export -o vindu.yaml   # write a config from this machine's current state
vindu export settings.mouse  # print one section (settings, settings.<area>, tweaks, packages, wsl)
vindu schema > schema.json   # JSON schema for editor autocomplete
```

`plan` output: `+` will be added, `~` will change (`current -> desired`),
`-` will be removed, `!` could not be checked. Pass `-v` to also list items that already match.

See [examples/vindu.yaml](examples/vindu.yaml) for every option. `settings` covers
these areas, named after the Windows Settings pages: `personalization`,
`desktop`, `taskbar`, `start`, `search`, `explorer`, `mouse`, `keyboard`,
`accessibility`, `multitasking`, `notifications`, `privacy`, `system`, `gaming`
and `region`. A few options write to `HKLM` and need admin rights; their
descriptions say so, and `vindu apply` asks to run as administrator when one
of them needs changing.

`tweaks` covers changes without a Settings page: policies, the classic
right-click and Start menus, hibernation, IPv6, AI features (Recall, Click to
Do, Notepad, Paint) and more. `services` sets the startup type of Windows
services by name (`DiagTrack: disabled`).

`wsl` installs Windows Subsystem for Linux and the distros you list, sets the
default distro, and manages `%USERPROFILE%\.wslconfig` (memory, processors,
networking mode and the other options in the WSL Settings app). Installing WSL
asks for admin and may need a restart; run `vindu apply` again afterwards.

Inside each distro, vindu can create the default user, set `/etc/wsl.conf`
values, install apt packages and run your own setup scripts, in that order:

```yaml
wsl:
  distros:
    Ubuntu-24.04:
      user: me
      enableSystemd: true
      apt: { git: true, build-essential: true }
      scripts:
        10-setup: wsl/setup.sh
```

A user vindu creates has no password; set one with
`wsl -d <distro> -u root passwd <user>` to use sudo. Script paths are relative
to the config file that lists them. Scripts run in name order, as the distro's
`user` unless they say `{ path: ..., user: root }`. vindu keeps a copy of each
script that ran in `/var/lib/vindu/scripts` inside the distro and runs it again
whenever the file differs, so write scripts that are safe to run more than
once. On a fresh machine, `plan` shows everything inside a distro as happening
after the distro is installed.

`.wslconfig` and `wsl.conf` changes take effect when WSL restarts: pass
`--restart-wsl` to `apply` to restart a distro before running its packages and
scripts, and shut WSL down at the end (this closes all open WSL shells,
including one vindu was started from), or run `wsl --shutdown` yourself.

## Splitting the config

A config can pull in other files with `imports`, relative to the file that
lists them. A folder imports every `.yaml`/`.yml` file in it.

```yaml
imports:
  - ./apps/dev.yaml
  - ./desktop
```

All files are merged into one config, key by key: one file can add
`packages.winget` and `settings.explorer`, another more packages and
`settings.mouse`. Keys match regardless of case, and registry paths match
however the hive is spelled (`HKCU` or `HKEY_CURRENT_USER`). If two files give
the same setting different values, vindu stops and names both files. A file imported more than once is loaded once; import cycles
are an error.

## Install

Run `vindu-setup-<version>.exe`. It installs vindu for your user into
`%LOCALAPPDATA%\Programs\vindu` and adds it to your PATH; no admin rights needed.
Open a new terminal afterwards. Uninstall from Settings > Apps.

For an unattended install: `vindu-setup-<version>.exe /S`.

Or with [scoop](https://scoop.sh):

```
scoop install https://github.com/lmrisdal/vindu/releases/latest/download/vindu.json
```

## Editor autocomplete

Put this on the first line of your config (VS Code needs the Red Hat YAML extension):

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/lmrisdal/vindu/main/schema.json
```

Regenerate `schema.json` after changing `src/config.rs`.

## Building

vindu targets Windows only. From WSL (Ubuntu) it cross-compiles with mingw-w64;
`.cargo/config.toml` makes that the default target.

```
sudo apt install build-essential mingw-w64
rustup target add x86_64-pc-windows-gnu
cargo build --release
cargo test                     # test .exe runs on Windows through WSL interop
```

The result is `target/x86_64-pc-windows-gnu/release/vindu.exe`. It can be run
straight from WSL; it executes on Windows as your user.

To build the setup wizard as well (needs `sudo apt install nsis`):

```
scripts/build-installer.sh     # -> dist/vindu-setup-<version>.exe
```

## Layout

| File | What it does |
|---|---|
| `src/config.rs` | Config types; source of the YAML format and the schema |
| `src/settings/` | One file per `settings` area: its options and how they map to resources |
| `src/modules.rs` | Turns the config into resources |
| `src/resource.rs` | The `Resource` trait: `check` and `apply` |
| `src/tweaks.rs` | `tweaks`: options without a Settings page, and how they map to resources |
| `src/programs/` | `programs`: apps vindu installs and configures, one file per program |
| `src/services.rs` | Service startup type resource |
| `src/registry.rs` | Registry resources: a value, a value or key that must not exist, some bits of a DWORD |
| `src/packages/` | `packages`: winget and Store apps (one `winget export` to check all) and scoop buckets and apps |
| `src/wsl/` | WSL: installing WSL and distros, `.wslconfig`, and the user, `wsl.conf`, apt packages and scripts inside each distro |
| `src/effects.rs` | Things to run once after applying (mouse refresh, Explorer restart) |
| `src/export.rs` | `vindu export`: a config from the machine's current state |

## Not done yet

- `update`: upgrade managed packages
- More modules: files and symlinks, optional features, removing built-in apps
- Settings that need binary registry values (Do not disturb, Start folders,
  visual effects)
- Elevation for `HKLM` settings
