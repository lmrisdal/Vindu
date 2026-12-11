//! `programs.edge`: Microsoft Edge, which comes with Windows.
//!
//! Edge's own uninstaller refuses a system-level removal while it thinks the
//! legacy Edge app is missing, so removing it first creates an empty
//! `MicrosoftEdge.exe` where legacy Edge lived (the trick winutil uses),
//! then runs the uninstaller. Installing it again goes through winget.
//!
//! Outside the regions where Edge may be uninstalled, the uninstaller also
//! refuses (exit code 532) unless it was started by the Settings app, which
//! it finds as `ImmersiveControlPanel\SystemSettings.exe` under the `windir`
//! environment variable. So it is started through a copy of `cmd.exe` named
//! `SystemSettings.exe` in a temporary folder laid out the same way, with
//! `windir` pointing there.

use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::packages::{Spec, Wanted};
use crate::resource::{Context, Resource, Status, Tracked};

const PACKAGE: &str = "Microsoft.Edge";

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Edge {
    /// `true` installs Edge (with winget) if it is missing. `false` removes
    /// it with its own uninstaller, including its browsing data. Needs
    /// admin to remove.
    pub enable: bool,
}

pub fn resources(edge: &Edge, packages: &mut Vec<Wanted>) {
    packages.push(Wanted {
        spec: Spec::Winget(PACKAGE.into()),
        install: edge.enable,
        from: "programs.edge".into(),
        uninstaller: Some(|| Box::new(RemoveEdge)),
    });
}

/// `Program Files (x86)\Microsoft\Edge\Application`.
fn app_dir() -> Result<PathBuf> {
    let dir = std::env::var_os("ProgramFiles(x86)").context("ProgramFiles(x86) is not set")?;
    Ok(PathBuf::from(dir).join(r"Microsoft\Edge\Application"))
}

/// The newest `<version>\Installer\setup.exe` under `dir`.
fn installer(dir: &std::path::Path) -> Option<PathBuf> {
    let version = |name: &str| -> Option<Vec<u32>> {
        name.split('.').map(|part| part.parse().ok()).collect()
    };
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let setup = entry.path().join(r"Installer\setup.exe");
            Some((version(&name)?, setup)).filter(|(_, setup)| setup.is_file())
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, setup)| setup)
}

/// Runs Edge's uninstaller from a stand-in for the Settings app, so it
/// allows the removal in every region.
fn uninstall(setup: &Path) -> Result<std::process::ExitStatus> {
    let windows = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
    let fake = std::env::temp_dir().join(format!("vindu-edge-{}", std::process::id()));
    let panel = fake.join("ImmersiveControlPanel");
    std::fs::create_dir_all(&panel)
        .with_context(|| format!("could not create {}", panel.display()))?;
    let settings = panel.join("SystemSettings.exe");
    let result = std::fs::copy(PathBuf::from(windows).join(r"System32\cmd.exe"), &settings)
        .with_context(|| format!("could not create {}", settings.display()))
        .and_then(|_| {
            // cmd keeps everything after `/c` as one command line, so the
            // quotes are written as they are rather than escaped.
            Command::new(&settings)
                .raw_arg(format!(
                    "/c \"\"{}\" --uninstall --system-level --force-uninstall --delete-profile\"",
                    setup.display()
                ))
                .env("windir", &fake)
                .status()
                .with_context(|| format!("could not run {}", setup.display()))
        });
    let _ = std::fs::remove_dir_all(&fake);
    result
}

/// Removes Edge, which `winget uninstall` can't.
struct RemoveEdge;

impl Resource for RemoveEdge {
    fn label(&self) -> String {
        "programs.edge".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(if app_dir()?.join("msedge.exe").is_file() {
            Status::Remove {
                what: "uninstall".into(),
            }
        } else {
            Status::Ok
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let dir = app_dir()?;
        let setup =
            installer(&dir).with_context(|| format!("no Edge uninstaller in {}", dir.display()))?;

        let windows = std::env::var_os("SystemRoot").context("SystemRoot is not set")?;
        let legacy =
            PathBuf::from(windows).join(r"SystemApps\Microsoft.MicrosoftEdge_8wekyb3d8bbwe");
        std::fs::create_dir_all(&legacy)
            .with_context(|| format!("could not create {}", legacy.display()))?;
        let stub = legacy.join("MicrosoftEdge.exe");
        if !stub.exists() {
            std::fs::write(&stub, b"")
                .with_context(|| format!("could not create {}", stub.display()))?;
        }

        let status = uninstall(&setup)?;
        // The uninstaller exits with 19 on success; check the result instead.
        if dir.join("msedge.exe").is_file() {
            bail!("the Edge uninstaller did not remove Edge ({status})");
        }
        Ok(())
    }

    fn shows_output(&self) -> bool {
        true
    }

    fn needs_admin(&self) -> bool {
        true
    }

    fn tracked(&self) -> Option<Tracked> {
        Some(Tracked::Removes(format!("winget:{PACKAGE}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_newest_installer() {
        let dir = std::env::temp_dir().join(format!("vindu-edge-test-{}", std::process::id()));
        for version in ["9.0.1.2", "141.0.3537.99", "141.0.3537.100", "setup"] {
            let installer = dir.join(version).join("Installer");
            std::fs::create_dir_all(&installer).unwrap();
            std::fs::write(installer.join("setup.exe"), b"").unwrap();
        }
        // A newer version without an installer doesn't count.
        std::fs::create_dir_all(dir.join("200.0.0.0")).unwrap();
        let found = installer(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            found.unwrap(),
            dir.join(r"141.0.3537.100\Installer\setup.exe")
        );
    }

    #[test]
    fn disabling_removes_with_the_edge_uninstaller() {
        let mut packages = Vec::new();
        resources(&Edge { enable: false }, &mut packages);
        let mut out = Vec::new();
        let config = crate::packages::Packages::default();
        let installed = Default::default();
        crate::packages::resources(&config, packages, &installed, &mut out).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].label(), "programs.edge");
    }
}
