//! `programs.powertoys`: Microsoft PowerToys, and its settings files.
//!
//! PowerToys keeps its general settings, including which utilities are on,
//! in `%LOCALAPPDATA%\Microsoft\PowerToys\settings.json`, and each
//! utility's in `settings.json` in a folder of its own next to it. vindu
//! edits these files in place. Until PowerToys has run there are none, and
//! vindu writes them with only the settings it manages: PowerToys takes its
//! defaults for the rest, and fills them in when it next saves the file.
//! PowerToys reads these files when it starts: a running PowerToys is
//! restarted after a change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use super::Package;
use super::windows_terminal::same;
use crate::formats::jsonc;
use crate::packages::{Spec, Wanted, scoop};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PowerToys {
    /// `true` installs PowerToys and manages the settings below. `false`
    /// uninstalls it and leaves its settings alone.
    pub enable: bool,
    /// The package to install PowerToys from, e.g. `scoop:extras/powertoys`
    /// (needs `packages.scoop.enable: true` and the `extras` bucket in
    /// `packages.scoop.buckets`), or `none` to only manage its settings.
    /// Default: `winget:Microsoft.PowerToys`.
    pub package: Option<Package>,
    /// "Run at startup".
    pub start_at_login: Option<bool>,
    /// "Always run as administrator".
    pub run_as_administrator: Option<bool>,
    /// "App theme" of PowerToys' own windows.
    pub theme: Option<Theme>,
    /// "Show system tray icon".
    pub show_tray_icon: Option<bool>,
    /// "Download updates automatically".
    pub download_updates_automatically: Option<bool>,
    /// "Show the release notes after an update".
    pub show_whats_new_after_updates: Option<bool>,
    /// Which utilities are on, by name without spaces, e.g. `fancyZones`,
    /// `powerToysRun`, `awake` or `keyboardManager`. Utilities left out are
    /// turned off, including those PowerToys turns on when installed; `{}`
    /// turns them all off. Leave this out to keep each utility as it is.
    #[schemars(schema_with = "utilities_schema")]
    pub utilities: Option<BTreeMap<String, bool>>,
    /// Any other setting, keyed by the utility's folder name without spaces
    /// (or `general` for the general settings), then the setting's path in
    /// its `settings.json` with dots between keys, e.g.
    /// `awake.properties.keepDisplayOn` or
    /// `fancyZones.properties.fancyzones_shiftDrag.value`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, serde_json::Value>")]
    pub extra_settings: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    Dark,
    Light,
    /// Follow the Windows app mode.
    System,
}

impl Theme {
    fn json(self) -> &'static str {
        match self {
            Theme::Dark => "dark",
            Theme::Light => "light",
            Theme::System => "system",
        }
    }
}

pub fn resources(
    powertoys: &PowerToys,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let default = Spec::Winget("Microsoft.PowerToys".into());
    super::wanted(
        "powertoys",
        default,
        powertoys.enable,
        &powertoys.package,
        packages,
    );
    if !powertoys.enable {
        return Ok(());
    }

    let options = [
        (
            "startAtLogin",
            "startup",
            powertoys.start_at_login.map(Value::from),
        ),
        (
            "runAsAdministrator",
            "run_elevated",
            powertoys.run_as_administrator.map(Value::from),
        ),
        (
            "theme",
            "theme",
            powertoys.theme.map(|t| Value::from(t.json())),
        ),
        (
            "showTrayIcon",
            "show_tray_icon",
            powertoys.show_tray_icon.map(Value::from),
        ),
        (
            "downloadUpdatesAutomatically",
            "download_updates_automatically",
            powertoys.download_updates_automatically.map(Value::from),
        ),
        (
            "showWhatsNewAfterUpdates",
            "show_whats_new_after_updates",
            powertoys.show_whats_new_after_updates.map(Value::from),
        ),
    ];
    for (option, key, value) in options {
        if let Some(value) = value {
            out.push(Box::new(Setting {
                label: format!("programs.powertoys.{option}"),
                file: File::General,
                path: vec![key.into()],
                value,
            }));
        }
    }
    if let Some(utilities) = &powertoys.utilities {
        for (name, on) in utilities {
            out.push(Box::new(Utility {
                name: name.clone(),
                on: *on,
            }));
        }
        out.push(Box::new(OtherUtilities {
            listed: utilities.keys().map(|n| key(n)).collect(),
        }));
    }
    for (path, value) in &powertoys.extra_settings {
        let mut keys = path.split('.').map(String::from);
        let folder = keys.next().unwrap_or_default();
        let keys: Vec<String> = keys.collect();
        if folder.is_empty() || keys.is_empty() || keys.iter().any(String::is_empty) {
            bail!(
                "programs.powertoys.extraSettings: {path}: expected <utility>.<key>, with keys separated by dots"
            );
        }
        let file = if folder.eq_ignore_ascii_case("general") {
            File::General
        } else {
            File::Utility(folder)
        };
        out.push(Box::new(Setting {
            label: format!("programs.powertoys.extraSettings[\"{path}\"]"),
            file,
            path: keys,
            value: value.clone(),
        }));
    }
    Ok(())
}

/// `%LOCALAPPDATA%\Microsoft\PowerToys`.
fn settings_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join(r"Microsoft\PowerToys"))
}

/// A name as written in the config or by PowerToys, for comparing: no
/// spaces, lowercase.
fn key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// A PowerToys name (`PowerToys Run`) as written in the config
/// (`powerToysRun`).
fn camel(name: &str) -> String {
    let joined: String = name.split_whitespace().collect();
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The utilities PowerToys knows: the name in `enabled` in the general
/// settings, and the folder with the utility's own settings. Utilities not
/// listed here are found in the settings files once PowerToys has written
/// them.
const UTILITIES: &[(&str, &str)] = &[
    ("AdvancedPaste", "AdvancedPaste"),
    ("AltWindowCycle", "AltWindowCycle"),
    ("AlwaysOnTop", "AlwaysOnTop"),
    ("AutoHideCursor", "AutoHideCursor"),
    ("Awake", "Awake"),
    ("CmdNotFound", "CmdNotFound"),
    ("CmdPal", "CmdPal"),
    ("ColorPicker", "ColorPicker"),
    ("CropAndLock", "CropAndLock"),
    ("CursorWrap", "CursorWrap"),
    ("EnvironmentVariables", "EnvironmentVariables"),
    ("FancyZones", "FancyZones"),
    ("File Explorer", "File Explorer"),
    ("File Explorer Preview", "File Explorer"),
    ("File Locksmith", "File Locksmith"),
    ("FindMyMouse", "FindMyMouse"),
    ("GrabAndMove", "GrabAndMove"),
    ("Hosts", "Hosts"),
    ("Image Resizer", "Image Resizer"),
    ("Keyboard Manager", "Keyboard Manager"),
    ("LightSwitch", "LightSwitch"),
    ("Measure Tool", "Measure Tool"),
    ("MouseButtonLock", "MouseButtonLock"),
    ("MouseHighlighter", "MouseHighlighter"),
    ("MouseJump", "MouseJump"),
    ("MousePointerCrosshairs", "MousePointerCrosshairs"),
    ("MouseWithoutBorders", "MouseWithoutBorders"),
    ("NewPlus", "NewPlus"),
    ("Peek", "Peek"),
    ("PowerDisplay", "PowerDisplay"),
    ("PowerRename", "PowerRename"),
    ("PowerToys Run", "PowerToys Run"),
    ("QuickAccent", "QuickAccent"),
    ("RegistryPreview", "RegistryPreview"),
    ("Shortcut Guide", "Shortcut Guide"),
    ("TextExtractor", "TextExtractor"),
    ("Workspaces", "Workspaces"),
    ("ZoomIt", "ZoomIt"),
];

/// `utilities` in the schema: the utilities PowerToys knows, each on or
/// off.
fn utilities_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let properties: serde_json::Map<String, Value> = UTILITIES
        .iter()
        .map(|(name, _)| (camel(name), serde_json::json!({ "type": "boolean" })))
        .collect();
    schemars::json_schema!({
        "type": ["object", "null"],
        "properties": properties,
        "additionalProperties": false
    })
}

/// `names` as written in the config, sorted and without duplicates.
fn listing<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut names: Vec<String> = names.into_iter().map(camel).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names.join(", ")
}

/// One of PowerToys' settings files.
#[derive(Debug, Clone, PartialEq, Eq)]
enum File {
    General,
    /// A utility's, by its folder name as written in the config.
    Utility(String),
}

impl File {
    fn path(&self) -> Result<PathBuf> {
        let dir = settings_dir()?;
        let name = match self {
            File::General => return Ok(dir.join("settings.json")),
            File::Utility(name) => name,
        };
        let wanted = key(name);
        let mut folders = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.path().join("settings.json").is_file() {
                    folders.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        if let Some(found) = folders.iter().find(|f| key(f) == wanted) {
            return Ok(dir.join(found).join("settings.json"));
        }
        // Not written yet: the folder PowerToys will use, also found by the
        // utility's name where that differs.
        if let Some((_, folder)) = UTILITIES
            .iter()
            .find(|(name, folder)| key(folder) == wanted || key(name) == wanted)
        {
            return Ok(dir.join(folder).join("settings.json"));
        }
        bail!(
            "PowerToys has no utility named {}; there are: {}",
            camel(name),
            listing(
                UTILITIES
                    .iter()
                    .map(|(_, folder)| *folder)
                    .chain(folders.iter().map(String::as_str))
            )
        )
    }

    /// The file and its text, or `None` if PowerToys hasn't written it yet.
    fn read(&self) -> Result<(PathBuf, Option<String>)> {
        let path = self.path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok((path, Some(text))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((path, None)),
            Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
        }
    }

    /// Sets the value at `keys`, writing the file if there is none.
    fn set(&self, keys: &[&str], value: &Value) -> Result<()> {
        let (path, text) = self.read()?;
        let new = jsonc::set(text.as_deref().unwrap_or("{}"), keys, value)
            .with_context(|| format!("could not edit {}", path.display()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        write(&path, &new)
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
}

fn restart() -> Effect {
    Effect::Run {
        name: "restart PowerToys",
        run: restart_powertoys,
    }
}

/// One value in a settings file.
struct Setting {
    label: String,
    file: File,
    path: Vec<String>,
    value: Value,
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
        let (path, text) = self.file.read()?;
        let current = match text {
            Some(text) => jsonc::get(&text, &self.keys())
                .with_context(|| format!("could not parse {}", path.display()))?,
            None => None,
        };
        Ok(match current {
            Some(current) if same(&current, &self.value) => Status::Ok,
            current => Status::Change {
                from: current.map(|c| c.to_string()),
                to: self.value.to_string(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        self.file.set(&self.keys(), &self.value)
    }

    fn effects(&self) -> Vec<Effect> {
        vec![restart()]
    }
}

/// Whether a utility is on, in `enabled` in the general settings.
struct Utility {
    /// As written in the config.
    name: String,
    on: bool,
}

impl Utility {
    /// The utility's key in `enabled`, and whether it is on now, from the
    /// general settings' text if PowerToys has written them.
    fn find(&self, text: Option<&str>) -> Result<(String, Option<bool>)> {
        let settings = match text {
            Some(text) => jsonc::read(text)?,
            None => Value::Null,
        };
        let enabled = settings["enabled"].as_object();
        let wanted = key(&self.name);
        if let Some((name, on)) = enabled
            .into_iter()
            .flatten()
            .find(|(name, _)| key(name) == wanted)
        {
            return Ok((name.clone(), on.as_bool()));
        }
        if let Some((name, _)) = UTILITIES.iter().find(|(name, _)| key(name) == wanted) {
            return Ok((name.to_string(), None));
        }
        bail!(
            "PowerToys has no utility named {}; there are: {}",
            self.name,
            listing(
                UTILITIES
                    .iter()
                    .map(|(name, _)| *name)
                    .chain(enabled.into_iter().flatten().map(|(k, _)| k.as_str()))
            )
        )
    }
}

impl Resource for Utility {
    fn label(&self) -> String {
        format!("programs.powertoys.utilities.{}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (path, text) = File::General.read()?;
        let (_, current) = self
            .find(text.as_deref())
            .with_context(|| format!("in {}", path.display()))?;
        Ok(if current == Some(self.on) {
            Status::Ok
        } else {
            Status::Change {
                from: current.map(|c| c.to_string()),
                to: self.on.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (_, text) = File::General.read()?;
        let (name, _) = self.find(text.as_deref())?;
        File::General.set(&["enabled", &name], &Value::from(self.on))
    }

    fn effects(&self) -> Vec<Effect> {
        vec![restart()]
    }
}

/// The utilities left out of `utilities`, all turned off.
struct OtherUtilities {
    /// The listed ones, by [`key`].
    listed: Vec<String>,
}

impl OtherUtilities {
    /// The keys in `enabled` of the utilities not listed: those PowerToys
    /// knows and any others in the general settings' text. Each with
    /// whether it is on now (`None` if the file doesn't say).
    fn others(&self, text: Option<&str>) -> Result<Vec<(String, Option<bool>)>> {
        let settings = match text {
            Some(text) => jsonc::read(text)?,
            None => Value::Null,
        };
        let enabled = settings["enabled"].as_object();
        let mut others: Vec<(String, Option<bool>)> = Vec::new();
        let names = UTILITIES
            .iter()
            .map(|(name, _)| name.to_string())
            .chain(enabled.into_iter().flatten().map(|(k, _)| k.clone()));
        for name in names {
            if self.listed.contains(&key(&name)) || others.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let on = enabled.and_then(|e| e.get(&name)).and_then(Value::as_bool);
            others.push((name, on));
        }
        others.sort_by_key(|(name, _)| key(name));
        Ok(others)
    }
}

impl Resource for OtherUtilities {
    fn label(&self) -> String {
        "programs.powertoys.utilities (not listed)".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (path, text) = File::General.read()?;
        let others = self
            .others(text.as_deref())
            .with_context(|| format!("in {}", path.display()))?;
        if others.iter().all(|(_, on)| *on == Some(false)) {
            return Ok(Status::Ok);
        }
        let on: Vec<&str> = others
            .iter()
            .filter(|(_, on)| *on == Some(true))
            .map(|(name, _)| name.as_str())
            .collect();
        Ok(Status::Change {
            from: (!on.is_empty()).then(|| format!("on: {}", listing(on))),
            to: "off".into(),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (path, text) = File::General.read()?;
        let mut text = text.unwrap_or_else(|| "{}".into());
        for (name, on) in self.others(Some(&text))? {
            if on != Some(false) {
                text = jsonc::set(&text, &["enabled", &name], &Value::from(false))
                    .with_context(|| format!("could not edit {}", path.display()))?;
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        write(&path, &text)
    }

    fn effects(&self) -> Vec<Effect> {
        vec![restart()]
    }
}

/// Where `PowerToys.exe` may be: the per-user install, the machine-wide
/// one, scoop's.
fn executables() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("PowerToys"));
    }
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        dirs.push(PathBuf::from(programs).join("PowerToys"));
    }
    if let Ok(dir) = scoop::app_dir("powertoys") {
        dirs.push(dir);
    }
    dirs.into_iter().map(|d| d.join("PowerToys.exe")).collect()
}

/// Stops a running PowerToys and starts it again, so it reads its settings;
/// does nothing if it isn't running.
fn restart_powertoys() -> Result<()> {
    let stopped = Command::new("taskkill")
        .args(["/f", "/im", "PowerToys.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("could not run taskkill")?;
    if !stopped.success() {
        // Not running, or running as administrator, which vindu can't stop.
        println!("  PowerToys' settings take effect when PowerToys next starts");
        return Ok(());
    }
    let Some(exe) = executables().into_iter().find(|e| e.exists()) else {
        println!("  stopped PowerToys; start it again to use the new settings");
        return Ok(());
    };
    // Give the old instance time to let go before the new one starts.
    std::thread::sleep(std::time::Duration::from_secs(1));
    Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not start {}", exe.display()))?;
    println!("  restarted PowerToys");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_compare_without_spaces_or_case() {
        assert_eq!(key("PowerToys Run"), key("powerToysRun"));
        assert_eq!(camel("PowerToys Run"), "powerToysRun");
        assert_eq!(camel("FancyZones"), "fancyZones");
    }

    #[test]
    fn finds_utilities_by_name() {
        let text = r#"{"enabled":{"FancyZones":true,"PowerToys Run":false}}"#;
        let utility = |name: &str| Utility {
            name: name.into(),
            on: true,
        };
        assert_eq!(
            utility("powerToysRun").find(Some(text)).unwrap(),
            ("PowerToys Run".into(), Some(false))
        );
        // Known before PowerToys has written its settings.
        assert_eq!(
            utility("fileExplorerPreview").find(None).unwrap(),
            ("File Explorer Preview".into(), None)
        );
        let err = utility("nope").find(Some(text)).unwrap_err().to_string();
        assert!(err.contains("awake, cmdNotFound"), "{err}");
    }

    #[test]
    fn utilities_not_listed_are_turned_off() {
        let others = OtherUtilities {
            listed: vec![key("fancyZones"), key("peek")],
        };
        let text = r#"{"enabled":{"FancyZones":true,"Peek":true,"Awake":true,"Hosts":false,"Future":true}}"#;
        let found = others.others(Some(text)).unwrap();
        let get = |name: &str| found.iter().find(|(n, _)| n == name).map(|(_, on)| *on);
        assert_eq!(get("FancyZones"), None);
        assert_eq!(get("Awake"), Some(Some(true)));
        assert_eq!(get("Hosts"), Some(Some(false)));
        assert_eq!(get("Future"), Some(Some(true)));
        assert_eq!(get("ZoomIt"), Some(None));
    }

    #[test]
    fn missing_file_is_written_from_scratch() {
        let text = jsonc::set("{}", &["enabled", "PowerToys Run"], &json!(false)).unwrap();
        let text = jsonc::set(&text, &["startup"], &json!(true)).unwrap();
        assert_eq!(
            jsonc::read(&text).unwrap(),
            json!({"enabled": {"PowerToys Run": false}, "startup": true})
        );
    }

    #[test]
    fn options_map_to_settings() {
        let powertoys = PowerToys {
            enable: true,
            theme: Some(Theme::Dark),
            utilities: Some([("awake".to_string(), true)].into()),
            extra_settings: [
                ("awake.properties.keepDisplayOn".to_string(), json!(true)),
                ("general.enable_quick_access".to_string(), json!(false)),
            ]
            .into(),
            ..Default::default()
        };
        let (mut packages, mut out) = (Vec::new(), Vec::new());
        resources(&powertoys, &mut packages, &mut out).unwrap();
        assert_eq!(packages.len(), 1);
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "programs.powertoys.theme",
                "programs.powertoys.utilities.awake",
                "programs.powertoys.utilities (not listed)",
                "programs.powertoys.extraSettings[\"awake.properties.keepDisplayOn\"]",
                "programs.powertoys.extraSettings[\"general.enable_quick_access\"]",
            ]
        );
        let bad = PowerToys {
            enable: true,
            extra_settings: [("awake".to_string(), json!(1))].into(),
            ..Default::default()
        };
        assert!(resources(&bad, &mut packages, &mut out).is_err());
    }
}
