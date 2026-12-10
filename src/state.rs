//! What vindu has installed, so it can remove it again once it drops out of
//! the config.
//!
//! Kept in `%LOCALAPPDATA%\vindu\state.json`, per config file: a package
//! installed while applying one config is never removed because another
//! config doesn't list it. Only packages vindu installed itself are recorded;
//! one that was already there when it was added to the config is left alone
//! when it is dropped (set it to `false` to uninstall it).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    /// Keyed by the full path of the config file, lowercased.
    #[serde(default)]
    configs: BTreeMap<String, Owned>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Owned {
    /// Package keys such as `winget:Git.Git` or `scoop:ripgrep`.
    #[serde(default)]
    packages: BTreeSet<String>,
}

/// The state of one config file.
pub struct State {
    path: PathBuf,
    config: String,
    file: File,
    loaded: Owned,
}

impl State {
    /// Loads the state recorded for `config`. A missing state file is empty.
    pub fn load(config: &Path) -> Result<State> {
        let dir = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
        let path = PathBuf::from(dir).join("vindu").join("state.json");
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .with_context(|| format!("invalid state file {}", path.display()))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(err) => {
                return Err(err).with_context(|| format!("could not read {}", path.display()));
            }
        };
        let config = std::fs::canonicalize(config)
            .with_context(|| format!("could not read config file {}", config.display()))?
            .display()
            .to_string()
            .to_lowercase();
        let loaded = file.configs.get(&config).cloned().unwrap_or_default();
        Ok(State {
            path,
            config,
            file,
            loaded,
        })
    }

    /// Packages vindu installed for this config.
    pub fn packages(&self) -> &BTreeSet<String> {
        &self.loaded.packages
    }

    fn owned(&mut self) -> &mut Owned {
        self.file.configs.entry(self.config.clone()).or_default()
    }

    /// The recorded key for `name`: a full key such as `winget:Git.Git`, or
    /// just the id (`Git.Git`) if only one manager has it.
    pub fn find(&self, name: &str) -> Result<String> {
        let packages = &self.loaded.packages;
        if let Some(key) = packages.iter().find(|k| k.eq_ignore_ascii_case(name)) {
            return Ok(key.clone());
        }
        let matches: Vec<&String> = packages
            .iter()
            .filter(|k| {
                k.split_once(':')
                    .is_some_and(|(_, id)| id.eq_ignore_ascii_case(name))
            })
            .collect();
        match matches[..] {
            [key] => Ok(key.clone()),
            [] => bail!("{name} is not a package vindu installed for this config"),
            _ => bail!(
                "{name} matches {}; give one of them",
                matches
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        }
    }

    /// Records that vindu installed `key`.
    pub fn add(&mut self, key: &str) {
        let packages = &mut self.owned().packages;
        if !packages.iter().any(|k| k.eq_ignore_ascii_case(key)) {
            packages.insert(key.to_string());
        }
    }

    /// Records that `key` is no longer installed.
    pub fn remove(&mut self, key: &str) {
        self.owned()
            .packages
            .retain(|k| !k.eq_ignore_ascii_case(key));
    }

    /// Writes the state back if it changed.
    pub fn save(&mut self) -> Result<()> {
        let owned = self.owned().clone();
        if owned == self.loaded {
            return Ok(());
        }
        if owned.packages.is_empty() {
            self.file.configs.remove(&self.config);
        }
        let text = serde_json::to_string_pretty(&self.file)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        std::fs::write(&self.path, text)
            .with_context(|| format!("could not write {}", self.path.display()))?;
        self.loaded = owned;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            path: PathBuf::new(),
            config: "c:\\vindu.yaml".into(),
            file: File::default(),
            loaded: Owned::default(),
        }
    }

    #[test]
    fn keys_match_regardless_of_case() {
        let mut s = state();
        s.add("winget:Git.Git");
        s.add("winget:git.git");
        assert_eq!(s.owned().packages.len(), 1);
        s.remove("WINGET:GIT.GIT");
        assert!(s.owned().packages.is_empty());
    }

    #[test]
    fn finds_packages_by_key_or_id() {
        let mut s = state();
        s.loaded.packages = ["winget:Git.Git", "msstore:Git.Git", "scoop:git"]
            .map(String::from)
            .into();
        assert_eq!(s.find("WINGET:git.git").unwrap(), "winget:Git.Git");
        assert_eq!(s.find("git").unwrap(), "scoop:git");
        let err = s.find("Git.Git").unwrap_err().to_string();
        assert!(err.contains("msstore:Git.Git and winget:Git.Git"), "{err}");
        assert!(s.find("vlc").is_err());
    }

    #[test]
    fn parses_state_file() {
        let file: File =
            serde_json::from_str(r#"{"configs":{"c:\\a.yaml":{"packages":["scoop:ripgrep"]}}}"#)
                .unwrap();
        assert!(
            file.configs["c:\\a.yaml"]
                .packages
                .contains("scoop:ripgrep")
        );
    }
}
