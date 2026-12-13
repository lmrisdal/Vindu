//! `wsl`: Windows Subsystem for Linux, its distros, and what is inside them.
//!
//! WSL itself and distros are installed with `wsl.exe`. Installed distros and
//! the default one are read from the registry (`HKCU\...\Lxss`), so checking
//! them works before WSL is installed. Everything inside a distro (user,
//! `/etc/wsl.conf`, apt packages, scripts) is in `distro.rs`; `.wslconfig` is
//! in `wslconfig.rs`.

mod distro;
pub mod ini;
mod wslconfig;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::process::{Command, Output};

use anyhow::{Context as _, Result, bail};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::programs::git::GitSettings;
use crate::resource::{Context, Effect, Resource, Status};

pub use distro::{pending, read_home_file, write_home_file};
pub use wslconfig::WslConfig;

const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Wsl {
    /// Linux distros to install and set up, keyed by the name
    /// `wsl --list --online` shows (e.g. `Ubuntu-24.04`, `Debian`). The value
    /// is `true`, or options. Having a `wsl` section at all installs WSL
    /// itself.
    #[serde(default)]
    pub distros: BTreeMap<String, Distro>,
    /// The distro `wsl` opens when no distro is named.
    pub default_distro: Option<String>,
    /// Settings for all distros, as in the WSL Settings app. Saved in
    /// `%USERPROFILE%\.wslconfig`; they take effect after WSL restarts.
    pub config: Option<WslConfig>,
}

/// A distro to install, with what to set up inside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Distro(pub DistroOptions);

#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DistroOptions {
    /// The user `wsl` logs in as. Created if missing (added to the `sudo` or
    /// `wheel` group, with no password: set one with
    /// `wsl -d <distro> -u root passwd <user>` to use sudo).
    pub user: Option<String>,
    /// `/etc/wsl.conf` `[boot] systemd`: run systemd, so services work.
    pub enable_systemd: Option<bool>,
    /// `/etc/wsl.conf` `[interop] enabled`: run Windows programs from Linux.
    pub enable_interop: Option<bool>,
    /// `/etc/wsl.conf` `[interop] appendWindowsPath`: add the Windows PATH
    /// to the Linux `$PATH`.
    pub enable_windows_path: Option<bool>,
    /// `/etc/wsl.conf` `[automount] enabled`: mount Windows drives under
    /// `/mnt`.
    pub enable_automount: Option<bool>,
    /// `/etc/wsl.conf` `[network] hostname`.
    pub hostname: Option<String>,
    /// Other `/etc/wsl.conf` values, keyed by section, then key (e.g.
    /// `automount: { options: "metadata" }`).
    #[serde(default)]
    pub wsl_conf: BTreeMap<String, BTreeMap<String, ConfValue>>,
    /// apt packages to install, keyed by package name. The value is `true`.
    /// Needs a Debian-based distro (Debian, Ubuntu, Kali, ...).
    #[serde(default)]
    pub apt: BTreeMap<String, Install>,
    /// `true` installs Docker (with Compose and Buildx) from the distro's
    /// own packages and lets `user` run it without sudo. Needs
    /// `enableSystemd: true`. Uninstalling (`false`) is not supported.
    pub docker: Option<bool>,
    /// Global git settings for `user`, in the distro's `~/.gitconfig`.
    pub git: Option<GitSettings>,
    /// Git repositories to clone for `user`, keyed by folder (`~/...` or an
    /// absolute path), with the URL to clone as the value. A folder that is
    /// already a repository is left alone: vindu never pulls or changes it.
    /// Needs `git` in the distro (included in Ubuntu).
    #[serde(default)]
    pub repos: BTreeMap<String, String>,
    /// Shell scripts to run inside the distro, in name order, after the
    /// packages. A script runs again whenever it changes, so write it to be
    /// safe to run more than once. The value is a file path (relative to the
    /// config file that lists it), the script itself written as a YAML block
    /// (`|`), or `{ path, user }` or `{ run, user }`.
    #[serde(default)]
    pub scripts: BTreeMap<String, Script>,
}

impl<'de> Deserialize<'de> for Distro {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DistroVisitor;

        impl<'de> Visitor<'de> for DistroVisitor {
            type Value = Distro;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("`true` or distro options")
            }

            fn visit_bool<E: de::Error>(self, install: bool) -> Result<Distro, E> {
                if install {
                    Ok(Distro::default())
                } else {
                    Err(E::custom(
                        "`false` (uninstall) is not supported; remove the distro instead",
                    ))
                }
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Distro, A::Error> {
                let options =
                    DistroOptions::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(Distro(options))
            }
        }

        deserializer.deserialize_any(DistroVisitor)
    }
}

impl JsonSchema for Distro {
    fn schema_name() -> Cow<'static, str> {
        "Distro".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let options = generator.subschema_for::<DistroOptions>();
        json_schema!({
            "description": "`true` to install, or distro options.",
            "oneOf": [{ "const": true }, options]
        })
    }
}

/// `true`: install it. Uninstalling (`false`) is not supported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Install;

impl<'de> Deserialize<'de> for Install {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if bool::deserialize(deserializer)? {
            Ok(Install)
        } else {
            Err(de::Error::custom(
                "`false` (uninstall) is not supported; remove the package instead",
            ))
        }
    }
}

impl JsonSchema for Install {
    fn schema_name() -> Cow<'static, str> {
        "Install".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "description": "`true` to install.", "const": true })
    }
}

/// A script: a file path or the script itself, alone or with the user to
/// run it as.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Script {
    /// A file path, or the script itself when it has more than one line
    /// (written as a YAML block, `|`).
    Text(String),
    Options(ScriptOptions),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptOptions {
    /// The script file, relative to the config file that lists it. Give
    /// this or `run`.
    pub path: Option<String>,
    /// The script itself. Give this or `path`.
    pub run: Option<String>,
    /// The Linux user to run it as, e.g. `root`. Default: the distro's
    /// `user`, or its default user.
    pub user: Option<String>,
}

/// Where a script's code comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptSource {
    /// A file, by its Windows path.
    File(String),
    /// The script itself, from the config.
    Inline(String),
}

impl Script {
    pub fn source(&self) -> Result<ScriptSource> {
        Ok(match self {
            Script::Text(text) if text.contains('\n') => ScriptSource::Inline(text.clone()),
            Script::Text(path) => ScriptSource::File(path.clone()),
            Script::Options(o) => match (&o.path, &o.run) {
                (Some(path), None) => ScriptSource::File(path.clone()),
                (None, Some(run)) => ScriptSource::Inline(run.clone()),
                _ => bail!("give either `path` or `run`"),
            },
        })
    }

    fn user(&self) -> Option<&str> {
        match self {
            Script::Text(_) => None,
            Script::Options(o) => o.user.as_deref(),
        }
    }
}

/// A `wsl.conf` value.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ConfValue {
    Bool(bool),
    Number(i64),
    Text(String),
}

impl fmt::Display for ConfValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfValue::Bool(b) => write!(f, "{b}"),
            ConfValue::Number(n) => write!(f, "{n}"),
            ConfValue::Text(s) => f.write_str(s),
        }
    }
}

/// What WSL resources share during one run.
#[derive(Default)]
pub struct State {
    /// `/etc/wsl.conf` per distro (lowercased name), once read.
    wsl_conf: HashMap<String, String>,
    /// Installed dpkg packages per distro, once read.
    apt: HashMap<String, HashSet<String>>,
    /// Distros where `apt-get update` already ran.
    apt_updated: HashSet<String>,
    /// Distros whose `wsl.conf` changed and that have not restarted since.
    needs_restart: HashSet<String>,
}

pub fn resources(wsl: &Wsl, out: &mut Vec<Box<dyn Resource>>) -> Result<()> {
    out.push(Box::new(WslInstalled));
    for (name, distro) in &wsl.distros {
        out.push(Box::new(DistroInstalled { name: name.clone() }));
        distro::resources(name, &distro.0, out).with_context(|| format!("wsl.distros.{name}"))?;
    }
    if let Some(name) = &wsl.default_distro {
        out.push(Box::new(DefaultDistro {
            name: name.clone(),
            listed: wsl.distros.keys().any(|d| d.eq_ignore_ascii_case(name)),
        }));
    }
    if let Some(config) = &wsl.config {
        wslconfig::resources(config, out);
    }
    Ok(())
}

/// Runs `wsl.exe` with UTF-8 output (it writes UTF-16 by default).
fn wsl(args: &[&str]) -> Result<Output> {
    Command::new("wsl.exe")
        .args(args)
        .env("WSL_UTF8", "1")
        .output()
        .context("could not run wsl.exe")
}

/// Runs `wsl.exe` and fails with its last line of output if it fails.
fn wsl_ok(args: &[&str]) -> Result<()> {
    check_output(&format!("wsl {}", args.join(" ")), wsl(args)?)?;
    Ok(())
}

/// Stdout of a finished command, or an error with its last line of output.
fn check_output(what: &str, output: Output) -> Result<String> {
    if !output.status.success() {
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let last = text
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        bail!("{what} failed ({}): {}", output.status, last.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The registry key of the distro named `name`.
fn distro_key(name: &str) -> Option<windows_registry::Key> {
    let lxss = windows_registry::CURRENT_USER.open(LXSS).ok()?;
    lxss.keys().ok()?.find_map(|guid| {
        let key = lxss.open(&guid).ok()?;
        let found = key.get_string("DistributionName").ok()?;
        found.eq_ignore_ascii_case(name).then_some(key)
    })
}

/// The installed distros (sorted) and the default one, from the `Lxss`
/// registry key, without starting WSL.
pub fn capture() -> (Vec<String>, Option<String>) {
    let Ok(lxss) = windows_registry::CURRENT_USER.open(LXSS) else {
        return (Vec::new(), None);
    };
    let mut distros: Vec<String> = lxss
        .keys()
        .into_iter()
        .flatten()
        .filter_map(|guid| lxss.open(&guid).ok()?.get_string("DistributionName").ok())
        // Docker Desktop's own distros come with Docker Desktop.
        .filter(|name| !name.starts_with("docker-desktop"))
        .collect();
    distros.sort();
    (distros, DefaultDistro::current())
}

fn is_registered(name: &str) -> bool {
    distro_key(name).is_some()
}

/// WSL itself. The `wsl.exe` that ships with Windows is only a stub that
/// offers to install WSL; `wsl --version` works once WSL is installed.
pub struct WslInstalled;

impl Resource for WslInstalled {
    fn label(&self) -> String {
        "wsl".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let installed = wsl(&["--version"]).is_ok_and(|o| o.status.success());
        Ok(if installed {
            Status::Ok
        } else {
            Status::Change {
                from: None,
                to: "install".into(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        wsl_ok(&["--install", "--no-distribution"])
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Note(
            "If Windows asks for a restart to finish installing WSL, restart and run `vindu apply` again.",
        )]
    }
}

pub struct DistroInstalled {
    pub name: String,
}

impl Resource for DistroInstalled {
    fn label(&self) -> String {
        format!("wsl distro {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(if is_registered(&self.name) {
            Status::Ok
        } else {
            Status::Change {
                from: None,
                to: "install".into(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        wsl_ok(&["--install", "--distribution", &self.name, "--no-launch"])?;
        if !is_registered(&self.name) {
            bail!(
                "{} was downloaded but is not set up yet; open it once from the Start menu",
                self.name
            );
        }
        Ok(())
    }
}

pub struct DefaultDistro {
    pub name: String,
    /// Whether the distro is in `wsl.distros`, so it may be installed by
    /// the time this is applied.
    pub listed: bool,
}

impl DefaultDistro {
    fn current() -> Option<String> {
        let lxss = windows_registry::CURRENT_USER.open(LXSS).ok()?;
        let guid = lxss.get_string("DefaultDistribution").ok()?;
        lxss.open(&guid).ok()?.get_string("DistributionName").ok()
    }
}

impl Resource for DefaultDistro {
    fn label(&self) -> String {
        "wsl default distro".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = Self::current();
        if current
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&self.name))
        {
            return Ok(Status::Ok);
        }
        if !self.listed && !is_registered(&self.name) {
            bail!(
                "{} is not installed; add it to wsl.distros to install it",
                self.name
            );
        }
        Ok(Status::Change {
            from: current,
            to: self.name.clone(),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        wsl_ok(&["--set-default", &self.name])
    }
}

#[cfg(test)]
mod tests {
    use super::wslconfig::{AutoMemoryReclaim, NetworkingMode, Size};
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_wsl() {
        let config = Config::parse(
            "wsl:
  defaultDistro: Ubuntu-24.04
  distros:
    Debian: true
    Ubuntu-24.04:
      user: me
      enableSystemd: true
      wslConf:
        automount: { options: metadata, mountFsTab: false }
      apt: { git: true, build-essential: true }
      docker: true
      git: { userName: Your Name, pullRebase: true, extraConfig: { core.autocrlf: input } }
      repos:
        ~/src/vindu: git@github.com:me/vindu.git
      scripts:
        10-dotfiles: wsl/dotfiles.sh
        20-rust: { path: wsl/rust.sh, user: root }
        30-shell: |
          set -eu
          echo hi
        40-root: { run: apt-get clean, user: root }
  config:
    memory: 8GB
    swap: 0
    processors: 4
    networkingMode: mirrored
    autoMemoryReclaim: dropCache
    enableDnsTunneling: true
",
        )
        .unwrap();
        let wsl = config.wsl.unwrap();
        assert_eq!(wsl.distros["Debian"], Distro::default());
        let ubuntu = &wsl.distros["Ubuntu-24.04"].0;
        assert_eq!(ubuntu.user.as_deref(), Some("me"));
        assert_eq!(
            ubuntu.wsl_conf["automount"]["mountFsTab"],
            ConfValue::Bool(false)
        );
        assert_eq!(ubuntu.apt.len(), 2);
        assert_eq!(ubuntu.docker, Some(true));
        let git = ubuntu.git.as_ref().unwrap();
        assert_eq!(git.user_name.as_deref(), Some("Your Name"));
        assert_eq!(git.extra_config.len(), 1);
        assert_eq!(ubuntu.repos["~/src/vindu"], "git@github.com:me/vindu.git");
        assert_eq!(
            ubuntu.scripts["10-dotfiles"].source().unwrap(),
            ScriptSource::File("wsl/dotfiles.sh".into())
        );
        assert_eq!(
            ubuntu.scripts["30-shell"].source().unwrap(),
            ScriptSource::Inline("set -eu\necho hi\n".into())
        );
        assert_eq!(
            ubuntu.scripts["40-root"].source().unwrap(),
            ScriptSource::Inline("apt-get clean".into())
        );
        assert_eq!(ubuntu.scripts["20-rust"].user(), Some("root"));
        let c = wsl.config.unwrap();
        assert_eq!(c.memory, Some(Size::Text("8GB".into())));
        assert_eq!(c.swap, Some(Size::Bytes(0)));
        assert_eq!(c.networking_mode, Some(NetworkingMode::Mirrored));
        assert_eq!(c.auto_memory_reclaim, Some(AutoMemoryReclaim::DropCache));
    }

    #[test]
    fn rejects_bad_wsl_config() {
        let bad = [
            "wsl:\n  distros:\n    Debian: false\n",
            "wsl:\n  distros:\n    Debian: { x: 1 }\n",
            "wsl:\n  distros:\n    Debian: { apt: { git: false } }\n",
            "wsl:\n  distros:\n    Debian: { scripts: { a: { path: x, usr: root } } }\n",
            "wsl:\n  distros:\n    Debian: { git: { enable: true } }\n",
        ];
        for text in bad {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn same_wsl_conf_key_twice_is_an_error() {
        let config = Config::parse(
            "wsl:\n  distros:\n    Debian:\n      enableSystemd: true\n      wslConf: { Boot: { systemd: false } }\n",
        )
        .unwrap();
        let err = resources(&config.wsl.unwrap(), &mut Vec::new())
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("set twice"), "{err:#}");
    }

    #[test]
    fn rejects_bad_dev_options() {
        let bad = [
            ("docker: false", "not supported"),
            (
                "{ docker: true, enableSystemd: false }",
                "enableSystemd: true",
            ),
            ("docker: true", "enableSystemd: true"),
            (
                "{ repos: { src/vindu: https://x/y.git } }",
                "must start with",
            ),
            (
                "{ scripts: { a: { user: root } } }",
                "either `path` or `run`",
            ),
            (
                "{ scripts: { a: { path: a.sh, run: ls } } }",
                "either `path` or `run`",
            ),
        ];
        for (options, message) in bad {
            let text = if options.starts_with('{') {
                format!("wsl:\n  distros:\n    Debian: {options}\n")
            } else {
                format!("wsl:\n  distros:\n    Debian: {{ {options} }}\n")
            };
            let config = Config::parse(&text).unwrap();
            let err = resources(&config.wsl.unwrap(), &mut Vec::new())
                .err()
                .unwrap();
            assert!(format!("{err:#}").contains(message), "{err:#}");
        }
    }

    #[test]
    fn dev_options_become_resources() {
        let config = Config::parse(
            "wsl:\n  distros:\n    Debian:\n      enableSystemd: true\n      docker: true\n      git: { userEmail: a@b.c }\n      repos: { ~/x: https://x/x.git }\n",
        )
        .unwrap();
        let mut out = Vec::new();
        resources(&config.wsl.unwrap(), &mut out).unwrap();
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels[3..],
            [
                "wsl distro Debian docker",
                "wsl distro Debian docker group",
                "wsl distro Debian git.userEmail",
                "wsl distro Debian repo ~/x",
            ]
        );
    }
}
