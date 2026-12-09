//! winget packages, driven through the winget command line.

use std::collections::HashSet;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::resource::{Context, Resource, Status};

/// The set of installed package ids that winget can match to a source.
pub struct Inventory {
    installed: HashSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Export {
    #[serde(default)]
    sources: Vec<ExportSource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ExportSource {
    #[serde(default)]
    packages: Vec<ExportPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ExportPackage {
    package_identifier: String,
}

impl Inventory {
    /// One `winget export` call lists everything, instead of one call per package.
    pub fn load() -> Result<Self> {
        let file = std::env::temp_dir().join(format!("vindu-winget-{}.json", std::process::id()));
        let output = Command::new("winget")
            .arg("export")
            .arg("--output")
            .arg(&file)
            .args(["--accept-source-agreements", "--disable-interactivity"])
            .output()
            .context("could not run winget (is App Installer installed?)")?;
        let text = std::fs::read_to_string(&file);
        let _ = std::fs::remove_file(&file);
        let text = match text {
            Ok(text) => text,
            Err(_) => bail!(
                "winget export failed: {}",
                String::from_utf8_lossy(&output.stdout).trim()
            ),
        };
        Self::parse(&text)
    }

    fn parse(json: &str) -> Result<Self> {
        let export: Export =
            serde_json::from_str(json).context("unexpected winget export format")?;
        let installed = export
            .sources
            .into_iter()
            .flat_map(|s| s.packages)
            .map(|p| p.package_identifier.to_ascii_lowercase())
            .collect();
        Ok(Self { installed })
    }

    pub fn contains(&self, id: &str) -> bool {
        self.installed.contains(&id.to_ascii_lowercase())
    }
}

pub struct WingetPackage {
    pub id: String,
    pub source: Option<String>,
}

impl Resource for WingetPackage {
    fn label(&self) -> String {
        format!("package {}", self.id)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        Ok(if ctx.inventory()?.contains(&self.id) {
            Status::Ok
        } else {
            Status::Change {
                from: None,
                to: "installed".into(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let mut cmd = Command::new("winget");
        cmd.args(["install", "--id", &self.id, "--exact", "--silent"]);
        if let Some(source) = &self.source {
            cmd.args(["--source", source]);
        }
        cmd.args([
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ]);
        let output = cmd.output().context("could not run winget")?;
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let last = stdout
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            bail!("winget install failed ({}): {}", output.status, last.trim());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export() {
        let inv = Inventory::parse(
            r#"{"Sources":[
                {"Packages":[{"PackageIdentifier":"Git.Git"}],"SourceDetails":{"Name":"winget"}},
                {"Packages":[{"PackageIdentifier":"9PFXXSHC64H3"}],"SourceDetails":{"Name":"msstore"}}
            ]}"#,
        )
        .unwrap();
        assert!(inv.contains("git.git"));
        assert!(inv.contains("9PFXXSHC64H3"));
        assert!(!inv.contains("Discord.Discord"));
    }
}
