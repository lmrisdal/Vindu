//! winget packages, driven through the winget command line.

use std::collections::HashSet;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::resource::{Context, Resource, Status, Tracked};

/// The set of installed package ids that winget can match to a source.
pub struct Inventory {
    installed: HashSet<String>,
    /// Every package as winget exported it: source name and id.
    pub packages: Vec<(String, String)>,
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
    source_details: Option<SourceDetails>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SourceDetails {
    name: String,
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
        let packages: Vec<(String, String)> = export
            .sources
            .into_iter()
            .flat_map(|s| {
                let source = s.source_details.map(|d| d.name).unwrap_or_default();
                s.packages
                    .into_iter()
                    .map(move |p| (source.clone(), p.package_identifier))
            })
            .collect();
        let installed = packages
            .iter()
            .map(|(_, id)| id.to_ascii_lowercase())
            .collect();
        Ok(Self {
            installed,
            packages,
        })
    }

    pub fn contains(&self, id: &str) -> bool {
        self.installed.contains(&id.to_ascii_lowercase())
    }
}

/// Where winget installs a package from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Winget,
    Msstore,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Winget => "winget",
            Source::Msstore => "msstore",
        }
    }
}

/// A package installed (or uninstalled) with winget.
pub struct Package {
    pub id: String,
    pub source: Source,
    /// `false` to make sure the package is not installed.
    pub install: bool,
    /// Uninstalled because it left the config.
    pub dropped: bool,
}

impl Package {
    /// Its key in the state file, e.g. `winget:Git.Git`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.source.name(), self.id)
    }
}

impl Resource for Package {
    fn label(&self) -> String {
        format!("package {}:{}", self.source.name(), self.id)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        let installed = ctx.winget()?.contains(&self.id);
        Ok(match (installed, self.install) {
            (false, true) => Status::Change {
                from: None,
                to: "install".into(),
            },
            (true, false) => Status::Remove {
                what: super::uninstall(self.dropped),
            },
            _ => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let verb = if self.install { "install" } else { "uninstall" };
        let mut cmd = Command::new("winget");
        cmd.args([verb, "--id", &self.id, "--exact", "--silent"])
            .args(["--source", self.source.name()]);
        if self.install {
            cmd.arg("--accept-package-agreements");
        }
        cmd.args(["--accept-source-agreements", "--disable-interactivity"]);
        let output = cmd.output().context("could not run winget")?;
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let last = stdout
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            bail!("winget {verb} failed ({}): {}", output.status, last.trim());
        }
        Ok(())
    }

    fn tracked(&self) -> Option<Tracked> {
        let key = self.key();
        Some(if self.install {
            Tracked::Installs(key)
        } else if self.dropped {
            Tracked::Dropped(key)
        } else {
            Tracked::Removes(key)
        })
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
        assert_eq!(
            inv.packages,
            [
                ("winget".to_string(), "Git.Git".to_string()),
                ("msstore".to_string(), "9PFXXSHC64H3".to_string())
            ]
        );
    }
}
