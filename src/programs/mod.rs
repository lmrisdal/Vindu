//! `programs.<name>`: apps vindu knows how to install and configure, one
//! file per program.
//!
//! Each program file holds its config struct and a `resources` function. A
//! program asks for its package through [`Wanted`], so it is installed,
//! de-duplicated and removed (when the program leaves the config) the same
//! way as anything in `packages`; its own settings come after it.

pub mod edge;
pub mod git;
pub mod gitconfig;
pub mod jsonc;
pub mod onedrive;
pub mod windows_terminal;

use std::borrow::Cow;

use anyhow::Result;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de;
use serde::{Deserialize, Deserializer};

use crate::packages::{Spec, Wanted};
use crate::resource::Resource;

/// Apps that vindu installs and configures, keyed by program.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Programs {
    /// Removes Microsoft Edge, which comes with Windows, or installs it again.
    pub edge: Option<edge::Edge>,
    /// Installs Git and sets its global settings in `~/.gitconfig`.
    pub git: Option<git::Git>,
    /// Removes Microsoft OneDrive, which comes with Windows, or installs it again.
    pub one_drive: Option<onedrive::OneDrive>,
    /// Installs Windows Terminal and sets its options in `settings.json`.
    pub windows_terminal: Option<windows_terminal::WindowsTerminal>,
}

/// The package a program installs: `manager:id`, or `none` to only manage
/// its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Package {
    Install(Spec),
    None,
}

impl<'de> Deserialize<'de> for Package {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == "none" {
            return Ok(Package::None);
        }
        Spec::from_key(&text).map(Package::Install).ok_or_else(|| {
            de::Error::custom(format!(
                "{text}: expected winget:<id>, msstore:<id>, scoop:<name> or none"
            ))
        })
    }
}

impl JsonSchema for Package {
    fn schema_name() -> Cow<'static, str> {
        "Package".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "`winget:<id>`, `msstore:<id>`, `scoop:<name>` (or \
                `scoop:<bucket>/<name>`), or `none` to only manage the program's settings.",
            "type": "string",
            "pattern": "^(none|(winget|msstore|scoop):.+)$"
        })
    }
}

/// Asks for a program's package: `package` from the config, or `default`.
/// Returns the package it will be installed from, if any.
fn wanted(
    name: &str,
    default: Spec,
    enable: bool,
    package: &Option<Package>,
    packages: &mut Vec<Wanted>,
) -> Option<Spec> {
    let spec = match package {
        None => default,
        Some(Package::Install(spec)) => spec.clone(),
        Some(Package::None) => return None,
    };
    packages.push(Wanted {
        spec: spec.clone(),
        install: enable,
        from: format!("programs.{name}"),
        uninstaller: None,
    });
    Some(spec)
}

/// Adds each program's package to `packages` and its settings to `out`.
pub fn resources(
    programs: &Programs,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    if let Some(edge) = &programs.edge {
        edge::resources(edge, packages);
    }
    if let Some(git) = &programs.git {
        git::resources(git, packages, out)?;
    }
    if let Some(onedrive) = &programs.one_drive {
        onedrive::resources(onedrive, packages);
    }
    if let Some(terminal) = &programs.windows_terminal {
        windows_terminal::resources(terminal, packages, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Package, serde_norway::Error> {
        serde_norway::from_str(text)
    }

    #[test]
    fn parses_packages() {
        assert_eq!(
            parse("winget:Microsoft.WindowsTerminal").unwrap(),
            Package::Install(Spec::Winget("Microsoft.WindowsTerminal".into()))
        );
        assert_eq!(
            parse("scoop:extras/windows-terminal").unwrap(),
            Package::Install(Spec::Scoop("extras/windows-terminal".into()))
        );
        assert_eq!(parse("none").unwrap(), Package::None);
        for bad in ["winget", "winget:", "choco:git", "true"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
