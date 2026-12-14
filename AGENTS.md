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
cd docs && npm run dev         # docs site at localhost:4321/vindu (needs Node 22)
```

## Safety

- `plan`, `export` and `schema` only read. `apply` changes the real Windows machine the
  user is sitting at (registry, installed apps, Explorer restarts). Never run
  `apply`, the installer or the uninstaller without asking the user first.
- Registry reads in tests are fine; registry writes in tests are not.
- `plan` with a `wsl` section runs read-only commands inside installed
  distros (`cat`, `id`, `dpkg-query`), which starts a stopped distro.
- `media --dry-run` only reads. `media` without it needs admin and attaches
  the ISO, but leaves the running Windows alone; still ask first, it takes
  about 10 GB and several minutes. `setup` is for a freshly installed PC
  (it changes sign-in settings, the default user's profile, and restarts
  Windows): never run it on the user's machine.

## Layout

| Path | Purpose |
|---|---|
| `src/config.rs` | Top-level config types, `imports` loading and merging. With `src/settings/`, the source of truth for the YAML format and `schema.json` |
| `src/sections.rs` | Turns each config section into resources (packages, settings, raw registry) |
| `src/settings/` | One file per `settings.<area>`: its config struct and `resources` function; `mod.rs` lists the areas, has the per-option `Setting` wrapper and `dword`/`string`/`absent`/`bits`/`flag` helpers |
| `src/resource.rs` | `Resource` trait (`label`, `check`, `apply`, `effects`), `Status`, `Effect`, shared `Context` |
| `src/tweaks.rs` | `tweaks` section: its config struct and `resources`, wrapped per option like settings |
| `src/features.rs` | Windows optional features (Hyper-V, Sandbox) for `tweaks`: state read from the registry, changed through the DISM API (`dismapi.dll`) |
| `src/xbox_mode.rs` | `settings.gaming.xboxMode`: the PC or handheld version of Xbox mode (feature flag overrides; for handheld also `DeviceForm` and a startup task as SYSTEM that redoes it at each start) |
| `src/services.rs` | `services` section: service startup type through the service control manager |
| `src/scheduled_tasks.rs` | `scheduledTasks` section: tasks in Task Scheduler (COM `ITaskService`), compared by reading back the task's XML; also used by `vindu setup` |
| `src/files.rs` | `files` section: named files written to a `target` from a `source` file or inline `text`, compared byte for byte |
| `src/group_policy.rs` | Policy values saved in the local Group Policy object (`Registry.pol`) and applied by the Group Policy service, for the few Windows blocks writing directly (the widgets policy) |
| `src/registry.rs` | Registry resources (value, absent value or key, DWORD bits) and hive/path parsing |
| `src/packages/` | `packages` section. `mod.rs`: config types (one map per manager); `winget.rs`: winget and Store apps (one `winget export` to check everything, `winget install`/`uninstall` per package); `scoop.rs`: scoop buckets and apps (checked in scoop's folder, changed through `scoop`), and scoop itself as the app `scoop` (`packages.scoop.enable`, required in a `scoop` section and needed by anything installed with scoop; installed from get.scoop.sh); `github.rs`: portable apps from GitHub releases (`.exe` or `.zip`) in `%LOCALAPPDATA%\vindu\apps\<repo>`, added to the user PATH and kept at the latest release |
| `src/wsl/` | `wsl` section. `mod.rs`: config types, installing WSL and distros (via `wsl.exe`, checked in the `Lxss` registry key); `wslconfig.rs`: `.wslconfig`; `distro.rs`: user, `wsl.conf`, apt and scripts inside a distro (commands run as root through `wsl --exec`) |
| `src/http.rs` | HTTPS GET through WinHTTP, and SHA-256 through BCrypt |
| `src/modules.rs` | Programs defined in YAML module files (a file with a `module` key, the program's name), found among `imports` (local, or a URL pinned by SHA-256 and cached in `%LOCALAPPDATA%\vindu\modules`), their options checked and turned into registry, JSON, INI, file and PowerShell resources |
| `src/state.rs` | State file: packages vindu installed, per config file, so they can be removed once dropped |
| `src/programs/` | `programs` section: `mod.rs` and one file per built-in program (`git.rs`, `windows_terminal.rs`), nothing else |
| `src/formats/` | Reading and in-place editing of config files, keeping comments and formatting: `jsonc.rs` (JSON with comments), `gitconfig.rs`, `ini.rs` |
| `src/media/` | `vindu media` and the `install` section. `install.rs`: config types; `unattend.rs`: `autounattend.xml`; `wim.rs`: editions in `install.wim`; `iso.rs`: attaching the ISO (virtual disk API) and writing the new one (IMAPI2); `specialize.rs`: `vindu setup --specialize`, run in Setup's specialize pass before any account exists (HKCU goes to the default user's `NTUSER.DAT`, loaded under `HKLM\vindu_USER`, which `registry.rs` redirects to while loaded); `setup.rs`: `vindu setup`, the first sign-ins (scheduled task, automatic sign-in, restarts). A resource says through `Resource::specialize` whether it can run there |
| `src/effects.rs` | One-off actions after apply (live mouse update, Explorer and WSL restarts) |
| `src/export.rs` | `vindu export`: writes a config from the machine's current state. Settings and tweaks are read generically (`settings::capture_option`): an option's value is the candidate (`true`/`false`, enum names, schema `examples`, or what its resources currently hold) whose resources all match. A text option with a strict format needs a `#[schemars(example = ...)]` to be exportable. |
| `src/main.rs` | CLI (clap) and the plan/apply loop |
| `build.rs` | Embeds icon and version info into `vindu.exe` (winresource) |
| `assets/` | `vindu.svg` is the source icon; `vindu.ico`/`vindu.png` are rendered from it |
| `installer/` | NSIS wizard (`vindu.nsi`) and `path.ps1` PATH helper |
| `scripts/` | `build-installer.sh` builds the setup wizard; `scoop-manifest.sh` writes the scoop manifest `dist/vindu.json`, which the release workflow and CI's `dev` prerelease upload |
| `examples/vindu.yaml` | Example config covering every option |
| `schema.json` | Generated; commit it when the config changes |
| `docs/` | Astro Starlight site for GitHub Pages (`.github/workflows/docs.yml`). The settings, programs, tweaks and WSL reference pages are generated by `docs/scripts/reference.mjs` from `schema.json` and `examples/vindu.yaml` on every build, so doc comments and the example config are the source for them |

## Conventions

- **Config layout:** the top level is `imports`, `packages`, `programs`,
  `settings`, `tweaks`, `services`, `scheduledTasks`, `files`, `registry`, `wsl` and
  `install`. Options go in the `settings` area where people would look for
  them, whether or not Windows shows them in Settings (policies included);
  `tweaks` is for what fits no area (sign-in, boot, hardware and app
  behavior), flat, as `tweaks.<option>`. A policy option turned back to the
  Windows default deletes the policy rather than writing the opposite value
  (`settings::policy`). Windows settings go under `settings.<area>.<option>`,
  named in Windows UI terms (not registry names). Booleans are
  positive (`show*`, `enable*`); more than two states is an enum. Collections
  of named things are maps keyed by name, not lists, so files merge cleanly.
- **Adding a setting:** add the field to the area's struct in
  `src/settings/<area>.rs` (`Option<...>`, doc comment, camelCase in YAML via
  `rename_all`), map it to resources in that file's `resources`, add it to
  `examples/vindu.yaml`, regenerate `schema.json`, and add a parsing test if
  it has non-trivial shape. A new area is a new file plus a field and an
  `area!` entry in `src/settings/mod.rs`. Merging across imported files is
  generic (on the YAML tree) and needs no code.
- **Adding a program:** a new file in `src/programs/` with its struct
  (`enable: bool` first, then `package: Option<Package>`, then its options)
  and a `resources` function that asks for its package through
  `programs::wanted` (with the program's default package, usually winget)
  and adds its settings; then a field in
  `Programs` and a call in `programs::resources`. Never install packages
  directly from a program: going through `Wanted` gives de-duplication with
  `packages` and removal when the program is dropped. Disabling a program
  uninstalls it and leaves its settings files alone.
- Config structs use `deny_unknown_fields` so typos are errors. Keep it.
- Resources must be idempotent: `check` returns `Status::Ok` when nothing needs
  doing, and `apply` must be safe to run again.
- Anything that needs to happen once after changes (refreshes, restarts) is an
  `Effect`, de-duplicated by the engine, not done inside `apply`. Prefer one
  that makes the change visible without signing out (`SettingChange`,
  `SystemParameter`, `Run`); otherwise add a `Note` saying what is needed.
- Prefer native Windows APIs (`windows-registry`, `windows-sys`) over shelling
  out. winget and scoop are the exception, driven through their CLIs.
- Errors use `anyhow` with context. One failing resource must not stop the run.
- Plan output: `+` add, `~` change (`current -> desired`), `-` remove,
  `=` ok (verbose), `!` error.
- Packages vindu installs are recorded per config file in
  `%LOCALAPPDATA%\vindu\state.json` (`src/state.rs`). One that later leaves
  the config is uninstalled; one that was already installed is never
  recorded, so dropping it leaves it alone. A resource reports what it
  installs or removes through `Resource::tracked`.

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
