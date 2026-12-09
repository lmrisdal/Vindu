# AGENTS.md

Guidance for coding agents working in this repo. See README.md for the
user-facing docs.

## What this is

Vindu is a declarative setup tool for a Windows desktop, written in Rust. The
user describes the machine in a YAML file; `vindu plan` shows what differs and
`vindu apply` changes only that, so running it twice does nothing the second
time. The product name is "Vindu" in anything user-facing (installer, Apps
list, file properties); the command, crate, folders and filenames stay
lowercase `vindu`.

Real machine configs live in users' own repos, not here; `examples/` has a
sample.

## Environment

- Development happens on Linux, typically WSL on the Windows machine being
  configured, and cross-compiles to a Windows-only `.exe`. There is no native
  Windows build setup.
- `.cargo/config.toml` sets the default target to `x86_64-pc-windows-gnu`
  (cross-compiled with mingw-w64). Don't add a Linux build path: `main.rs`
  has a `compile_error!` for non-Windows targets on purpose.
- In WSL, Windows `.exe` files run directly through interop and execute on
  Windows as the current user. That is how `cargo test` and `cargo run` work.
  On Linux without WSL the build works, but running needs Wine or a Windows
  machine.
- Needed packages (Debian/Ubuntu names): `build-essential mingw-w64 nsis
  librsvg2-bin icoutils`, and Rust with
  `rustup target add x86_64-pc-windows-gnu`.

## Commands

```
cargo build                    # debug build
cargo test                     # unit tests (run on Windows via interop)
cargo fmt && cargo clippy      # keep both clean, no warnings
cargo run -- plan -c examples/vindu.yaml -v
cargo run -q -- schema > schema.json   # after changing src/config.rs
scripts/build-installer.sh     # release build + dist/vindu-setup-<version>.exe
```

## Safety

- `plan` and `schema` only read. `apply` changes the real Windows machine the
  user is sitting at (registry, installed apps, Explorer restarts). Never run
  `apply`, the installer or the uninstaller without asking the user first.
- Registry reads in tests are fine; registry writes in tests are not.
- `plan` with a `wsl` section runs read-only commands inside installed
  distros (`cat`, `id`, `dpkg-query`), which starts a stopped distro.

## Layout

| Path | Purpose |
|---|---|
| `src/config.rs` | Top-level config types, `imports` loading and merging. With `src/settings/`, the source of truth for the YAML format and `schema.json` |
| `src/modules.rs` | Turns the config into resources (packages, settings, raw registry) |
| `src/settings/` | One file per `settings.<area>`: its config struct and `resources` function; `mod.rs` lists the areas and has `dword`/`string`/`flag` helpers |
| `src/resource.rs` | `Resource` trait (`label`, `check`, `apply`, `effects`), `Status`, `Effect`, shared `Context` |
| `src/registry.rs` | Registry value resource and hive/path parsing |
| `src/winget.rs` | winget packages: one `winget export` to check everything, `winget install` per package |
| `src/wsl/` | `wsl` section. `mod.rs`: config types, installing WSL and distros (via `wsl.exe`, checked in the `Lxss` registry key); `wslconfig.rs`: `.wslconfig`; `distro.rs`: user, `wsl.conf`, apt and scripts inside a distro (commands run as root through `wsl --exec`); `ini.rs`: INI editing |
| `src/effects.rs` | One-off actions after apply (live mouse update, Explorer and WSL restarts) |
| `src/main.rs` | CLI (clap) and the plan/apply loop |
| `build.rs` | Embeds icon and version info into `vindu.exe` (winresource) |
| `assets/` | `vindu.svg` is the source icon; `vindu.ico`/`vindu.png` are rendered from it |
| `installer/` | NSIS wizard (`vindu.nsi`) and `path.ps1` PATH helper |
| `examples/vindu.yaml` | Example config covering every option |
| `schema.json` | Generated; commit it when the config changes |

## Conventions

- **Config layout:** the top level is `imports`, `packages`, `settings`,
  `registry` and `wsl`. Windows settings go under `settings.<area>.<option>`, at most
  three levels, named in Windows UI terms (not registry names). Booleans are
  positive (`show*`, `enable*`); more than two states is an enum. Collections
  of named things are maps keyed by name, not lists, so files merge cleanly.
- **Adding a setting:** add the field to the area's struct in
  `src/settings/<area>.rs` (`Option<...>`, doc comment, camelCase in YAML via
  `rename_all`), map it to resources in that file's `resources`, add it to
  `examples/vindu.yaml`, regenerate `schema.json`, and add a parsing test if
  it has non-trivial shape. A new area is a new file plus a field and an
  `area!` entry in `src/settings/mod.rs`. Merging across imported files is
  generic (on the YAML tree) and needs no code.
- Config structs use `deny_unknown_fields` so typos are errors. Keep it.
- Resources must be idempotent: `check` returns `Status::Ok` when nothing needs
  doing, and `apply` must be safe to run again.
- Anything that needs to happen once after changes (refreshes, restarts) is an
  `Effect`, de-duplicated by the engine, not done inside `apply`. Prefer one
  that makes the change visible without signing out (`SettingChange`,
  `SystemParameter`, `Run`); otherwise add a `Note` saying what is needed.
- Prefer native Windows APIs (`windows-registry`, `windows-sys`) over shelling
  out. winget is the exception, driven through its CLI.
- Errors use `anyhow` with context. One failing resource must not stop the run.
- Plan output: `+` add, `~` change (`current -> desired`), `=` ok (verbose),
  `!` error.

## Installer

- Installs per user into `%LOCALAPPDATA%\Programs\vindu`, no admin, adds that
  folder to the user PATH, and registers under
  `HKCU\...\Uninstall\vindu`.
- NSIS here is built with a 1024-character string limit, so PATH is edited by
  `installer/path.ps1`, not in NSIS. Don't move PATH editing into NSIS. The
  helper keeps the value as `REG_EXPAND_SZ` and never expands entries.
- The version comes from `Cargo.toml` via `cargo pkgid`.

## Gotchas

- Running commands from Windows with `wsl -- bash -lc '...'` expands `$vars`
  before bash sees them. Put multi-line or `$`-heavy commands in a script file
  and run `wsl -- bash /mnt/c/.../script.sh`.
- `sed` replacements containing Windows paths turn `\a`, `\v` and similar
  into control characters. Edit such files with a real editor or rewrite them.
- In WSL, keep the checkout on the Linux filesystem (e.g. under `~`), not
  under `/mnt/c`; builds there are much slower.

## Working with the user

Take one step at a time and do only what was asked. Don't add roadmap items,
extra features or offers to commit unless the user brings them up.
