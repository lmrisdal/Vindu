//! The user-facing config file (`vindu.yaml`).
//!
//! These types are the single source of truth: they are deserialized from YAML
//! and also used to generate `schema.json` for editor autocomplete.
//!
//! A config can import other files. Each file is checked against these types
//! on its own, then all files are merged as plain YAML (see [`Merger`]) and the
//! result is deserialized once more.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};

pub use crate::settings::Settings;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    /// Other config files to merge into this one, relative to this file. A
    /// folder imports every `.yaml`/`.yml` file in it. Sections merge key by
    /// key; a setting given different values in two files is an error.
    /// A module file (one with a `module` key) adds its program to
    /// `programs` instead; a module on the web needs `url` and its `sha256`.
    #[serde(default)]
    pub imports: Vec<Import>,

    /// Apps to install, one map per package manager: `winget`, `msstore`
    /// (the Microsoft Store, through winget), `scoop` and `github`; and
    /// `appx`, app packages to remove.
    #[serde(default)]
    pub packages: crate::packages::Packages,

    /// Apps that vindu installs and configures, keyed by program. Each has
    /// `enable`: `true` installs the program and manages its settings,
    /// `false` uninstalls it.
    #[serde(default)]
    pub programs: crate::programs::Programs,

    /// Module files found among the imports, filled in by [`Config::load`].
    #[serde(skip)]
    #[schemars(skip)]
    pub modules: Vec<crate::modules::Source>,

    /// Windows settings.
    #[serde(default)]
    pub settings: Settings,

    /// Tweaks without a page in Settings: policies, boot and hardware
    /// behavior, classic menus. Most are machine-wide and need admin.
    #[serde(default)]
    pub tweaks: crate::tweaks::Tweaks,

    /// Windows services, keyed by service name (as `sc query` shows it, e.g.
    /// `DiagTrack`), with the startup type to set. Needs admin.
    #[serde(default)]
    pub services: BTreeMap<String, crate::services::StartupType>,

    /// Tasks in Task Scheduler that run a program as you, at sign-in or
    /// daily, keyed by task name (`\Folder\Name` for one in a folder).
    #[serde(default)]
    pub scheduled_tasks: BTreeMap<String, crate::scheduled_tasks::Task>,

    /// Files to write onto the machine, keyed by a name of your choice:
    /// a `target` path and its content, from a `source` file next to the
    /// config or inline `text`.
    #[serde(default)]
    pub files: BTreeMap<String, crate::files::File>,

    /// Raw registry values, for anything without an option in `settings`.
    /// Keyed by the value's path: the key path (`HKCU\...`, `HKLM\...` or
    /// `HKU\...`) and then the value name, such as
    /// `HKCU\Control Panel\Desktop\MenuShowDelay`; a path ending in `\` is
    /// the key's default value.
    /// A number is written as REG_DWORD, text as REG_SZ and a list of text as
    /// REG_MULTI_SZ. For any type, give its name and the data under it:
    /// `REG_DWORD`, `REG_QWORD`, `REG_SZ`, `REG_EXPAND_SZ`, `REG_MULTI_SZ` or
    /// `REG_BINARY` (hex bytes such as `01 00 ff`).
    #[serde(default)]
    pub registry: BTreeMap<String, RegistryData>,

    /// Windows Subsystem for Linux: installs WSL, its distros, and its
    /// settings.
    pub wsl: Option<crate::wsl::Wsl>,

    /// How `vindu media` installs Windows: the account, disk, edition and
    /// language Setup uses without asking. `plan` and `apply` ignore it.
    pub install: Option<crate::media::Install>,
}

/// A file or folder to import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Import {
    /// Path of a config file, module file or folder, relative to this file.
    Path(String),
    /// A module file on the web.
    Url(crate::modules::UrlSource),
}

/// A registry value with its type.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RegistryInput")]
pub enum RegistryData {
    Dword(u32),
    Qword(u64),
    String(String),
    ExpandString(String),
    MultiString(Vec<String>),
    Binary(Vec<u8>),
}

impl RegistryData {
    /// The type as Windows names it, and as written in the config.
    pub fn type_name(&self) -> &'static str {
        match self {
            RegistryData::Dword(_) => "REG_DWORD",
            RegistryData::Qword(_) => "REG_QWORD",
            RegistryData::String(_) => "REG_SZ",
            RegistryData::ExpandString(_) => "REG_EXPAND_SZ",
            RegistryData::MultiString(_) => "REG_MULTI_SZ",
            RegistryData::Binary(_) => "REG_BINARY",
        }
    }
}

impl fmt::Display for RegistryData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryData::Dword(n) => write!(f, "{n}"),
            RegistryData::Qword(n) => write!(f, "{n}"),
            RegistryData::String(s) | RegistryData::ExpandString(s) => write!(f, "\"{s}\""),
            RegistryData::MultiString(list) => {
                let items: Vec<String> = list.iter().map(|s| format!("\"{s}\"")).collect();
                write!(f, "[{}]", items.join(", "))
            }
            RegistryData::Binary(bytes) if bytes.is_empty() => write!(f, "(no bytes)"),
            RegistryData::Binary(bytes) => {
                let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
                write!(f, "{}", hex.join(" "))
            }
        }
    }
}

impl JsonSchema for RegistryData {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RegistryData".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        RegistryInput::json_schema(generator)
    }
}

/// A registry value as written in the config: a number, text or a list for
/// the common types, or the type's name with the data under it.
#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum RegistryInput {
    /// A number, written as REG_DWORD.
    Dword(#[schemars(with = "u32")] u64),
    /// Text, written as REG_SZ.
    String(String),
    /// A list of text, written as REG_MULTI_SZ.
    MultiString(Vec<String>),
    /// Any type: its name, with the data under it.
    Typed(RegistryTyped),
    /// Any other map, such as value names under a key path, for a clearer
    /// error than serde's.
    #[schemars(skip)]
    Map(BTreeMap<String, serde::de::IgnoredAny>),
    /// Anything else, for a clearer error than serde's.
    #[schemars(skip)]
    Invalid(serde::de::IgnoredAny),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
enum RegistryTyped {
    /// A whole number from 0 to 4294967295.
    #[serde(rename = "REG_DWORD")]
    Dword(u32),
    /// A whole number from 0 to 18446744073709551615.
    #[serde(rename = "REG_QWORD")]
    Qword(u64),
    /// Text.
    #[serde(rename = "REG_SZ")]
    String(String),
    /// Text where `%VARIABLES%` are expanded when it is read, such as
    /// `%USERPROFILE%\bin`.
    #[serde(rename = "REG_EXPAND_SZ")]
    ExpandString(String),
    /// A list of text.
    #[serde(rename = "REG_MULTI_SZ")]
    MultiString(Vec<String>),
    /// Bytes in hex, such as `01 00 ff`. Spaces and commas between bytes
    /// are optional.
    #[serde(rename = "REG_BINARY")]
    Binary(String),
}

impl TryFrom<RegistryInput> for RegistryData {
    type Error = String;

    fn try_from(input: RegistryInput) -> Result<Self, String> {
        Ok(match input {
            RegistryInput::Dword(n) => RegistryData::Dword(u32::try_from(n).map_err(|_| {
                format!("{n} is too large for a REG_DWORD; give it as REG_QWORD: {n}")
            })?),
            RegistryInput::Typed(RegistryTyped::Dword(n)) => RegistryData::Dword(n),
            RegistryInput::String(s) | RegistryInput::Typed(RegistryTyped::String(s)) => {
                RegistryData::String(s)
            }
            RegistryInput::MultiString(list)
            | RegistryInput::Typed(RegistryTyped::MultiString(list)) => {
                RegistryData::MultiString(list)
            }
            RegistryInput::Typed(RegistryTyped::Qword(n)) => RegistryData::Qword(n),
            RegistryInput::Typed(RegistryTyped::ExpandString(s)) => RegistryData::ExpandString(s),
            RegistryInput::Typed(RegistryTyped::Binary(hex)) => {
                RegistryData::Binary(parse_hex(&hex)?)
            }
            RegistryInput::Map(map) if !map.keys().all(|k| k.starts_with("REG_")) => {
                return Err(
                    "each registry entry is one value, with the value name at the end \
                     of its path, such as HKCU\\Control Panel\\Desktop\\MenuShowDelay: \"100\""
                        .into(),
                );
            }
            RegistryInput::Map(_) | RegistryInput::Invalid(_) => {
                return Err(
                    "a registry value is a number from 0 to 4294967295, text, a list of \
                     text, or one of REG_DWORD, REG_QWORD, REG_SZ, REG_EXPAND_SZ, REG_MULTI_SZ \
                     or REG_BINARY with the data under it (REG_BINARY as hex text, such as \
                     \"01 00 ff\")"
                        .into(),
                );
            }
        })
    }
}

/// Bytes from hex such as `01 00 ff`, `01,00,ff` or `0100ff`.
fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for part in text.split(|c: char| c == ',' || c.is_whitespace()) {
        if part.len() % 2 != 0 || !part.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "binary value '{text}' is not hex bytes such as \"01 00 ff\" (each byte is two digits)"
            ));
        }
        for pair in part.as_bytes().chunks(2) {
            let pair = std::str::from_utf8(pair).expect("hex digits are ASCII");
            bytes.push(u8::from_str_radix(pair, 16).expect("checked hex digits"));
        }
    }
    Ok(bytes)
}

impl Config {
    /// Loads `path` and everything it imports, merged into one config.
    pub fn load(path: &Path) -> Result<Config> {
        let mut loader = Loader::default();
        loader.load(path)?;
        let conflicts = &loader.merger.conflicts;
        if !conflicts.is_empty() {
            bail!("conflicting settings:\n  {}", conflicts.join("\n  "));
        }
        let mut config =
            Self::from_value(Value::Mapping(loader.merged)).context("invalid merged config")?;
        config.modules = loader.modules;
        Ok(config)
    }

    /// Deserializes a merged config, keeping the `settings` tree as written.
    fn from_value(value: Value) -> Result<Config> {
        let yaml = value.get("settings").cloned().unwrap_or_default();
        let tweaks = value.get("tweaks").cloned().unwrap_or_default();
        let mut config: Config = serde_norway::from_value(value)?;
        config.settings.yaml = yaml;
        config.tweaks.yaml = tweaks;
        Ok(config)
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Config> {
        Self::from_value(parse_value(text)?)
    }
}

/// Parses YAML text, treating an empty file (or only comments) as `{}`.
fn parse_value(text: &str) -> Result<Value> {
    let value: Value = serde_norway::from_str(text)?;
    Ok(match value {
        Value::Null => Value::Mapping(Mapping::new()),
        other => other,
    })
}

/// Follows `imports` depth first and merges each file into `merged`, imports
/// before the file that imports them.
#[derive(Default)]
struct Loader {
    merged: Mapping,
    merger: Merger,
    /// Module files among the imports, in import order.
    modules: Vec<crate::modules::Source>,
    /// Canonical paths already merged; a file imported twice is loaded once.
    loaded: HashSet<PathBuf>,
    /// Files currently being loaded (canonical, as written), to catch cycles.
    stack: Vec<(PathBuf, PathBuf)>,
}

impl Loader {
    fn load(&mut self, path: &Path) -> Result<()> {
        let key = std::fs::canonicalize(path)
            .with_context(|| format!("could not read config file {}", path.display()))?;
        if let Some(start) = self.stack.iter().position(|(k, _)| *k == key) {
            let chain: Vec<String> = self.stack[start..]
                .iter()
                .map(|(_, p)| p.display().to_string())
                .chain([path.display().to_string()])
                .collect();
            bail!("import cycle: {}", chain.join(" -> "));
        }
        if !self.loaded.insert(key.clone()) {
            return Ok(());
        }

        if path.is_dir() {
            for file in yaml_files(path)? {
                self.load(&file)?;
            }
            return Ok(());
        }

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read config file {}", path.display()))?;
        let invalid = || format!("invalid config in {}", path.display());
        let value = parse_value(&text).with_context(invalid)?;
        if crate::modules::is_module(&value) {
            // Checked when modules are loaded, which may download others.
            self.modules
                .push(crate::modules::Source::Path(path.to_path_buf()));
            return Ok(());
        }
        // Check the file on its own first, so errors name the file. Parse the
        // text rather than `value` so errors keep the key and line number.
        let config: Config = if value == Value::Mapping(Mapping::new()) {
            Config::default()
        } else {
            serde_norway::from_str(&text).with_context(invalid)?
        };
        let Value::Mapping(mut map) = value else {
            bail!("{}: expected a mapping at the top level", invalid());
        };
        map.remove("imports");

        let base = path.parent().unwrap_or(Path::new(""));
        resolve_script_paths(&mut map, base);
        resolve_file_paths(&mut map, base);
        self.stack.push((key, path.to_path_buf()));
        for import in &config.imports {
            match import {
                // Windows paths: keep separators consistent in messages.
                Import::Path(import) => self
                    .load(&base.join(import.replace('/', "\\")))
                    .with_context(|| format!("in imports of {}", path.display()))?,
                Import::Url(url) => {
                    let source = crate::modules::Source::Url(url.clone());
                    if !self.modules.contains(&source) {
                        self.modules.push(source);
                    }
                }
            }
        }
        self.stack.pop();

        self.merger
            .merge_map(&mut self.merged, map, &mut Vec::new(), path);
        Ok(())
    }
}

/// Merges config files as plain YAML: mappings merge key by key (ignoring
/// case), lists are joined, and equal values are fine. Two different values
/// for the same key are a conflict naming both files.
#[derive(Default)]
struct Merger {
    /// Which file first set each key, by lowercased path.
    origins: HashMap<Vec<String>, PathBuf>,
    conflicts: Vec<String>,
}

impl Merger {
    fn merge_map(&mut self, dst: &mut Mapping, src: Mapping, at: &mut Vec<String>, file: &Path) {
        for (key, value) in src {
            let key = normalize_key(at, key);
            let name = key_text(&key);
            let existing = dst
                .keys()
                .find(|k| key_text(k).eq_ignore_ascii_case(&name))
                .cloned();
            at.push(name);
            match existing {
                Some(existing) => {
                    let slot = dst.get_mut(&existing).expect("key was just found");
                    self.merge_value(slot, value, at, file);
                }
                None => {
                    self.origins.insert(lowercase(at), file.to_path_buf());
                    let value = match value {
                        // Merge into an empty map so duplicate keys inside
                        // this one file are caught too.
                        Value::Mapping(inner) => {
                            let mut fresh = Mapping::new();
                            self.merge_map(&mut fresh, inner, at, file);
                            Value::Mapping(fresh)
                        }
                        other => other,
                    };
                    dst.insert(key, value);
                }
            }
            at.pop();
        }
    }

    fn merge_value(&mut self, dst: &mut Value, src: Value, at: &mut Vec<String>, file: &Path) {
        match (dst, src) {
            (Value::Mapping(d), Value::Mapping(s)) => self.merge_map(d, s, at, file),
            (Value::Sequence(d), Value::Sequence(s)) => {
                for item in s {
                    if !d.contains(&item) {
                        d.push(item);
                    }
                }
            }
            (d, s) if *d == s => {}
            (d, s) => {
                let first = self.origin(at);
                self.conflicts.push(format!(
                    "{}: {} in {first}, but {} in {}",
                    show_path(at),
                    show_value(d),
                    show_value(&s),
                    file.display()
                ));
            }
        }
    }

    /// The file that first set `at`, or the nearest parent that was set.
    fn origin(&self, at: &[String]) -> String {
        let at = lowercase(at);
        (0..=at.len())
            .rev()
            .find_map(|n| self.origins.get(&at[..n]))
            .map_or_else(
                || "an earlier file".to_string(),
                |p| p.display().to_string(),
            )
    }
}

/// Script paths under `wsl.distros.<distro>.scripts` are relative to the file
/// that lists them; make them relative to `base` (that file's folder) before
/// the files are merged and that is lost. A value with more than one line is
/// the script itself, not a path.
fn resolve_script_paths(map: &mut Mapping, base: &Path) {
    let Some(Value::Mapping(wsl)) = map.get_mut("wsl") else {
        return;
    };
    let Some(Value::Mapping(distros)) = wsl.get_mut("distros") else {
        return;
    };
    for (_, distro) in distros.iter_mut() {
        let Value::Mapping(distro) = distro else {
            continue;
        };
        let Some(Value::Mapping(scripts)) = distro.get_mut("scripts") else {
            continue;
        };
        for (_, script) in scripts.iter_mut() {
            let path = match script {
                Value::String(text) if text.contains('\n') => continue,
                Value::String(path) => path,
                Value::Mapping(options) => match options.get_mut("path") {
                    Some(Value::String(path)) => path,
                    _ => continue,
                },
                _ => continue,
            };
            *path = base.join(path.replace('/', "\\")).display().to_string();
        }
    }
}

/// Makes the `source` paths in `files` absolute, so they stay right after
/// merging.
fn resolve_file_paths(map: &mut Mapping, base: &Path) {
    let Some(Value::Mapping(files)) = map.get_mut("files") else {
        return;
    };
    for (_, file) in files.iter_mut() {
        if let Value::Mapping(file) = file
            && let Some(Value::String(path)) = file.get_mut("source")
        {
            *path = base.join(path.replace('/', "\\")).display().to_string();
        }
    }
}

/// Registry value paths are compared in one spelling, so
/// `HKEY_CURRENT_USER\X\Y` and `HKCU\X\Y` merge. Invalid paths are left alone and reported later.
fn normalize_key(at: &[String], key: Value) -> Value {
    if let ([section], Value::String(path)) = (at, &key)
        && section == "registry"
        && let Ok((key_path, name)) = crate::registry::split_value_path(path)
        && let Ok((hive, rest)) = crate::registry::parse_path(key_path)
    {
        return Value::String(format!("{}\\{rest}\\{name}", hive.short()));
    }
    key
}

fn key_text(key: &Value) -> String {
    match key {
        Value::String(s) => s.clone(),
        other => show_value(other),
    }
}

fn lowercase(at: &[String]) -> Vec<String> {
    at.iter().map(|s| s.to_lowercase()).collect()
}

fn show_value(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("{value:?}"))
}

/// `settings.mouse.acceleration`, `packages.winget["Git.Git"]`, `registry["HKCU\X"].Y`.
fn show_path(at: &[String]) -> String {
    let mut out = String::new();
    for segment in at {
        let plain = !segment.is_empty()
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain {
            out.push_str(&format!("[\"{segment}\"]"));
        } else {
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(segment);
        }
    }
    out
}

/// The `.yaml`/`.yml` files directly in `dir`, sorted by name.
fn yaml_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)
        .with_context(|| format!("could not read config folder {}", dir.display()))?
    {
        let path = entry?.path();
        let is_yaml = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"));
        if is_yaml && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

pub fn json_schema() -> String {
    let schema = schemars::schema_for!(Config);
    serde_json::to_string_pretty(&schema).expect("schema serializes")
}

/// The JSON schema with the programs of imported modules added under `programs`,
/// which then allows no others.
pub fn json_schema_with(modules: &BTreeMap<String, crate::modules::Loaded>) -> String {
    let mut schema =
        serde_json::to_value(schemars::schema_for!(Config)).expect("schema serializes");
    let programs = &mut schema["$defs"]["Programs"];
    for (name, loaded) in modules {
        programs["properties"][name] = loaded.module.json_schema();
    }
    programs["additionalProperties"] = false.into();
    serde_json::to_string_pretty(&schema).expect("schema serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::{Bucket, WingetApp, WingetOptions};
    use crate::settings::explorer::LaunchTo;
    use crate::wsl::ScriptSource;

    #[test]
    fn parses_full_example() {
        let cfg = Config::parse(
            r#"
packages:
  winget:
    Git.Git: true
    Valve.Steam: false
    Blizzard.BattleNet:
      enable: true
      args: [--location, 'D:\Games\Battle.net']
  msstore:
    9PFXXSHC64H3: true
  scoop:
    enable: true
    buckets:
      extras: true
      mine: https://github.com/example/bucket
    apps:
      extras/vlc: true
settings:
  mouse:
    acceleration: false
  explorer:
    showFileExtensions: true
    launchTo: thisPc
registry:
  'HKCU\Software\Test\Num': 1
  'HKCU\Software\Test\Text': "no"
"#,
        )
        .unwrap();

        let packages = &cfg.packages;
        assert_eq!(packages.winget["Git.Git"], WingetApp::Enabled(true));
        assert!(!packages.winget["Valve.Steam"].enable());
        assert_eq!(
            packages.winget["Blizzard.BattleNet"],
            WingetApp::Options(WingetOptions {
                enable: true,
                args: vec!["--location".into(), r"D:\Games\Battle.net".into()],
            })
        );
        assert!(packages.msstore["9PFXXSHC64H3"]);
        let scoop = packages.scoop.as_ref().unwrap();
        assert!(scoop.enable);
        assert_eq!(scoop.buckets["extras"], Bucket::Known(true));
        assert_eq!(
            scoop.buckets["mine"],
            Bucket::Url("https://github.com/example/bucket".into())
        );
        assert!(scoop.apps["extras/vlc"]);
        // enable is required once there is a scoop section.
        assert!(Config::parse("packages:\n  scoop:\n    apps: { git: true }\n").is_err());
        assert_eq!(cfg.settings.mouse.unwrap().acceleration, Some(false));
        assert_eq!(
            cfg.registry[r"HKCU\Software\Test\Num"],
            RegistryData::Dword(1)
        );
        assert_eq!(
            cfg.registry[r"HKCU\Software\Test\Text"],
            RegistryData::String("no".into())
        );
    }

    #[test]
    fn parses_registry_types() {
        let cfg = Config::parse(
            r#"
registry:
  HKCU\Software\Test\List: [a, b]
  HKCU\Software\Test\Big:
    REG_QWORD: 5000000000
  HKCU\Software\Test\Path:
    REG_EXPAND_SZ: '%USERPROFILE%\bin'
  HKCU\Software\Test\Commas:
    REG_BINARY: 01,00,FF
  HKCU\Software\Test\Spaces:
    REG_BINARY: 0100 ff
  HKCU\Software\Test\Empty:
    REG_BINARY: ""
  HKCU\Software\Test\Num:
    REG_DWORD: 7
  HKCU\Software\Test\Text:
    REG_SZ: "1"
  HKCU\Software\Test\Multi:
    REG_MULTI_SZ: []
  HKCU\Software\Test\: default
"#,
        )
        .unwrap();
        let value = |name: &str| &cfg.registry[&format!(r"HKCU\Software\Test\{name}")];
        assert_eq!(
            value("List"),
            &RegistryData::MultiString(vec!["a".into(), "b".into()])
        );
        assert_eq!(value("Big"), &RegistryData::Qword(5_000_000_000));
        assert_eq!(
            value("Path"),
            &RegistryData::ExpandString(r"%USERPROFILE%\bin".into())
        );
        assert_eq!(value("Commas"), &RegistryData::Binary(vec![1, 0, 255]));
        assert_eq!(value("Spaces"), &RegistryData::Binary(vec![1, 0, 255]));
        assert_eq!(value("Empty"), &RegistryData::Binary(vec![]));
        assert_eq!(value("Num"), &RegistryData::Dword(7));
        assert_eq!(value("Text"), &RegistryData::String("1".into()));
        assert_eq!(value("Multi"), &RegistryData::MultiString(vec![]));
        assert_eq!(value(""), &RegistryData::String("default".into()));
        assert_eq!(value("Spaces").to_string(), "01 00 ff");
        assert_eq!(value("List").to_string(), r#"["a", "b"]"#);

        for (bad, message) in [
            ("{ REG_BINARY: '1 00' }", "not hex bytes"),
            ("{ REG_BINARY: zz }", "not hex bytes"),
            ("{ REG_QWORD: 1, REG_DWORD: 1 }", "one of REG_DWORD"),
            ("{ REG_FLOAT: 1 }", "one of REG_DWORD"),
            ("{ REG_DWORD: -1 }", "one of REG_DWORD"),
            ("5000000000", "give it as REG_QWORD"),
            ("-1", "one of REG_DWORD"),
            ("{ X: 1 }", "value name at the end"),
        ] {
            let yaml = format!("registry:\n  'HKCU\\Software\\T\\X': {bad}\n");
            let err = format!("{:#}", Config::parse(&yaml).unwrap_err());
            assert!(err.contains(message), "{bad}: {err}");
        }
    }

    #[test]
    fn rejects_unknown_options() {
        assert!(Config::parse("settings:\n  mouse:\n    acceleraton: false\n").is_err());
        assert!(Config::parse("mouse:\n  acceleration: false\n").is_err());
        // Packages are grouped by package manager.
        assert!(Config::parse("packages:\n  Git.Git: true\n").is_err());
        assert!(Config::parse("packages:\n  winget:\n    Git.Git: yes please\n").is_err());
        assert!(
            Config::parse("packages:\n  winget:\n    Git.Git: { enable: true, arg: x }\n").is_err()
        );
        // The object form needs `enable`.
        assert!(Config::parse("packages:\n  winget:\n    Git.Git: { args: [-e] }\n").is_err());
    }

    #[test]
    fn empty_config_is_valid() {
        assert!(Config::parse("{}").unwrap().packages.winget.is_empty());
        assert!(Config::parse("# only a comment\n").is_ok());
    }

    /// A fresh temp folder with the given files written into it.
    fn temp_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vindu-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    fn load_err(path: &Path) -> String {
        format!("{:#}", Config::load(path).unwrap_err())
    }

    #[test]
    fn imports_merge_files_and_folders() {
        let dir = temp_dir(
            "merge",
            &[
                (
                    "vindu.yaml",
                    "imports: [apps/dev.yaml, desktop, shared.yaml]\n\
                     packages: { winget: { Git.Git: true } }\n\
                     settings: { explorer: { showHidden: true } }\n",
                ),
                (
                    "apps/dev.yaml",
                    "imports: [../shared.yaml]\n\
                     packages: { winget: { git.git: true, Microsoft.VisualStudioCode: true } }\n",
                ),
                (
                    "desktop/a.yaml",
                    "settings: { explorer: { launchTo: thisPc } }\n",
                ),
                (
                    "desktop/b.yml",
                    "settings: { mouse: { acceleration: false } }\n",
                ),
                ("desktop/notes.txt", "not yaml"),
                ("desktop/empty.yaml", "# nothing yet\n"),
                (
                    "shared.yaml",
                    "registry: { 'HKEY_CURRENT_USER\\Software\\Test\\X': 1 }\n",
                ),
            ],
        );
        let cfg = Config::load(&dir.join("vindu.yaml")).unwrap();

        let ids: Vec<&str> = cfg.packages.winget.keys().map(String::as_str).collect();
        assert_eq!(ids, ["Microsoft.VisualStudioCode", "git.git"]);
        assert_eq!(
            cfg.registry[r"HKCU\Software\Test\X"],
            RegistryData::Dword(1)
        );
        assert_eq!(cfg.settings.mouse.unwrap().acceleration, Some(false));
        let explorer = cfg.settings.explorer.unwrap();
        assert_eq!(explorer.show_hidden, Some(true));
        assert_eq!(explorer.launch_to, Some(LaunchTo::ThisPc));
    }

    #[test]
    fn script_paths_are_relative_to_their_file() {
        let dir = temp_dir(
            "scripts",
            &[
                (
                    "vindu.yaml",
                    "imports: [wsl/dev.yaml]\n\
                     wsl: { distros: { Debian: { scripts: { a: setup.sh, c: \"echo\\nhi\" } } } }\n",
                ),
                (
                    "wsl/dev.yaml",
                    "wsl: { distros: { Debian: { scripts: { b: { path: rust.sh, user: root } } } } }\n",
                ),
            ],
        );
        let cfg = Config::load(&dir.join("vindu.yaml")).unwrap();
        let scripts = &cfg.wsl.unwrap().distros["Debian"].0.scripts;
        let file = |p: std::path::PathBuf| ScriptSource::File(p.display().to_string());
        assert_eq!(scripts["a"].source().unwrap(), file(dir.join("setup.sh")));
        assert_eq!(
            scripts["b"].source().unwrap(),
            file(dir.join("wsl").join("rust.sh"))
        );
        assert_eq!(
            scripts["c"].source().unwrap(),
            ScriptSource::Inline("echo\nhi".into())
        );
    }

    #[test]
    fn file_sources_are_relative_to_their_file() {
        let dir = temp_dir(
            "files",
            &[
                ("vindu.yaml", "imports: [fan/fan.yaml]\n"),
                (
                    "fan/fan.yaml",
                    "files: { fan: { enable: true, target: 'C:\\Fan\\a.json', source: configs/a.json } }\n",
                ),
            ],
        );
        let cfg = Config::load(&dir.join("vindu.yaml")).unwrap();
        assert_eq!(
            cfg.files["fan"].source.as_deref().unwrap(),
            dir.join("fan")
                .join(r"configs\a.json")
                .display()
                .to_string()
        );
    }

    #[test]
    fn registry_hive_spellings_merge() {
        let dir = temp_dir(
            "hives",
            &[
                (
                    "a.yaml",
                    "imports: [b.yaml]\nregistry: { 'HKCU\\Software\\T\\X': 1 }\n",
                ),
                (
                    "b.yaml",
                    "registry: { 'HKEY_CURRENT_USER\\Software\\T\\X': 2 }\n",
                ),
            ],
        );
        let err = load_err(&dir.join("a.yaml"));
        assert!(
            err.contains(r#"registry["HKCU\Software\T\X"]: 2 in"#),
            "{err}"
        );
    }

    #[test]
    fn conflicting_values_name_both_files() {
        let dir = temp_dir(
            "conflict",
            &[
                (
                    "vindu.yaml",
                    "imports: [other.yaml]\n\
                     settings: { mouse: { acceleration: true } }\n\
                     packages: { winget: { Git.Git: true } }\n",
                ),
                (
                    "other.yaml",
                    "settings: { mouse: { acceleration: false } }\n\
                     packages: { winget: { Git.Git: false } }\n",
                ),
            ],
        );
        let err = load_err(&dir.join("vindu.yaml"));
        assert!(
            err.contains("settings.mouse.acceleration: false in"),
            "{err}"
        );
        assert!(
            err.contains(r#"packages.winget["Git.Git"]: false in"#),
            "{err}"
        );
        assert!(
            err.contains("other.yaml") && err.contains("vindu.yaml"),
            "{err}"
        );
    }

    #[test]
    fn same_value_in_two_files_is_fine() {
        let dir = temp_dir(
            "same",
            &[
                (
                    "vindu.yaml",
                    "imports: [other.yaml]\nsettings: { mouse: { acceleration: false } }\n",
                ),
                (
                    "other.yaml",
                    "settings: { mouse: { acceleration: false } }\n",
                ),
            ],
        );
        assert!(Config::load(&dir.join("vindu.yaml")).is_ok());
    }

    #[test]
    fn import_cycles_are_errors() {
        let dir = temp_dir(
            "cycle",
            &[
                ("a.yaml", "imports: [b.yaml]\n"),
                ("b.yaml", "imports: [a.yaml]\n"),
            ],
        );
        assert!(load_err(&dir.join("a.yaml")).contains("import cycle"));
    }

    #[test]
    fn errors_name_the_imported_file() {
        let dir = temp_dir(
            "typo",
            &[
                ("vindu.yaml", "imports: [other.yaml]\n"),
                (
                    "other.yaml",
                    "settings: { mouse: { acceleraton: false } }\n",
                ),
            ],
        );
        let err = load_err(&dir.join("vindu.yaml"));
        assert!(
            err.contains("invalid config in") && err.contains("other.yaml"),
            "{err}"
        );
    }

    #[test]
    fn imports_tell_modules_from_configs() {
        let dir = temp_dir(
            "modules",
            &[
                (
                    "vindu.yaml",
                    "imports: [tool.yaml, more, { url: 'https://example.com/web.yaml', sha256: '' }]\n\
                     programs: { tool: { enable: true } }\n",
                ),
                ("tool.yaml", "module: tool\npackage: winget:Acme.Tool\n"),
                ("more/other.yaml", "module: other\n"),
                (
                    "more/config.yaml",
                    "settings: { mouse: { acceleration: false } }\n",
                ),
            ],
        );
        let cfg = Config::load(&dir.join("vindu.yaml")).unwrap();
        assert_eq!(cfg.settings.mouse.unwrap().acceleration, Some(false));
        assert_eq!(cfg.modules.len(), 3);
        let local: Vec<_> = cfg.modules[..2]
            .iter()
            .filter_map(|m| match m {
                crate::modules::Source::Path(p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        let loaded = crate::modules::load(&cfg.modules[..2], &crate::programs::built_in()).unwrap();
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["other", "tool"]);
        assert_eq!(local[0], dir.join("tool.yaml"));
        assert!(matches!(
            &cfg.modules[2],
            crate::modules::Source::Url(u) if u.url == "https://example.com/web.yaml"
        ));
    }

    #[test]
    fn module_problems_are_errors() {
        let dir = temp_dir(
            "module-errors",
            &[
                ("vindu.yaml", "imports: [a.yaml, b.yaml, git.yaml]\n"),
                ("a.yaml", "module: tool\n"),
                ("b.yaml", "module: Tool\n"),
                ("git.yaml", "module: git\n"),
                ("old.yaml", "modules: { tool: a.yaml }\n"),
                ("mixed.yaml", "module: tool\nsettings: {}\n"),
            ],
        );
        let load = |files: &[&str]| {
            let sources: Vec<_> = files
                .iter()
                .map(|f| crate::modules::Source::Path(dir.join(f)))
                .collect();
            let err = crate::modules::load(&sources, &crate::programs::built_in())
                .err()
                .expect("an error");
            format!("{err:#}")
        };
        assert!(load(&["a.yaml", "b.yaml"]).contains("also defined"));
        assert!(load(&["git.yaml"]).contains("built-in program"));
        assert!(load(&["mixed.yaml"]).contains("unknown field `settings`"));
        // The old `modules` section is gone.
        assert!(load_err(&dir.join("old.yaml")).contains("unknown field `modules`"));
    }

    #[test]
    fn paths_display_readably() {
        let at = |s: &[&str]| show_path(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            at(&["settings", "mouse", "acceleration"]),
            "settings.mouse.acceleration"
        );
        assert_eq!(
            at(&["packages", "winget", "Git.Git"]),
            r#"packages.winget["Git.Git"]"#
        );
    }
}
