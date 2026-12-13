//! Programs defined in YAML module files instead of in vindu, imported by
//! the config like any other file and set up under `programs.<name>` like
//! the built-in ones. A module file is told apart from a config file by its
//! `module` key, the program's name.
//!
//! A module gives the program's package, the options it takes, and the
//! resources those options turn into: registry values, keys in JSON and INI
//! files, whole files, and PowerShell commands as a last resort. Strings in
//! resources can use `${option}`, `${package.dir}` and `${env:NAME}`.
//!
//! An option left out of the program's config isn't managed: anything that
//! uses it is skipped. A resource with `if: <boolean option>` is applied
//! when the option is `true` and undone (value deleted, key removed, file
//! deleted, `undo` run) when it is `false`.
//!
//! A module from a URL must give its SHA-256. It is downloaded once and
//! kept in `%LOCALAPPDATA%\vindu\modules\<sha256>.yaml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};

use crate::config::RegistryData;
use crate::formats::ini;
use crate::formats::jsonc;
use crate::packages::{Spec, Wanted, github, scoop};
use crate::programs::Package;
use crate::registry::{RegistryAbsent, RegistryValue};
use crate::resource::{Context, Effect, Resource, Status};

/// Where a module file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A module file imported by path.
    Path(PathBuf),
    /// A module file on the web.
    Url(UrlSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UrlSource {
    /// `https://` URL of the module file.
    pub url: String,
    /// The file's SHA-256, so it can't change without you noticing. Leave
    /// it empty to have vindu say what it is.
    pub sha256: String,
}

/// A module file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Module {
    /// The program's name under `programs`.
    pub module: String,
    /// What the program is.
    pub description: Option<String>,
    /// The package to install the program from, unless the config gives
    /// another; `none` or left out for no package.
    pub package: Option<Package>,
    /// Other packages the program needs, installed with it.
    #[serde(default)]
    pub requires: Vec<Package>,
    /// The options `programs.<name>` takes besides `enable` and `package`.
    #[serde(default)]
    pub options: BTreeMap<String, OptionDef>,
    /// What the options turn into.
    #[serde(default)]
    pub resources: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionDef {
    #[serde(rename = "type")]
    pub kind: OptionType,
    pub description: Option<String>,
    pub example: Option<Value>,
    /// The values an `enum` option takes.
    #[serde(default)]
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionType {
    Boolean,
    String,
    Integer,
    Enum,
    Map,
}

/// One resource: exactly one of `registry`, `json`, `ini`, `file` or `run`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// A boolean option: `true` applies the resource, `false` undoes it,
    /// unset leaves it alone.
    #[serde(rename = "if")]
    pub when: Option<String>,
    /// Registry values, by key path, then value name.
    pub registry: Option<BTreeMap<String, BTreeMap<String, Value>>>,
    /// A JSON (or JSON with comments) file to set keys in, with `set`.
    pub json: Option<String>,
    /// An INI file to set keys in, with `set` (by section, then key).
    pub ini: Option<String>,
    /// Keys to set in `json` or `ini`.
    pub set: Option<Mapping>,
    /// A file to write, with `content`.
    pub file: Option<String>,
    pub content: Option<String>,
    /// PowerShell commands.
    pub run: Option<Run>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// Whether the change is already made: passes when it outputs `True`,
    /// fails when it outputs `False`, and otherwise passes when it doesn't
    /// fail.
    pub check: String,
    /// Makes the change.
    pub apply: String,
    /// Undoes it, for `if` set to `false`.
    pub undo: Option<String>,
    /// The commands need administrator rights.
    #[serde(default)]
    pub admin: bool,
}

/// A module, loaded and checked.
pub struct Loaded {
    pub module: Module,
    /// Where it came from, for messages.
    pub origin: String,
}

impl Module {
    /// The JSON schema of `programs.<name>` for this module.
    pub fn json_schema(&self) -> serde_json::Value {
        let mut properties = serde_json::Map::new();
        properties.insert(
            "enable".into(),
            serde_json::json!({
                "description": "`true` installs the program and manages its options, `false` uninstalls it.",
                "type": "boolean"
            }),
        );
        properties.insert(
            "package".into(),
            serde_json::json!({ "$ref": "#/$defs/Package" }),
        );
        for (name, option) in &self.options {
            let mut schema = match option.kind {
                OptionType::Boolean => serde_json::json!({ "type": "boolean" }),
                OptionType::String => serde_json::json!({ "type": "string" }),
                OptionType::Integer => serde_json::json!({ "type": "integer" }),
                OptionType::Enum => serde_json::json!({ "enum": option.values }),
                OptionType::Map => serde_json::json!({ "type": "object" }),
            };
            if let Some(description) = &option.description {
                schema["description"] = description.clone().into();
            }
            if let Some(example) = &option.example
                && let Ok(example) = serde_json::to_value(example)
            {
                schema["examples"] = serde_json::json!([example]);
            }
            properties.insert(name.clone(), schema);
        }
        let mut schema = serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": ["enable"],
            "additionalProperties": false
        });
        if let Some(description) = &self.description {
            schema["description"] = description.clone().into();
        }
        schema
    }
}

/// Whether a parsed YAML file is a module rather than a config file: it
/// has a `module` key.
pub fn is_module(value: &Value) -> bool {
    value.get("module").is_some()
}

/// Loads and checks the modules a config imports, by program name. Two
/// modules can't define the same program, nor a built-in one.
pub fn load(sources: &[Source], built_in: &[String]) -> Result<BTreeMap<String, Loaded>> {
    let mut out: BTreeMap<String, Loaded> = BTreeMap::new();
    for source in sources {
        let (text, origin) = match source {
            Source::Path(path) => (read_module(path)?, path.display().to_string()),
            Source::Url(url) => (fetch(url)?, url.url.clone()),
        };
        let invalid = || format!("invalid module {origin}");
        let value: Value = serde_norway::from_str(&text).with_context(invalid)?;
        if !is_module(&value) {
            bail!(
                "{origin} is not a module (it has no `module` key); only modules can be imported from a URL"
            );
        }
        let module: Module = serde_norway::from_str(&text).with_context(invalid)?;
        check_module(&module).with_context(invalid)?;
        let name = &module.module;
        if built_in.iter().any(|b| b.eq_ignore_ascii_case(name)) {
            bail!("{origin}: `{name}` is a built-in program; give the module another name");
        }
        if let Some((other, loaded)) = out.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            bail!(
                "{origin}: program `{other}` is also defined by the module {}",
                loaded.origin
            );
        }
        out.insert(name.clone(), Loaded { module, origin });
    }
    Ok(out)
}

fn read_module(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))
}

/// The text of a module from the web, from the cache or downloaded.
fn fetch(source: &UrlSource) -> Result<String> {
    let wanted = source.sha256.trim().to_lowercase();
    let dir = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    let cache = PathBuf::from(dir).join(r"vindu\modules");
    let cached = cache.join(format!("{wanted}.yaml"));
    if !wanted.is_empty()
        && let Ok(data) = std::fs::read(&cached)
        && crate::http::sha256(&data)? == wanted
    {
        return String::from_utf8(data).context("the module is not UTF-8 text");
    }
    let response = crate::http::get(&source.url, &[])?;
    if response.status != 200 {
        bail!("could not download {}: {}", source.url, response.status);
    }
    let actual = crate::http::sha256(&response.body)?;
    if wanted.is_empty() {
        bail!(
            "{} has sha256 {actual}; read it, then add `sha256: {actual}`",
            source.url
        );
    }
    if actual != wanted {
        bail!(
            "{} has sha256 {actual}, expected {wanted}; read the new version, then update `sha256`",
            source.url
        );
    }
    std::fs::create_dir_all(&cache)?;
    std::fs::write(&cached, &response.body)
        .with_context(|| format!("could not write {}", cached.display()))?;
    String::from_utf8(response.body).context("the module is not UTF-8 text")
}

/// The `${...}` names in `text`.
fn variables(text: &str) -> Result<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let Some(len) = rest[start + 2..].find('}') else {
            bail!("unclosed `${{` in {text:?}");
        };
        out.push(rest[start + 2..start + 2 + len].trim());
        rest = &rest[start + 3 + len..];
    }
    Ok(out)
}

/// Every string in a YAML value, keys included.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Sequence(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Mapping(map) => {
            for (k, v) in map {
                strings(k, out);
                strings(v, out);
            }
        }
        Value::Tagged(tagged) => strings(&tagged.value, out),
        _ => {}
    }
}

fn check_module(module: &Module) -> Result<()> {
    if module.module.trim().is_empty() {
        bail!("`module` needs the program's name");
    }
    for (name, option) in &module.options {
        if name == "enable" || name == "package" {
            bail!("options: `{name}` is given by vindu; use another name");
        }
        match option.kind {
            OptionType::Enum if option.values.is_empty() => {
                bail!("options.{name}: an enum needs `values`")
            }
            OptionType::Enum => {}
            _ if !option.values.is_empty() => {
                bail!("options.{name}: only an enum has `values`")
            }
            _ => {}
        }
    }
    if module.requires.contains(&Package::None) {
        bail!("requires: `none` is not a package");
    }
    for (i, entry) in module.resources.iter().enumerate() {
        check_entry(module, entry).with_context(|| format!("resources[{i}]"))?;
    }
    Ok(())
}

fn check_entry(module: &Module, entry: &Entry) -> Result<()> {
    let kinds = [
        entry.registry.is_some(),
        entry.json.is_some(),
        entry.ini.is_some(),
        entry.file.is_some(),
        entry.run.is_some(),
    ];
    if kinds.iter().filter(|k| **k).count() != 1 {
        bail!("needs exactly one of registry, json, ini, file or run");
    }
    let edits_keys = entry.json.is_some() || entry.ini.is_some();
    match (edits_keys, &entry.set) {
        (true, None) => bail!("json and ini need `set`"),
        (false, Some(_)) => bail!("only json and ini take `set`"),
        _ => {}
    }
    match (entry.file.is_some(), &entry.content) {
        (true, None) => bail!("file needs `content`"),
        (false, Some(_)) => bail!("only file takes `content`"),
        _ => {}
    }
    if let Some(ini) = &entry.set
        && entry.ini.is_some()
        && ini.values().any(|v| !v.is_mapping())
    {
        bail!("set for an ini file is by section, then key");
    }
    if let Some(option) = &entry.when {
        match module.options.get(option) {
            Some(o) if o.kind == OptionType::Boolean => {}
            Some(_) => bail!("if: `{option}` is not a boolean option"),
            None => bail!("if: no option `{option}`"),
        }
    }
    let mut texts = Vec::new();
    for text in [&entry.json, &entry.ini, &entry.file, &entry.content]
        .into_iter()
        .flatten()
    {
        texts.push(text.clone());
    }
    if let Some(registry) = &entry.registry {
        for (path, values) in registry {
            texts.push(path.clone());
            for (name, value) in values {
                texts.push(name.clone());
                strings(value, &mut texts);
            }
        }
    }
    if let Some(set) = &entry.set {
        strings(&Value::Mapping(set.clone()), &mut texts);
    }
    if let Some(run) = &entry.run {
        texts.extend([run.check.clone(), run.apply.clone()]);
        texts.extend(run.undo.clone());
        if entry.when.is_some() && run.undo.is_none() {
            bail!("run with `if` needs `undo`");
        }
    }
    for text in &texts {
        for var in variables(text)? {
            let known = module.options.contains_key(var)
                || var == "package.dir"
                || var.strip_prefix("env:").is_some_and(|n| !n.is_empty());
            if !known {
                bail!("unknown `${{{var}}}`; use an option, package.dir or env:NAME");
            }
        }
    }
    Ok(())
}

/// A program's config, checked against its module.
struct ProgramConfig {
    enable: bool,
    package: Option<Package>,
    options: BTreeMap<String, Value>,
}

fn parse_config(name: &str, module: &Module, value: &Value) -> Result<ProgramConfig> {
    let Value::Mapping(map) = value else {
        bail!("programs.{name}: expected a mapping with `enable`");
    };
    let mut enable = None;
    let mut package = None;
    let mut options = BTreeMap::new();
    for (key, value) in map {
        let Some(key) = key.as_str() else {
            bail!("programs.{name}: option names are text");
        };
        let at = format!("programs.{name}.{key}");
        match key {
            "enable" => {
                enable = Some(
                    value
                        .as_bool()
                        .with_context(|| format!("{at}: expected true or false"))?,
                );
            }
            "package" => {
                package = Some(
                    serde_norway::from_value::<Package>(value.clone())
                        .with_context(|| at.clone())?,
                );
            }
            _ => {
                let Some(option) = module.options.get(key) else {
                    let known: Vec<&str> = ["enable", "package"]
                        .into_iter()
                        .chain(module.options.keys().map(String::as_str))
                        .collect();
                    bail!("{at}: no such option; options are {}", known.join(", "));
                };
                check_type(option, value).with_context(|| at.clone())?;
                options.insert(key.to_string(), value.clone());
            }
        }
    }
    let Some(enable) = enable else {
        bail!("programs.{name}: `enable` is required");
    };
    Ok(ProgramConfig {
        enable,
        package,
        options,
    })
}

fn check_type(option: &OptionDef, value: &Value) -> Result<()> {
    let ok = match option.kind {
        OptionType::Boolean => value.is_bool(),
        OptionType::String => value.is_string(),
        OptionType::Integer => value.is_i64() || value.is_u64(),
        OptionType::Enum => value
            .as_str()
            .is_some_and(|v| option.values.iter().any(|o| o == v)),
        OptionType::Map => value.is_mapping(),
    };
    if !ok {
        let expected = match option.kind {
            OptionType::Boolean => "true or false".to_string(),
            OptionType::String => "text".into(),
            OptionType::Integer => "a whole number".into(),
            OptionType::Enum => format!("one of {}", option.values.join(", ")),
            OptionType::Map => "a mapping".into(),
        };
        bail!("expected {expected}");
    }
    Ok(())
}

/// Values for `${...}`.
struct Vars<'a> {
    options: &'a BTreeMap<String, Value>,
    package_dir: Result<String, String>,
}

impl Vars<'_> {
    /// The value of a variable; `None` for an option that isn't set.
    fn lookup(&self, var: &str) -> Result<Option<Value>> {
        if var == "package.dir" {
            return match &self.package_dir {
                Ok(dir) => Ok(Some(Value::String(dir.clone()))),
                Err(why) => bail!("${{package.dir}}: {why}"),
            };
        }
        if let Some(name) = var.strip_prefix("env:") {
            let value = std::env::var(name)
                .with_context(|| format!("${{env:{name}}}: {name} is not set"))?;
            return Ok(Some(Value::String(value)));
        }
        Ok(self.options.get(var).cloned())
    }

    /// `text` with its variables filled in. A text that is only one
    /// variable becomes that variable's value as it is (a number stays a
    /// number). `None` if it uses an option that isn't set.
    fn render(&self, text: &str) -> Result<Option<Value>> {
        let trimmed = text.trim();
        if let Some(inner) = trimmed.strip_prefix("${").and_then(|t| t.strip_suffix('}'))
            && !inner.contains("${")
            && !inner.contains('}')
        {
            return self.lookup(inner.trim());
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let len = rest[start + 2..].find('}').context("unclosed `${`")?;
            out.push_str(&rest[..start]);
            let var = rest[start + 2..start + 2 + len].trim();
            match self.lookup(var)? {
                None => return Ok(None),
                Some(value) => out.push_str(
                    &scalar_text(&value)
                        .with_context(|| format!("`${{{var}}}` can't be put inside other text"))?,
                ),
            }
            rest = &rest[start + 3 + len..];
        }
        out.push_str(rest);
        Ok(Some(Value::String(out)))
    }

    /// Like `render`, for a value that must be text.
    fn text(&self, text: &str) -> Result<Option<String>> {
        match self.render(text)? {
            None => Ok(None),
            Some(value) => scalar_text(&value).map(Some),
        }
    }

    /// A YAML value with every string in it rendered; `None` if any uses an
    /// option that isn't set.
    fn value(&self, value: &Value) -> Result<Option<Value>> {
        Ok(match value {
            Value::String(s) => self.render(s)?,
            Value::Sequence(items) => {
                let mut out = Vec::new();
                for item in items {
                    match self.value(item)? {
                        Some(v) => out.push(v),
                        None => return Ok(None),
                    }
                }
                Some(Value::Sequence(out))
            }
            Value::Mapping(map) => {
                let mut out = Mapping::new();
                for (k, v) in map {
                    match (self.value(k)?, self.value(v)?) {
                        (Some(k), Some(v)) => {
                            out.insert(k, v);
                        }
                        _ => return Ok(None),
                    }
                }
                Some(Value::Mapping(out))
            }
            other => Some(other.clone()),
        })
    }
}

/// A scalar as text: `true`, `12`, or the string itself.
fn scalar_text(value: &Value) -> Result<String> {
    Ok(match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => bail!("expected text, a number or true/false"),
    })
}

fn registry_data(value: &Value) -> Result<RegistryData> {
    Ok(match value {
        Value::String(s) => RegistryData::String(s.clone()),
        Value::Bool(b) => RegistryData::Dword(u32::from(*b)),
        Value::Number(n) => RegistryData::Dword(
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("registry numbers are whole numbers from 0 to 4294967295")?,
        ),
        _ => bail!("registry values are text or numbers"),
    })
}

/// The leaves of a `set` mapping for a JSON file: (path of keys, value).
fn leaves(map: &Mapping, path: &mut Vec<Value>, out: &mut Vec<(Vec<Value>, Value)>) {
    for (key, value) in map {
        path.push(key.clone());
        match value {
            Value::Mapping(inner) if !inner.is_empty() => leaves(inner, path, out),
            _ => out.push((path.clone(), value.clone())),
        }
        path.pop();
    }
}

/// The folder a package installs into, for `${package.dir}`.
fn package_dir(spec: Option<&Spec>) -> Result<String, String> {
    let dir = match spec {
        Some(Spec::Github(repo)) => github::app_dir(repo),
        Some(Spec::Scoop(name)) => scoop::app_dir(name),
        Some(other) => {
            return Err(format!(
                "{} doesn't say where it installs to; only github: and scoop: packages do",
                other.key()
            ));
        }
        None => return Err("the program has no package".into()),
    };
    dir.map(|d| d.display().to_string())
        .map_err(|e| e.to_string())
}

/// Asks for the program's packages and adds its resources to `out`.
pub fn resources(
    name: &str,
    loaded: &Loaded,
    value: &Value,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let module = &loaded.module;
    let config = parse_config(name, module, value)?;
    let spec = match config.package.as_ref().or(module.package.as_ref()) {
        Some(Package::Install(spec)) => Some(spec.clone()),
        Some(Package::None) | None => None,
    };
    if let Some(spec) = &spec {
        packages.push(Wanted {
            spec: spec.clone(),
            install: config.enable,
            from: format!("programs.{name}"),
            uninstaller: None,
        });
    }
    if !config.enable {
        return Ok(());
    }
    for required in &module.requires {
        if let Package::Install(spec) = required {
            packages.push(Wanted {
                spec: spec.clone(),
                install: true,
                from: format!("programs.{name} (required by its module)"),
                uninstaller: None,
            });
        }
    }
    let vars = Vars {
        options: &config.options,
        package_dir: package_dir(spec.as_ref()),
    };
    for (i, entry) in module.resources.iter().enumerate() {
        let at = || format!("programs.{name}: resources[{i}] of {}", loaded.origin);
        let apply = match &entry.when {
            None => true,
            Some(option) => match config.options.get(option) {
                None => continue,
                Some(value) => value.as_bool().unwrap_or(false),
            },
        };
        let mut found = Vec::new();
        entry_resources(entry, apply, &vars, &mut found).with_context(at)?;
        out.extend(found.into_iter().map(|inner| {
            Box::new(Labeled {
                label: format!("programs.{name}: {}", inner.label()),
                inner,
            }) as Box<dyn Resource>
        }));
    }
    Ok(())
}

/// The resources for one entry; `apply` false to undo it.
fn entry_resources(
    entry: &Entry,
    apply: bool,
    vars: &Vars,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    if let Some(registry) = &entry.registry {
        for (path, values) in registry {
            let Some(path) = vars.text(path)? else {
                continue;
            };
            for (name, value) in values {
                let Some(name) = vars.text(name)? else {
                    continue;
                };
                if !apply {
                    out.push(Box::new(RegistryAbsent::value(&path, &name)?));
                } else if let Some(value) = vars.value(value)? {
                    let data =
                        registry_data(&value).with_context(|| format!("registry {path} {name}"))?;
                    out.push(Box::new(RegistryValue::new(&path, &name, data)?));
                }
            }
        }
    }
    if let (Some(file), Some(set)) = (&entry.json, &entry.set) {
        let Some(shown) = vars.text(file)? else {
            return Ok(());
        };
        let mut found = Vec::new();
        leaves(set, &mut Vec::new(), &mut found);
        for (keys, value) in found {
            let mut path = Vec::new();
            for key in &keys {
                let Some(key) = vars.value(key)? else {
                    break;
                };
                path.push(scalar_text(&key)?);
            }
            if path.len() != keys.len() {
                continue;
            }
            let value = if apply {
                match vars.value(&value)? {
                    Some(v) => Some(serde_json::to_value(&v)?),
                    None => continue,
                }
            } else {
                None
            };
            out.push(Box::new(JsonValue {
                file: PathBuf::from(crate::settings::expand_env(&shown)),
                shown: shown.clone(),
                keys: path,
                value,
            }));
        }
    }
    if let (Some(file), Some(set)) = (&entry.ini, &entry.set) {
        let Some(shown) = vars.text(file)? else {
            return Ok(());
        };
        for (section, keys) in set {
            let (Some(section), Some(keys)) = (vars.value(section)?, keys.as_mapping()) else {
                continue;
            };
            let section = scalar_text(&section)?;
            for (key, value) in keys {
                let Some(key) = vars.value(key)? else {
                    continue;
                };
                let value = if apply {
                    match vars.value(value)? {
                        Some(v) => Some(scalar_text(&v)?),
                        None => continue,
                    }
                } else {
                    None
                };
                out.push(Box::new(IniValue {
                    file: PathBuf::from(crate::settings::expand_env(&shown)),
                    shown: shown.clone(),
                    section: section.clone(),
                    key: scalar_text(&key)?,
                    value,
                }));
            }
        }
    }
    if let (Some(file), Some(content)) = (&entry.file, &entry.content) {
        let Some(shown) = vars.text(file)? else {
            return Ok(());
        };
        let content = if apply {
            match vars.text(content)? {
                Some(c) => Some(c),
                None => return Ok(()),
            }
        } else {
            None
        };
        out.push(Box::new(FileContent {
            file: PathBuf::from(crate::settings::expand_env(&shown)),
            shown,
            content,
        }));
    }
    if let Some(run) = &entry.run {
        let command = if apply {
            &run.apply
        } else {
            match &run.undo {
                Some(undo) => undo,
                None => return Ok(()),
            }
        };
        let (Some(check), Some(command)) = (vars.text(&run.check)?, vars.text(command)?) else {
            return Ok(());
        };
        out.push(Box::new(RunCommand {
            check,
            command,
            want_pass: apply,
            admin: run.admin,
        }));
    }
    Ok(())
}

/// A module's resource, labeled with its program.
struct Labeled {
    label: String,
    inner: Box<dyn Resource>,
}

impl Resource for Labeled {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn check(&self, ctx: &mut Context) -> Result<Status> {
        self.inner.check(ctx)
    }
    fn apply(&self, ctx: &mut Context) -> Result<()> {
        self.inner.apply(ctx)
    }
    fn effects(&self) -> Vec<Effect> {
        self.inner.effects()
    }
    fn needs_admin(&self) -> bool {
        self.inner.needs_admin()
    }
    fn shows_output(&self) -> bool {
        self.inner.shows_output()
    }
}

/// A file's text, or `None` if it doesn't exist.
fn read_file(file: &PathBuf) -> Result<Option<String>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("could not read {}", file.display())),
    }
}

fn write_file(file: &PathBuf, text: &str) -> Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(file, text).with_context(|| format!("could not write {}", file.display()))
}

/// Equal, counting `11` and `11.0` as the same number.
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// A key in a JSON file, set to a value or removed.
struct JsonValue {
    file: PathBuf,
    /// The path as the module gives it, e.g. `%APPDATA%\app\settings.json`.
    shown: String,
    keys: Vec<String>,
    value: Option<serde_json::Value>,
}

impl JsonValue {
    fn keys(&self) -> Vec<&str> {
        self.keys.iter().map(String::as_str).collect()
    }
}

impl Resource for JsonValue {
    fn label(&self) -> String {
        format!("{} {}", self.shown, self.keys.join("."))
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = match read_file(&self.file)? {
            Some(text) => jsonc::get(&text, &self.keys())
                .with_context(|| format!("could not parse {}", self.file.display()))?,
            None => None,
        };
        Ok(match (current, &self.value) {
            (Some(current), Some(value)) if same(&current, value) => Status::Ok,
            (current, Some(value)) => Status::Change {
                from: current.map(|c| c.to_string()),
                to: value.to_string(),
            },
            (Some(_), None) => Status::Remove {
                what: "remove".into(),
            },
            (None, None) => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let text = read_file(&self.file)?;
        let new = match (&self.value, text) {
            (Some(value), text) => {
                let text = text.unwrap_or_else(|| "{}\n".into());
                jsonc::set(&text, &self.keys(), value)
            }
            (None, Some(text)) => jsonc::remove(&text, &self.keys()),
            (None, None) => return Ok(()),
        }
        .with_context(|| format!("could not edit {}", self.file.display()))?;
        write_file(&self.file, &new)
    }
}

/// A key in an INI file, set to a value or removed.
struct IniValue {
    file: PathBuf,
    shown: String,
    section: String,
    key: String,
    value: Option<String>,
}

impl Resource for IniValue {
    fn label(&self) -> String {
        format!("{} [{}] {}", self.shown, self.section, self.key)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let text = read_file(&self.file)?.unwrap_or_default();
        let current = ini::get(&text, &self.section, &self.key);
        Ok(match (current, &self.value) {
            (Some(current), Some(value)) if current == *value => Status::Ok,
            (current, Some(value)) => Status::Change {
                from: current,
                to: value.clone(),
            },
            (Some(_), None) => Status::Remove {
                what: "remove".into(),
            },
            (None, None) => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let text = read_file(&self.file)?.unwrap_or_default();
        let new = match &self.value {
            Some(value) => ini::set(&text, &self.section, &self.key, value),
            None => ini::remove(&text, &self.section, &self.key),
        };
        write_file(&self.file, &new)
    }
}

/// A whole file, written with given content or deleted.
struct FileContent {
    file: PathBuf,
    shown: String,
    content: Option<String>,
}

impl Resource for FileContent {
    fn label(&self) -> String {
        format!("file {}", self.shown)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = read_file(&self.file)?;
        Ok(match (current, &self.content) {
            (Some(current), Some(content)) if current == *content => Status::Ok,
            (Some(_), Some(_)) => Status::Change {
                from: Some("other content".into()),
                to: "new content".into(),
            },
            (None, Some(_)) => Status::Change {
                from: None,
                to: "create".into(),
            },
            (Some(_), None) => Status::Remove {
                what: "delete".into(),
            },
            (None, None) => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        match &self.content {
            Some(content) => write_file(&self.file, content),
            None => std::fs::remove_file(&self.file)
                .with_context(|| format!("could not delete {}", self.file.display())),
        }
    }
}

/// PowerShell commands: `check` says whether the change is made, `command`
/// makes it (or undoes it).
struct RunCommand {
    check: String,
    command: String,
    /// Whether `check` should pass afterwards: `true` for `apply`, `false`
    /// for `undo`.
    want_pass: bool,
    admin: bool,
}

fn powershell() -> Command {
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
    ]);
    cmd
}

/// Runs a check: passes when its last output is `True`, fails when it is
/// `False`, and otherwise passes when it doesn't fail.
fn passes(check: &str) -> Result<bool> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         try {{ $out = @(& {{ {check} }} 2>$null) }} catch {{ exit 1 }}; \
         if ($out.Count -and $out[-1] -is [bool]) {{ exit [int](-not $out[-1]) }}; \
         if ($LASTEXITCODE) {{ exit 1 }}; exit 0"
    );
    let status = powershell()
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("could not run PowerShell")?;
    Ok(status.success())
}

/// The first line of a command, shortened, for the plan.
fn one_line(command: &str) -> String {
    let line = command.trim().lines().next().unwrap_or_default();
    let more = command.trim().lines().count() > 1;
    if line.chars().count() > 60 {
        format!("{}...", line.chars().take(57).collect::<String>())
    } else if more {
        format!("{line} ...")
    } else {
        line.to_string()
    }
}

impl Resource for RunCommand {
    fn label(&self) -> String {
        if self.want_pass {
            "run".into()
        } else {
            "run (undo)".into()
        }
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(if passes(&self.check)? == self.want_pass {
            Status::Ok
        } else if self.want_pass {
            Status::Change {
                from: None,
                to: one_line(&self.command),
            }
        } else {
            Status::Remove {
                what: one_line(&self.command),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let script = format!(
            "$ErrorActionPreference = 'Stop'; & {{ {} }}; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}",
            self.command
        );
        let status = powershell()
            .arg(script)
            .stdin(Stdio::null())
            .status()
            .context("could not run PowerShell")?;
        if !status.success() {
            bail!("the command failed ({status})");
        }
        if passes(&self.check)? != self.want_pass {
            bail!("the command ran, but `check` still says it is not done");
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        self.admin
    }

    fn shows_output(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(text: &str) -> Result<Module> {
        let module: Module = serde_norway::from_str(&format!("module: tool\n{text}"))?;
        check_module(&module)?;
        Ok(module)
    }

    const TOOL: &str = r#"
description: A tray tool
package: github:acme/tool
requires: [winget:Microsoft.DotNet.DesktopRuntime.10]
options:
  startWithWindows:
    type: boolean
  fallbackOutput:
    type: string
  delay:
    type: integer
  theme:
    type: enum
    values: [light, dark]
resources:
  - if: startWithWindows
    registry:
      HKCU\Software\Microsoft\Windows\CurrentVersion\Run:
        tool: '"${package.dir}\tool.exe"'
  - json: '%APPDATA%\tool\settings.json'
    set:
      fallbackOutput: ${fallbackOutput}
      switch:
        delayMs: ${delay}
      theme: ${theme}
"#;

    fn build(config: &str) -> Result<(Vec<String>, Vec<String>)> {
        let loaded = Loaded {
            module: module(TOOL)?,
            origin: "test".into(),
        };
        let value: Value = serde_norway::from_str(config)?;
        let mut packages = Vec::new();
        let mut out = Vec::new();
        resources("tool", &loaded, &value, &mut packages, &mut out)?;
        Ok((
            packages.iter().map(|w| w.spec.key()).collect(),
            out.iter().map(|r| r.label()).collect(),
        ))
    }

    #[test]
    fn unset_options_are_left_alone() {
        let (packages, labels) = build("enable: true\ndelay: 2000").unwrap();
        assert_eq!(
            packages,
            [
                "github:acme/tool",
                "winget:Microsoft.DotNet.DesktopRuntime.10"
            ]
        );
        assert_eq!(
            labels,
            [r"programs.tool: %APPDATA%\tool\settings.json switch.delayMs"]
        );
    }

    #[test]
    fn if_false_undoes_and_disabled_only_uninstalls() {
        let (_, labels) = build("enable: true\nstartWithWindows: false").unwrap();
        assert_eq!(
            labels,
            [r"programs.tool: registry HKCU\Software\Microsoft\Windows\CurrentVersion\Run tool"]
        );
        let (packages, labels) = build("enable: false\nstartWithWindows: true").unwrap();
        assert_eq!(packages, ["github:acme/tool"]);
        assert!(labels.is_empty());
        let (packages, _) = build("enable: true\npackage: none").unwrap();
        assert_eq!(packages, ["winget:Microsoft.DotNet.DesktopRuntime.10"]);
    }

    #[test]
    fn program_config_is_checked() {
        let err = |c: &str| format!("{:#}", build(c).unwrap_err());
        assert!(err("startWithWindows: true").contains("`enable` is required"));
        assert!(err("enable: true\nstartWithWindow: true").contains("no such option"));
        assert!(err("enable: true\ndelay: soon").contains("a whole number"));
        assert!(err("enable: true\ntheme: blue").contains("one of light, dark"));
    }

    #[test]
    fn modules_are_checked() {
        let err = |text: &str| format!("{:#}", module(text).unwrap_err());
        assert!(err("resources: [{json: a.json}]").contains("need `set`"));
        assert!(err("resources: [{file: a, json: b, set: {}}]").contains("exactly one"));
        assert!(err("resources: [{file: a, content: '${nope}'}]").contains("unknown `${nope}`"));
        assert!(
            err("options: {x: {type: string}}\nresources: [{if: x, file: a, content: b}]")
                .contains("not a boolean")
        );
        assert!(err("options: {enable: {type: boolean}}").contains("given by vindu"));
        assert!(err("options: {x: {type: enum}}").contains("needs `values`"));
        assert!(err("resources: [{run: {check: a, apply: b}, if: x}]").contains("if:"));
        assert!(err("bogus: 1").contains("unknown field"));
    }

    #[test]
    fn renders_variables() {
        let options: BTreeMap<String, Value> = [
            ("n".to_string(), Value::from(5)),
            ("s".to_string(), Value::from("x")),
            ("m".to_string(), serde_norway::from_str("{a: 1}").unwrap()),
        ]
        .into();
        let vars = Vars {
            options: &options,
            package_dir: Ok(r"C:\apps\tool".into()),
        };
        assert_eq!(vars.render("${n}").unwrap(), Some(Value::from(5)));
        assert_eq!(vars.render("${ n }").unwrap(), Some(Value::from(5)));
        assert_eq!(
            vars.render(r"${package.dir}\t-${s}-${n}").unwrap(),
            Some(Value::from(r"C:\apps\tool\t-x-5"))
        );
        assert_eq!(vars.render("a ${unset} b").unwrap(), None);
        assert_eq!(vars.render("${m}").unwrap(), Some(options["m"].clone()));
        assert!(vars.render("a ${m}").is_err());
        assert!(vars.render("${env:NO_SUCH_VARIABLE_VINDU}").is_err());
        let vars = Vars {
            options: &options,
            package_dir: Err("the program has no package".into()),
        };
        assert!(vars.render("${package.dir}").is_err());
    }
}
