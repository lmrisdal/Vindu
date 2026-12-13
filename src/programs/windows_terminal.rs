//! `programs.windowsTerminal`: Windows Terminal, and its `settings.json`.
//!
//! Terminal writes `settings.json` the first time it starts, with the
//! profiles it found. vindu edits that file in place and never creates it,
//! so the settings below need Terminal to have been started once. Terminal
//! reloads the file when it changes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Package;
use crate::formats::jsonc;
use crate::packages::{Spec, Wanted};
use crate::resource::{Context, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WindowsTerminal {
    /// `true` installs Windows Terminal and manages the settings below.
    /// `false` uninstalls it and leaves its settings alone.
    pub enable: bool,
    /// The package to install Terminal from, e.g.
    /// `scoop:extras/windows-terminal` (needs `packages.scoop.enable: true`
    /// and the `extras` bucket in `packages.scoop.buckets`), or `none` to only manage its settings.
    /// Default: `winget:Microsoft.WindowsTerminal`. Windows 11 comes with
    /// Terminal, which winget sees as installed.
    pub package: Option<Package>,
    /// "Default profile": the profile a new tab opens, by name as the
    /// Terminal shows it (e.g. `PowerShell` or `Ubuntu`) or by GUID.
    pub default_profile: Option<String>,
    /// "Launch on machine startup".
    pub start_on_user_login: Option<bool>,
    /// "Launch mode": how the window opens.
    pub launch_mode: Option<LaunchMode>,
    /// "Theme" (Appearance): `dark`, `light`, `system`, or the name of a
    /// theme defined in `settings.json`.
    pub theme: Option<String>,
    /// "Automatically copy selection to clipboard".
    pub copy_on_select: Option<bool>,
    /// "Font face" for all profiles (Defaults > Appearance), e.g.
    /// `Cascadia Mono`.
    pub font_face: Option<String>,
    /// "Font size" for all profiles, in points.
    pub font_size: Option<f64>,
    /// "Color scheme" for all profiles, e.g. `Campbell` or `One Half Dark`.
    pub color_scheme: Option<String>,
    /// "Background opacity" for all profiles, from 0 to 100.
    pub opacity: Option<u8>,
    /// Any other setting, keyed by its path in `settings.json` with dots
    /// between keys, e.g. `profiles.defaults.bellStyle` or `copyFormatting`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, serde_json::Value>")]
    pub extra_settings: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LaunchMode {
    /// A normal window.
    Default,
    /// Maximized.
    Maximized,
    /// Full screen.
    FullScreen,
    /// Focus mode: no tabs or title bar.
    Focus,
    /// Focus mode, maximized.
    MaximizedFocus,
}

impl LaunchMode {
    fn json(self) -> &'static str {
        match self {
            LaunchMode::Default => "default",
            LaunchMode::Maximized => "maximized",
            LaunchMode::FullScreen => "fullscreen",
            LaunchMode::Focus => "focus",
            LaunchMode::MaximizedFocus => "maximizedFocus",
        }
    }
}

pub fn resources(
    terminal: &WindowsTerminal,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let default = Spec::Winget("Microsoft.WindowsTerminal".into());
    let spec = super::wanted(
        "windowsTerminal",
        default,
        terminal.enable,
        &terminal.package,
        packages,
    );
    // scoop's copy keeps its settings in scoop's folder.
    let scoop = matches!(spec, Some(Spec::Scoop(_)));
    if !terminal.enable {
        return Ok(());
    }

    if let Some(name) = &terminal.default_profile {
        out.push(Box::new(DefaultProfile {
            name: name.clone(),
            scoop,
        }));
    }
    let options = [
        (
            "startOnUserLogin",
            "startOnUserLogin",
            terminal.start_on_user_login.map(Value::from),
        ),
        (
            "launchMode",
            "launchMode",
            terminal.launch_mode.map(|m| json!(m.json())),
        ),
        ("theme", "theme", terminal.theme.clone().map(Value::from)),
        (
            "copyOnSelect",
            "copyOnSelect",
            terminal.copy_on_select.map(Value::from),
        ),
        (
            "fontFace",
            "profiles.defaults.font.face",
            terminal.font_face.clone().map(Value::from),
        ),
        (
            "fontSize",
            "profiles.defaults.font.size",
            terminal.font_size.map(|s| {
                // Whole sizes as integers, as Terminal writes them.
                if s.fract() == 0.0 {
                    json!(s as i64)
                } else {
                    json!(s)
                }
            }),
        ),
        (
            "colorScheme",
            "profiles.defaults.colorScheme",
            terminal.color_scheme.clone().map(Value::from),
        ),
        (
            "opacity",
            "profiles.defaults.opacity",
            terminal.opacity.map(Value::from),
        ),
    ];
    for (option, path, value) in options {
        if let Some(value) = value {
            out.push(Box::new(Setting {
                label: format!("programs.windowsTerminal.{option}"),
                path: path.split('.').map(String::from).collect(),
                value,
                scoop,
            }));
        }
    }
    for (path, value) in &terminal.extra_settings {
        let keys: Vec<String> = path.split('.').map(String::from).collect();
        if keys.iter().any(String::is_empty) {
            bail!(
                "programs.windowsTerminal.extraSettings: {path}: expected keys separated by dots"
            );
        }
        out.push(Box::new(Setting {
            label: format!("programs.windowsTerminal.extraSettings[\"{path}\"]"),
            path: keys,
            value: value.clone(),
            scoop,
        }));
    }
    Ok(())
}

/// Where each kind of install keeps `settings.json`, scoop's first if
/// Terminal is installed with scoop.
fn candidates(scoop_first: bool) -> Result<Vec<PathBuf>> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?);
    let packaged =
        local.join(r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json");
    let unpackaged = local.join(r"Microsoft\Windows Terminal\settings.json");
    let scoop_root = match std::env::var_os("SCOOP").filter(|s| !s.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("USERPROFILE").context("USERPROFILE is not set")?)
            .join("scoop"),
    };
    // scoop's build runs in portable mode, with its settings next to it.
    let scoop = scoop_root.join(r"apps\windows-terminal\current\settings\settings.json");
    Ok(if scoop_first {
        vec![scoop, packaged, unpackaged]
    } else {
        vec![packaged, unpackaged, scoop]
    })
}

/// The settings file and its text.
fn read(scoop: bool) -> Result<(PathBuf, String)> {
    for path in candidates(scoop)? {
        match std::fs::read_to_string(&path) {
            Ok(text) => return Ok((path, text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("could not read {}", path.display()));
            }
        }
    }
    bail!("Windows Terminal has no settings.json yet; start it once, then run vindu again")
}

fn write(path: &PathBuf, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
}

/// One value in `settings.json`.
struct Setting {
    label: String,
    path: Vec<String>,
    value: Value,
    /// Installed with scoop.
    scoop: bool,
}

impl Setting {
    fn keys(&self) -> Vec<&str> {
        self.path.iter().map(String::as_str).collect()
    }
}

impl Resource for Setting {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (path, text) = read(self.scoop)?;
        let current = jsonc::get(&text, &self.keys())
            .with_context(|| format!("could not parse {}", path.display()))?;
        Ok(match current {
            Some(current) if same(&current, &self.value) => Status::Ok,
            current => Status::Change {
                from: current.map(|c| c.to_string()),
                to: self.value.to_string(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (path, text) = read(self.scoop)?;
        let new = jsonc::set(&text, &self.keys(), &self.value)
            .with_context(|| format!("could not edit {}", path.display()))?;
        write(&path, &new)
    }
}

/// Equal, counting `11` and `11.0` as the same number.
pub(super) fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// "Default profile", set by name: `settings.json` stores the profile's
/// GUID, which differs between machines.
struct DefaultProfile {
    name: String,
    /// Installed with scoop.
    scoop: bool,
}

/// `(name, guid)` of each profile in a parsed `settings.json`.
fn profiles(settings: &Value) -> Vec<(String, String)> {
    let list = match &settings["profiles"] {
        Value::Array(list) => list,
        profiles => match &profiles["list"] {
            Value::Array(list) => list,
            _ => return Vec::new(),
        },
    };
    list.iter()
        .filter_map(|p| {
            Some((
                p["name"].as_str()?.to_string(),
                p["guid"].as_str()?.to_string(),
            ))
        })
        .collect()
}

impl DefaultProfile {
    /// The GUID to set, and the current value shown by profile name.
    fn resolve(&self, text: &str) -> Result<(String, Option<String>)> {
        let settings = jsonc::read(text)?;
        let profiles = profiles(&settings);
        let wanted = if self.name.starts_with('{') {
            self.name.clone()
        } else {
            match profiles
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&self.name))
            {
                Some((_, guid)) => guid.clone(),
                None => {
                    let mut names: Vec<&str> = Vec::new();
                    for (name, _) in &profiles {
                        if !names.contains(&name.as_str()) {
                            names.push(name);
                        }
                    }
                    bail!(
                        "no profile named {}; there are: {}",
                        self.name,
                        names.join(", ")
                    );
                }
            }
        };
        let current = settings["defaultProfile"].as_str().map(|guid| {
            profiles
                .iter()
                .find(|(_, g)| g.eq_ignore_ascii_case(guid))
                .map_or_else(|| guid.to_string(), |(name, _)| name.clone())
        });
        Ok((wanted, current))
    }
}

impl Resource for DefaultProfile {
    fn label(&self) -> String {
        "programs.windowsTerminal.defaultProfile".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (path, text) = read(self.scoop)?;
        let (wanted, current) = self
            .resolve(&text)
            .with_context(|| format!("in {}", path.display()))?;
        let set = jsonc::get(&text, &["defaultProfile"])?;
        Ok(match set.as_ref().and_then(Value::as_str) {
            Some(guid) if guid.eq_ignore_ascii_case(&wanted) => Status::Ok,
            _ => Status::Change {
                from: current,
                to: self.name.clone(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (path, text) = read(self.scoop)?;
        let (wanted, _) = self.resolve(&text)?;
        let new = jsonc::set(&text, &["defaultProfile"], &Value::from(wanted))?;
        write(&path, &new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = r#"{
        "defaultProfile": "{b}",
        "profiles": { "list": [
            { "name": "Windows PowerShell", "guid": "{a}" },
            { "name": "Ubuntu", "guid": "{B}" },
        ] }
    }"#;

    fn profile(name: &str) -> DefaultProfile {
        DefaultProfile {
            name: name.into(),
            scoop: false,
        }
    }

    #[test]
    fn default_profile_by_name_or_guid() {
        let (guid, current) = profile("windows powershell").resolve(SETTINGS).unwrap();
        assert_eq!(guid, "{a}");
        assert_eq!(current.as_deref(), Some("Ubuntu"));
        assert_eq!(profile("{c}").resolve(SETTINGS).unwrap().0, "{c}");
        let err = profile("Debian").resolve(SETTINGS).unwrap_err().to_string();
        assert!(err.contains("Windows PowerShell, Ubuntu"), "{err}");
    }

    #[test]
    fn numbers_compare_by_value() {
        assert!(same(&json!(11), &json!(11.0)));
        assert!(!same(&json!("11"), &json!(11)));
    }

    #[test]
    fn options_map_to_settings_paths() {
        let terminal = WindowsTerminal {
            enable: true,
            font_size: Some(11.0),
            extra_settings: [("profiles.defaults.bellStyle".to_string(), json!("none"))].into(),
            ..Default::default()
        };
        let (mut packages, mut out) = (Vec::new(), Vec::new());
        resources(&terminal, &mut packages, &mut out).unwrap();
        assert_eq!(packages.len(), 1);
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "programs.windowsTerminal.fontSize",
                "programs.windowsTerminal.extraSettings[\"profiles.defaults.bellStyle\"]"
            ]
        );
    }
}
