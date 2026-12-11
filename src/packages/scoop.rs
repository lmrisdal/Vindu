//! scoop buckets and apps, for the current user.
//!
//! What is installed is read from scoop's folder (`%SCOOP%`, by default
//! `%USERPROFILE%\scoop`): an app is installed when `apps\<name>\current`
//! exists, a bucket is added when `buckets\<name>` exists. Changes go
//! through scoop itself. scoop doesn't always fail with an error code, so
//! each change is checked against the folder afterwards.
//!
//! scoop itself is the app `scoop` (`apps\scoop\current`). Installing it
//! runs the official installer from get.scoop.sh; uninstalling it runs
//! scoop's own uninstaller, which removes every app installed with scoop.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context as _, Result, bail};

use super::Bucket;
use crate::resource::{Context, Resource, Status, Tracked};

/// scoop's folder for the current user.
fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("SCOOP").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("USERPROFILE").context("USERPROFILE is not set")?;
    Ok(PathBuf::from(home).join("scoop"))
}

/// The script behind the `scoop` command, if scoop is installed.
fn script() -> Result<Option<PathBuf>> {
    let script = root()?.join(r"apps\scoop\current\bin\scoop.ps1");
    Ok(script.is_file().then_some(script))
}

fn require_scoop() -> Result<PathBuf> {
    script()?.context("scoop is not installed (see https://scoop.sh)")
}

/// Runs a PowerShell command and returns its output; fails if it fails.
/// `bypass` runs it with the execution policy bypassed, for running scoop's
/// script files.
fn powershell(command: &str, bypass: bool) -> Result<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive"]);
    if bypass {
        cmd.args(["-ExecutionPolicy", "Bypass"]);
    }
    let output = cmd
        .arg("-Command")
        .arg(command)
        .output()
        .context("could not run PowerShell")?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        bail!("{}", last_line(&text));
    }
    Ok(text)
}

/// Execution policies under which scoop's installer (and its commands) run.
const ALLOWED_POLICY: &str = "'Unrestricted','RemoteSigned','Bypass'";

/// Whether PowerShell's execution policy already lets scoop run.
fn policy_allows_scripts() -> Result<bool> {
    let command = format!("(Get-ExecutionPolicy).ToString() -in {ALLOWED_POLICY}");
    Ok(powershell(&command, false)?.trim() == "True")
}

/// Installs scoop with the official installer, first setting the execution
/// policy to RemoteSigned for the current user if it doesn't allow scripts
/// (as scoop's own instructions do).
fn install_scoop() -> Result<String> {
    // The installer refuses to run elevated unless told to.
    let admin = if crate::elevate::is_elevated() {
        " -RunAsAdmin"
    } else {
        ""
    };
    let command = format!(
        "$ErrorActionPreference = 'Stop'; \
         if ((Get-ExecutionPolicy).ToString() -notin {ALLOWED_POLICY}) {{ \
             Set-ExecutionPolicy RemoteSigned -Scope CurrentUser -Force }}; \
         Invoke-Expression \"& {{$(Invoke-RestMethod -Uri https://get.scoop.sh)}}{admin}\""
    );
    powershell(&command, false)
}

/// Runs scoop's uninstaller, answering yes to its "Are you sure?".
fn uninstall_scoop() -> Result<String> {
    let script = root()?.join(r"apps\scoop\current\bin\uninstall.ps1");
    let script = script.display().to_string().replace('\'', "''");
    // A function named Read-Host takes precedence over the cmdlet.
    let command = format!("function Read-Host {{ 'y' }}; & '{script}' $false $false");
    powershell(&command, true)
}

/// Runs `scoop <args>` and returns its output, for error messages.
fn run(args: &[&str]) -> Result<String> {
    let script = require_scoop()?;
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .arg("-File")
        .arg(&script)
        .args(args)
        .output()
        .context("could not run scoop")?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        bail!("scoop {} failed: {}", args[0], last_line(&text));
    }
    Ok(text)
}

fn last_line(text: &str) -> &str {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no output")
}

/// `extras/vlc` -> `vlc`; a manifest URL `https://.../vlc.json` -> `vlc`.
fn app_name(key: &str) -> &str {
    let name = key.rsplit_once('/').map_or(key, |(_, name)| name);
    if key.contains("://") {
        let name = name.split(['?', '#']).next().unwrap_or(name);
        return name.strip_suffix(".json").unwrap_or(name);
    }
    name
}

/// The folder of an installed app's current version, for `name` or
/// `bucket/name`.
pub fn app_dir(name: &str) -> Result<PathBuf> {
    Ok(root()?.join("apps").join(app_name(name)).join("current"))
}

fn is_installed(name: &str) -> Result<bool> {
    Ok(root()?.join("apps").join(name).join("current").exists())
}

fn has_bucket(name: &str) -> Result<bool> {
    Ok(root()?.join("buckets").join(name).is_dir())
}

/// What scoop has installed, as a `packages.scoop` section, or `None` if
/// scoop isn't installed. Apps from a bucket other than `main` are named
/// `bucket/name`; the `main` bucket, which scoop adds itself, is left out.
pub fn capture() -> Result<Option<super::Scoop>> {
    if script()?.is_none() {
        return Ok(None);
    }
    let root = root()?;
    let known: serde_json::Map<String, serde_json::Value> =
        std::fs::read_to_string(root.join(r"apps\scoop\current\buckets.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
    let mut scoop = super::Scoop {
        enable: true,
        ..Default::default()
    };
    for name in dir_names(&root.join("buckets")) {
        if name == "main" {
            continue;
        }
        let bucket = if known.contains_key(&name) {
            Bucket::Known(true)
        } else {
            match origin_url(&root.join("buckets").join(&name)) {
                Some(url) => Bucket::Url(url),
                None => continue,
            }
        };
        scoop.buckets.insert(name, bucket);
    }
    for name in dir_names(&root.join("apps")) {
        let current = root.join("apps").join(&name).join("current");
        if name == "scoop" || !current.exists() {
            continue;
        }
        // Newer scoop writes `scoop-install.json`, older `install.json`.
        let info = ["scoop-install.json", "install.json"]
            .iter()
            .find_map(|file| std::fs::read_to_string(current.join(file)).ok())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or_default();
        let key = match (info["bucket"].as_str(), info["url"].as_str()) {
            (Some(bucket), _) if bucket != "main" => format!("{bucket}/{name}"),
            // Installed from a manifest URL rather than a bucket.
            (None, Some(url)) if url.contains("://") => url.to_string(),
            _ => name,
        };
        scoop.apps.insert(key, true);
    }
    Ok(Some(scoop))
}

/// The names of the folders in `dir`, sorted.
fn dir_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The `origin` remote of a git checkout, from its `.git/config`.
fn origin_url(repo: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(repo.join(r".git\config")).ok()?;
    let mut in_origin = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == r#"[remote "origin"]"#;
        } else if in_origin
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "url"
        {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// A scoop app, as `name` or `bucket/name`.
pub struct App {
    pub name: String,
    /// `false` to make sure the app is not installed.
    pub install: bool,
    /// Uninstalled because it left the config.
    pub dropped: bool,
}

impl App {
    /// Whether this is scoop itself.
    fn is_scoop(&self) -> bool {
        app_name(&self.name).eq_ignore_ascii_case("scoop")
    }
}

/// An app's key in the state file, e.g. `scoop:vlc` for `extras/vlc`.
pub fn key(name: &str) -> String {
    format!("scoop:{}", app_name(name))
}

impl Resource for App {
    fn label(&self) -> String {
        format!("package scoop:{}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let installed = is_installed(app_name(&self.name))?;
        Ok(match (installed, self.install) {
            (false, true) if self.is_scoop() && !policy_allows_scripts()? => Status::Change {
                from: None,
                to: "install, and set the PowerShell execution policy to RemoteSigned \
                     for the current user"
                    .into(),
            },
            (false, true) => Status::Change {
                from: None,
                to: "install".into(),
            },
            (true, false) if self.is_scoop() => Status::Remove {
                what: super::uninstall(self.dropped).replacen(
                    "uninstall",
                    "uninstall scoop and every app installed with it",
                    1,
                ),
            },
            (true, false) => Status::Remove {
                what: super::uninstall(self.dropped),
            },
            _ => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let name = app_name(&self.name);
        let output = match (self.is_scoop(), self.install) {
            (true, true) => install_scoop()?,
            (true, false) => uninstall_scoop()?,
            (false, true) => run(&["install", &self.name])?,
            (false, false) => run(&["uninstall", name])?,
        };
        if is_installed(name)? != self.install {
            let verb = if self.install { "install" } else { "uninstall" };
            bail!("scoop {verb} failed: {}", last_line(&output));
        }
        Ok(())
    }

    fn tracked(&self) -> Option<Tracked> {
        let key = key(&self.name);
        Some(if self.install {
            Tracked::Installs(key)
        } else if self.dropped {
            Tracked::Dropped(key)
        } else {
            Tracked::Removes(key)
        })
    }
}

/// A scoop bucket.
pub struct BucketResource {
    pub name: String,
    pub bucket: Bucket,
}

impl BucketResource {
    fn add(&self) -> bool {
        self.bucket != Bucket::Known(false)
    }
}

impl Resource for BucketResource {
    fn label(&self) -> String {
        format!("scoop bucket {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let added = has_bucket(&self.name)?;
        Ok(match (added, self.add()) {
            (false, true) => Status::Change {
                from: None,
                to: "add".into(),
            },
            (true, false) => Status::Change {
                from: Some("added".into()),
                to: "remove".into(),
            },
            _ => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let output = match &self.bucket {
            Bucket::Known(true) => run(&["bucket", "add", &self.name])?,
            Bucket::Url(url) => run(&["bucket", "add", &self.name, url])?,
            Bucket::Known(false) => run(&["bucket", "rm", &self.name])?,
        };
        if has_bucket(&self.name)? != self.add() {
            bail!("scoop bucket failed: {}", last_line(&output));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_names_drop_the_bucket() {
        assert_eq!(app_name("extras/vlc"), "vlc");
        assert_eq!(app_name("ripgrep"), "ripgrep");
        assert_eq!(
            app_name("https://github.com/lmrisdal/vindu/releases/download/dev/vindu.json"),
            "vindu"
        );
        assert_eq!(app_name("https://example.com/foo.json?x=1"), "foo");
    }

    #[test]
    fn last_line_skips_blank_lines() {
        assert_eq!(last_line("a\n  b  \n\n"), "b");
        assert_eq!(last_line(""), "no output");
    }
}
