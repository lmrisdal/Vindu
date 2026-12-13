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
    /// Extra arguments for `winget install`.
    pub args: Vec<String>,
}

impl Package {
    /// Its key in the state file, e.g. `winget:Git.Git`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.source.name(), self.id)
    }

    /// Whether `winget list` finds the package. `winget export` leaves out
    /// packages it can't tie to a source, such as some Store apps, while
    /// `winget list` still matches them; asked only for packages the export
    /// doesn't have.
    fn listed(&self) -> Result<bool> {
        let output = Command::new("winget")
            .args(["list", "--id", &self.id, "--exact", "--source"])
            .arg(self.source.name())
            .args(["--accept-source-agreements", "--disable-interactivity"])
            .output()
            .context("could not run winget")?;
        Ok(output.status.success())
    }

    /// The arguments for winget: the defaults, minus any that the extra
    /// `args` (install only) give themselves, then the extra `args`.
    fn command_args(&self) -> Vec<String> {
        let extra: &[String] = if self.install { &self.args } else { &[] };
        let given = |names: &[&str]| {
            extra
                .iter()
                .any(|a| names.iter().any(|n| a.eq_ignore_ascii_case(n)))
        };
        let verb = if self.install { "install" } else { "uninstall" };
        let mut out: Vec<String> = vec![verb.into(), "--id".into(), self.id.clone()];
        let defaults: [(&[&str], &[&str]); 6] = [
            (&["--exact", "-e"], &["--exact"]),
            (&["--silent", "-h", "--interactive", "-i"], &["--silent"]),
            (&["--source", "-s"], &["--source", self.source.name()]),
            (
                &["--accept-package-agreements"],
                if self.install {
                    &["--accept-package-agreements"]
                } else {
                    &[]
                },
            ),
            (
                &["--accept-source-agreements"],
                &["--accept-source-agreements"],
            ),
            (&["--disable-interactivity"], &["--disable-interactivity"]),
        ];
        for (names, args) in defaults {
            if !given(names) {
                out.extend(args.iter().map(|a| a.to_string()));
            }
        }
        out.extend(extra.iter().cloned());
        out
    }
}

impl Resource for Package {
    fn label(&self) -> String {
        format!("package {}:{}", self.source.name(), self.id)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        let installed = ctx.winget()?.contains(&self.id) || self.listed()?;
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
        let output = Command::new("winget")
            .args(self.command_args())
            .output()
            .context("could not run winget")?;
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

    fn package(install: bool, args: &[&str]) -> Package {
        Package {
            id: "Blizzard.BattleNet".into(),
            source: Source::Winget,
            install,
            dropped: false,
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn extra_args_replace_the_defaults_they_give() {
        assert_eq!(
            package(true, &[]).command_args().join(" "),
            "install --id Blizzard.BattleNet --exact --silent --source winget \
             --accept-package-agreements --accept-source-agreements --disable-interactivity"
        );
        assert_eq!(
            package(true, &["--interactive", "--location", "D:\\Games"])
                .command_args()
                .join(" "),
            "install --id Blizzard.BattleNet --exact --source winget \
             --accept-package-agreements --accept-source-agreements --disable-interactivity \
             --interactive --location D:\\Games"
        );
        // Uninstalling ignores them.
        assert_eq!(
            package(false, &["--location", "D:\\Games"])
                .command_args()
                .join(" "),
            "uninstall --id Blizzard.BattleNet --exact --silent --source winget \
             --accept-source-agreements --disable-interactivity"
        );
    }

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
