//! `files` section: files written onto the machine, keyed by a name of your
//! choice. Each has a `target` and its content, either a `source` file next
//! to the config or inline `text`. A target that differs is overwritten
//! unless `overwrite` is `false`; `enable: false` deletes the target.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::resource::{Context, Resource, Status};

/// A file to write onto the machine.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct File {
    /// `true` writes the file; `false` deletes it.
    pub enable: bool,
    /// Where the file goes, e.g. `%APPDATA%\App\settings.json`.
    /// Environment variables (`%VAR%`) are expanded and missing folders are
    /// created.
    pub target: String,
    /// The file to copy, relative to the config file that lists it. Give
    /// `source` or `text`, not both.
    pub source: Option<String>,
    /// The file's content, written inline. Give `source` or `text`, not
    /// both.
    pub text: Option<String>,
    /// Whether a target with other content is replaced. `false` only
    /// creates the file when it is missing, and leaves later changes to it
    /// alone. Default: `true`.
    pub overwrite: Option<bool>,
}

pub fn resources(files: &BTreeMap<String, File>, out: &mut Vec<Box<dyn Resource>>) -> Result<()> {
    for (name, file) in files {
        let content = match (file.enable, &file.source, &file.text) {
            (false, _, _) => None,
            (true, Some(source), None) => Some(Content::Source(PathBuf::from(source))),
            (true, None, Some(text)) => Some(Content::Text(text.clone())),
            (true, Some(_), Some(_)) => bail!("files.{name}: give `source` or `text`, not both"),
            (true, None, None) => bail!("files.{name}: needs `source` or `text`"),
        };
        out.push(Box::new(WriteFile {
            name: name.clone(),
            target: PathBuf::from(crate::settings::expand_env(&file.target)),
            content,
            overwrite: file.overwrite.unwrap_or(true),
        }));
    }
    Ok(())
}

enum Content {
    Source(PathBuf),
    Text(String),
}

impl Content {
    fn bytes(&self) -> Result<Vec<u8>> {
        match self {
            Content::Source(path) => {
                std::fs::read(path).with_context(|| format!("could not read {}", path.display()))
            }
            Content::Text(text) => Ok(text.as_bytes().to_vec()),
        }
    }

    fn describe(&self) -> String {
        match self {
            Content::Source(path) => format!("copy of {}", path.display()),
            Content::Text(_) => "text from config".into(),
        }
    }
}

/// A file written with `content`, or deleted when `content` is `None`.
struct WriteFile {
    name: String,
    target: PathBuf,
    content: Option<Content>,
    overwrite: bool,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
    }
}

impl Resource for WriteFile {
    fn label(&self) -> String {
        format!("file {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = read(&self.target)?;
        let Some(content) = &self.content else {
            return Ok(match current {
                Some(_) => Status::Remove {
                    what: format!("delete {}", self.target.display()),
                },
                None => Status::Ok,
            });
        };
        let want = content.bytes()?;
        Ok(match current {
            Some(current) if current == want || !self.overwrite => Status::Ok,
            Some(_) => Status::Change {
                from: Some(format!("{} has other content", self.target.display())),
                to: content.describe(),
            },
            None => Status::Change {
                from: None,
                to: format!("{} ({})", self.target.display(), content.describe()),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let Some(content) = &self.content else {
            return std::fs::remove_file(&self.target)
                .with_context(|| format!("could not delete {}", self.target.display()));
        };
        if let Some(parent) = self.target.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("could not create {}", parent.display()))?;
        }
        std::fs::write(&self.target, content.bytes()?)
            .with_context(|| format!("could not write {}", self.target.display()))
    }

    fn needs_admin(&self) -> bool {
        protected(&self.target)
    }
}

/// Whether `path` is under a folder only administrators can write to:
/// Program Files or the Windows folder.
fn protected(path: &Path) -> bool {
    let path = path.to_string_lossy().to_lowercase();
    [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "SystemRoot",
    ]
    .iter()
    .filter_map(|var| std::env::var(var).ok())
    .any(|dir| {
        let dir = dir.trim_end_matches('\\').to_lowercase();
        path.strip_prefix(&dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_files_needs_admin() {
        let pf = std::env::var("ProgramFiles(x86)").unwrap();
        assert!(protected(Path::new(&format!("{pf}\\FanControl\\a.json"))));
        assert!(!protected(Path::new(&format!("{pf} Other\\a.json"))));
        let appdata = std::env::var("APPDATA").unwrap();
        assert!(!protected(Path::new(&format!("{appdata}\\a.json"))));
    }

    fn check(yaml: &str) -> Result<()> {
        let config = crate::config::Config::parse(yaml)?;
        resources(&config.files, &mut Vec::new())
    }

    #[test]
    fn content_is_source_or_text() {
        let err = |yaml| format!("{:#}", check(yaml).unwrap_err());
        assert!(check("files: {a: {enable: true, target: x, text: hi}}").is_ok());
        assert!(check("files: {a: {enable: false, target: x}}").is_ok());
        assert!(err("files: {a: {enable: true, target: x}}").contains("needs `source` or `text`"));
        assert!(
            err("files: {a: {enable: true, target: x, text: a, source: b}}").contains("not both")
        );
    }
}
