//! `programs.git`: Git, and its global settings in `~/.gitconfig`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Package, gitconfig};
use crate::packages::{Spec, Wanted};
use crate::resource::{Context, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Git {
    /// `true` installs Git and manages the settings below. `false`
    /// uninstalls it and leaves `~/.gitconfig` alone.
    pub enable: bool,
    /// The package to install Git from, e.g. `scoop:git`, or `none` to only
    /// manage its settings. Default: `winget:Git.Git`. Switching uninstalls
    /// the copy vindu installed from the old package.
    pub package: Option<Package>,
    /// `user.name`: the name on your commits.
    pub user_name: Option<String>,
    /// `user.email`: the email address on your commits.
    pub user_email: Option<String>,
    /// `init.defaultBranch`: the branch name `git init` starts with.
    pub default_branch: Option<String>,
    /// `core.editor`: the editor for commit messages, e.g. `code --wait`.
    pub editor: Option<String>,
    /// `pull.rebase`: rebase instead of merge on `git pull`.
    pub pull_rebase: Option<bool>,
    /// Any other global setting, keyed by its full name as `git config`
    /// takes it, e.g. `core.longpaths` or
    /// `url.git@github.com:.insteadOf`.
    #[serde(default)]
    pub extra_config: BTreeMap<String, ConfigValue>,
}

/// A git config value: text, a number or a boolean.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ConfigValue {
    Bool(bool),
    Number(i64),
    Text(String),
}

impl fmt::Display for ConfigValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigValue::Bool(b) => write!(f, "{b}"),
            ConfigValue::Number(n) => write!(f, "{n}"),
            ConfigValue::Text(s) => f.write_str(s),
        }
    }
}

pub fn resources(
    git: &Git,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let default = Spec::Winget("Git.Git".into());
    super::wanted("git", default, git.enable, &git.package, packages);
    if !git.enable {
        return Ok(());
    }
    let settings = GitSettings {
        user_name: git.user_name.clone(),
        user_email: git.user_email.clone(),
        default_branch: git.default_branch.clone(),
        editor: git.editor.clone(),
        pull_rebase: git.pull_rebase,
        extra_config: git.extra_config.clone(),
    };
    settings.resources("programs.git", &GitFile::Windows, out)
}

/// Global git settings without a package, for `~/.gitconfig` inside a WSL
/// distro.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitSettings {
    /// `user.name`: the name on your commits.
    pub user_name: Option<String>,
    /// `user.email`: the email address on your commits.
    pub user_email: Option<String>,
    /// `init.defaultBranch`: the branch name `git init` starts with.
    pub default_branch: Option<String>,
    /// `core.editor`: the editor for commit messages, e.g. `code --wait`.
    pub editor: Option<String>,
    /// `pull.rebase`: rebase instead of merge on `git pull`.
    pub pull_rebase: Option<bool>,
    /// Any other global setting, keyed by its full name as `git config`
    /// takes it, e.g. `url.git@github.com:.insteadOf`.
    #[serde(default)]
    pub extra_config: BTreeMap<String, ConfigValue>,
}

/// Which global git config file the settings go in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitFile {
    /// `~/.gitconfig` on Windows.
    Windows,
    /// `~/.gitconfig` of `user` (default: the default user) in a WSL distro.
    Distro {
        distro: String,
        user: Option<String>,
    },
}

impl GitSettings {
    /// One resource per setting, labelled `<prefix>.<option>`.
    pub fn resources(
        &self,
        prefix: &str,
        file: &GitFile,
        out: &mut Vec<Box<dyn Resource>>,
    ) -> Result<()> {
        let text = |v: &Option<String>| v.clone().map(ConfigValue::Text);
        let options = [
            ("userName", "user.name", text(&self.user_name)),
            ("userEmail", "user.email", text(&self.user_email)),
            (
                "defaultBranch",
                "init.defaultBranch",
                text(&self.default_branch),
            ),
            ("editor", "core.editor", text(&self.editor)),
            (
                "pullRebase",
                "pull.rebase",
                self.pull_rebase.map(ConfigValue::Bool),
            ),
        ];
        for (option, name, value) in options {
            if let Some(value) = value {
                out.push(Box::new(GitConfigValue::new(
                    format!("{prefix}.{option}"),
                    file.clone(),
                    name,
                    value,
                )?));
            }
        }
        for (name, value) in &self.extra_config {
            let resource = GitConfigValue::new(
                format!("{prefix}.extraConfig[\"{name}\"]"),
                file.clone(),
                name,
                value.clone(),
            )
            .with_context(|| format!("in {prefix}.extraConfig"))?;
            out.push(Box::new(resource));
        }
        Ok(())
    }
}

/// The global git config file, where `git config --global` writes.
fn path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))
        .context("neither HOME nor USERPROFILE is set")?;
    Ok(PathBuf::from(home).join(".gitconfig"))
}

/// Splits `section.key` or `section.subsection.key`; the subsection may
/// contain dots.
fn split_name(name: &str) -> Result<(&str, Option<&str>, &str)> {
    let (section, rest) = name.split_once('.').unzip();
    let Some((section, rest)) = section.zip(rest) else {
        bail!("{name}: expected a name like core.longpaths");
    };
    let (sub, key) = match rest.rsplit_once('.') {
        Some((sub, key)) => (Some(sub), key),
        None => (None, rest),
    };
    if section.is_empty() || key.is_empty() {
        bail!("{name}: expected a name like core.longpaths");
    }
    Ok((section, sub, key))
}

/// Git reads `yes`, `on`, `1` and `true` (and their opposites) as booleans.
fn parse_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" | "" => Some(false),
        _ => None,
    }
}

/// One value in the global git config.
struct GitConfigValue {
    label: String,
    file: GitFile,
    section: String,
    subsection: Option<String>,
    key: String,
    value: ConfigValue,
}

impl GitConfigValue {
    fn new(label: String, file: GitFile, name: &str, value: ConfigValue) -> Result<Self> {
        let (section, subsection, key) = split_name(name)?;
        Ok(Self {
            label,
            file,
            section: section.into(),
            subsection: subsection.map(Into::into),
            key: key.into(),
            value,
        })
    }

    fn read(&self) -> Result<String> {
        if let GitFile::Distro { distro, user } = &self.file {
            return crate::wsl::read_home_file(distro, user.as_deref(), ".gitconfig");
        }
        let path = path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
        }
    }

    fn matches(&self, current: &str) -> bool {
        match &self.value {
            ConfigValue::Bool(b) => parse_bool(current) == Some(*b),
            other => current == other.to_string(),
        }
    }
}

fn show(value: &str, quoted: bool) -> String {
    if quoted {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

impl Resource for GitConfigValue {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        if let GitFile::Distro { distro, user } = &self.file
            && let Some(status) =
                crate::wsl::pending(distro, user.as_deref(), &self.value.to_string())?
        {
            return Ok(status);
        }
        let text = self.read()?;
        let current = gitconfig::get(&text, &self.section, self.subsection.as_deref(), &self.key);
        let quoted = matches!(self.value, ConfigValue::Text(_));
        Ok(match current {
            Some(current) if self.matches(&current) => Status::Ok,
            current => Status::Change {
                from: current.map(|c| show(&c, quoted)),
                to: show(&self.value.to_string(), quoted),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let text = self.read()?;
        let new = gitconfig::set(
            &text,
            &self.section,
            self.subsection.as_deref(),
            &self.key,
            &self.value.to_string(),
        );
        if let GitFile::Distro { distro, user } = &self.file {
            return crate::wsl::write_home_file(distro, user.as_deref(), ".gitconfig", &new);
        }
        let path = path()?;
        std::fs::write(&path, new).with_context(|| format!("could not write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(
            split_name("core.longpaths").unwrap(),
            ("core", None, "longpaths")
        );
        assert_eq!(
            split_name("url.git@github.com:.insteadOf").unwrap(),
            ("url", Some("git@github.com:"), "insteadOf")
        );
        assert!(split_name("longpaths").is_err());
        assert!(split_name("core.").is_err());
    }

    #[test]
    fn booleans_match_any_spelling() {
        let v = GitConfigValue::new(
            "x".into(),
            GitFile::Windows,
            "pull.rebase",
            ConfigValue::Bool(true),
        )
        .unwrap();
        assert!(v.matches("yes") && v.matches("TRUE") && !v.matches("false"));
    }

    #[test]
    fn disabled_git_only_uninstalls() {
        let git = Git {
            enable: false,
            user_name: Some("me".into()),
            ..Default::default()
        };
        let (mut packages, mut out) = (Vec::new(), Vec::new());
        resources(&git, &mut packages, &mut out).unwrap();
        assert!(out.is_empty());
        assert_eq!(packages.len(), 1);
        assert!(!packages[0].install);
    }

    #[test]
    fn package_none_asks_for_no_package() {
        let git = Git {
            enable: true,
            package: Some(Package::None),
            default_branch: Some("main".into()),
            ..Default::default()
        };
        let (mut packages, mut out) = (Vec::new(), Vec::new());
        resources(&git, &mut packages, &mut out).unwrap();
        assert!(packages.is_empty());
        assert_eq!(out[0].label(), "programs.git.defaultBranch");
    }
}
