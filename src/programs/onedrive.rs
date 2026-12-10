//! `programs.onedrive`: Microsoft OneDrive, which comes with Windows.
//!
//! Removing it runs OneDrive's own uninstaller, the one in its Apps entry.
//! That leaves the OneDrive folder and the files in it alone. Installing it
//! again goes through winget.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::packages::{Spec, Wanted};
use crate::resource::{Context, Resource, Status, Tracked};

const PACKAGE: &str = "Microsoft.OneDrive";
const UNINSTALL_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OneDriveSetup.exe";

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OneDrive {
    /// `true` installs OneDrive (with winget) if it is missing. `false`
    /// removes it with its own uninstaller; the OneDrive folder and its
    /// files stay. Needs admin to remove a copy installed for all users.
    pub enable: bool,
}

pub fn resources(onedrive: &OneDrive, packages: &mut Vec<Wanted>) {
    packages.push(Wanted {
        spec: Spec::Winget(PACKAGE.into()),
        install: onedrive.enable,
        from: "programs.onedrive".into(),
        uninstaller: Some(|| Box::new(RemoveOnedrive)),
    });
}

/// The uninstall command from OneDrive's Apps entry, per user first, then
/// for all users (`true`).
fn uninstall_command() -> Option<(String, bool)> {
    let read = |hive: &windows_registry::Key| {
        hive.open(UNINSTALL_KEY)
            .ok()?
            .get_string("UninstallString")
            .ok()
            .filter(|s| !s.trim().is_empty())
    };
    read(windows_registry::CURRENT_USER)
        .map(|c| (c, false))
        .or_else(|| read(windows_registry::LOCAL_MACHINE).map(|c| (c, true)))
}

/// `OneDrive.exe` where it is installed per user or for all users.
fn installed_exe() -> bool {
    let candidates = [
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\OneDrive")),
        std::env::var_os("ProgramFiles").map(|d| PathBuf::from(d).join("Microsoft OneDrive")),
    ];
    candidates
        .into_iter()
        .flatten()
        .any(|dir| dir.join("OneDrive.exe").is_file())
}

/// Splits `"C:\path\OneDriveSetup.exe"  /uninstall` into program and
/// arguments.
fn split_command(command: &str) -> Option<(String, Vec<String>)> {
    let command = command.trim();
    let (program, rest) = match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => command.split_once(' ').unwrap_or((command, "")),
    };
    if program.is_empty() {
        return None;
    }
    let args = rest.split_whitespace().map(String::from).collect();
    Some((program.to_string(), args))
}

/// Removes OneDrive with its own uninstaller.
struct RemoveOnedrive;

impl Resource for RemoveOnedrive {
    fn label(&self) -> String {
        "programs.onedrive".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(if uninstall_command().is_some() || installed_exe() {
            Status::Remove {
                what: "uninstall".into(),
            }
        } else {
            Status::Ok
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (program, args) = match uninstall_command() {
            Some((command, _)) => split_command(&command)
                .with_context(|| format!("unexpected OneDrive uninstall command: {command}"))?,
            // No Apps entry: the setup that comes with Windows.
            None => {
                let windows = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
                let setup = PathBuf::from(windows).join(r"System32\OneDriveSetup.exe");
                (setup.display().to_string(), vec!["/uninstall".into()])
            }
        };
        let status = Command::new(&program)
            .args(&args)
            .status()
            .with_context(|| format!("could not run {program}"))?;
        if uninstall_command().is_some() || installed_exe() {
            bail!("the OneDrive uninstaller did not remove OneDrive ({status})");
        }
        Ok(())
    }

    fn shows_output(&self) -> bool {
        true
    }

    fn needs_admin(&self) -> bool {
        uninstall_command().is_some_and(|(_, all_users)| all_users)
    }

    fn tracked(&self) -> Option<Tracked> {
        Some(Tracked::Removes(format!("winget:{PACKAGE}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_uninstall_commands() {
        let (program, args) = split_command(
            r#""C:\Users\me\AppData\Local\Microsoft\OneDrive\25.1\OneDriveSetup.exe"  /uninstall "#,
        )
        .unwrap();
        assert_eq!(
            program,
            r"C:\Users\me\AppData\Local\Microsoft\OneDrive\25.1\OneDriveSetup.exe"
        );
        assert_eq!(args, ["/uninstall"]);
        let (program, args) =
            split_command(r"C:\OneDrive\OneDriveSetup.exe /uninstall /allusers").unwrap();
        assert_eq!(program, r"C:\OneDrive\OneDriveSetup.exe");
        assert_eq!(args, ["/uninstall", "/allusers"]);
        assert!(split_command(r#""unterminated"#).is_none());
        assert!(split_command("").is_none());
    }
}
