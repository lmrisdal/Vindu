//! `settings.<area>.<option>`: Windows settings, one file per area.
//!
//! Each area file holds its config struct (deserialized from YAML, also used
//! for `schema.json`) and a `resources` function that turns the options into
//! resources. Add an option by adding a field to the area's struct and a few
//! lines to its `resources`.

pub mod accessibility;
pub mod ai;
pub mod desktop;
pub mod explorer;
pub mod gaming;
pub mod keyboard;
pub mod mouse;
pub mod multitasking;
pub mod network;
pub mod notifications;
pub mod personalization;
pub mod power;
pub mod privacy;
pub mod region;
pub mod search;
pub mod sound;
pub mod start;
pub mod system;
pub mod taskbar;
pub mod windows_update;

use std::ffi::c_void;
use std::ops::RangeInclusive;
use std::sync::OnceLock;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};

use crate::config::RegistryData;
use crate::registry::{RegistryAbsent, RegistryBits, RegistryValue};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
};

use crate::resource::{Context, Effect, Resource, Status};

/// The resources an area adds to.
pub type Resources = Vec<Box<dyn Resource>>;

/// For changes that need Windows to restart.
pub const RESTART: Effect = Effect::Note("Some changes take effect after Windows restarts.");

/// Windows settings, grouped by the part of Windows they belong to.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Settings {
    /// Accessibility: visual effects, keyboard helpers and text size.
    pub accessibility: Option<accessibility::Accessibility>,
    /// AI features: Recall, Click to Do, Copilot, and AI in Notepad and
    /// Paint.
    pub ai: Option<ai::Ai>,
    /// Desktop icons and desktop behavior.
    pub desktop: Option<desktop::Desktop>,
    /// File Explorer settings (Folder Options).
    pub explorer: Option<explorer::Explorer>,
    /// Gaming: Game Bar, Game Mode, captures.
    pub gaming: Option<gaming::Gaming>,
    /// Keyboard settings.
    pub keyboard: Option<keyboard::Keyboard>,
    /// Mouse settings.
    pub mouse: Option<mouse::Mouse>,
    /// Multitasking: snap windows, Alt+Tab, title bar shake.
    pub multitasking: Option<multitasking::Multitasking>,
    /// Network & internet: proxy, sharing, adapters (DNS, metered), networks,
    /// IPv6, Remote Desktop files.
    pub network: Option<network::Network>,
    /// Notifications and Do not disturb.
    pub notifications: Option<notifications::Notifications>,
    /// Personalization: colors, theme, background, lock screen.
    pub personalization: Option<personalization::Personalization>,
    /// Power & battery: power mode, timeouts, lid and buttons, energy saver.
    pub power: Option<power::Power>,
    /// Privacy & security: ads, diagnostics, activity history.
    pub privacy: Option<privacy::Privacy>,
    /// Region formats: time, date, first day of week.
    pub region: Option<region::Region>,
    /// Search settings: web results, search history, highlights.
    pub search: Option<search::Search>,
    /// Sound: default devices, sound scheme, communications.
    pub sound: Option<sound::Sound>,
    /// Start menu.
    pub start: Option<start::Start>,
    /// System: clipboard, storage, and other System pages.
    pub system: Option<system::System>,
    /// Taskbar.
    pub taskbar: Option<taskbar::Taskbar>,
    /// Windows Update: automatic updates, restarts, drivers, early updates,
    /// Delivery Optimization.
    pub windows_update: Option<windows_update::WindowsUpdate>,
    /// The `settings` section as written, so each option can be shown in
    /// the plan by its own name and value.
    #[serde(skip)]
    pub yaml: Value,
}

/// Turns every configured option into one resource named after it, e.g.
/// `settings.explorer.showHidden`, that wraps the registry values and other
/// resources the option is made of.
pub fn resources(settings: &Settings, out: &mut Resources) -> Result<()> {
    // Options are checked together first, for rules that span several.
    area_resources(settings, &mut Resources::new())?;

    let Value::Mapping(areas) = &settings.yaml else {
        return Ok(());
    };
    let schema = schema();
    for (area, options) in areas {
        let (Some(area), Value::Mapping(options)) = (area.as_str(), options) else {
            continue;
        };
        let mut options = options.clone();
        if area == "gaming" {
            gaming::effective(&mut options);
        }
        let Some(container) = find_property(&schema["$defs"], &schema["properties"][area]) else {
            continue;
        };
        push_options(out, area, &[], container, &options)?;
    }
    Ok(())
}

/// Adds one `Setting` per option in `options`, the part of `area` at `path`
/// whose schema is `container`. A group of options (e.g.
/// `settings.network.proxy`) is shown one option at a time, as
/// `settings.<area>.<group>.<option>`; so is a map of named things (e.g. one
/// entry per network adapter), as `settings.<area>.<option>.<name>`, and an
/// entry with options of its own, as `settings.<area>.<option>.<name>.<field>`.
fn push_options(
    out: &mut Resources,
    area: &str,
    path: &[String],
    container: &serde_json::Value,
    options: &Mapping,
) -> Result<()> {
    let defs = &schema()["$defs"];
    for (option, value) in options {
        let Some(option) = option.as_str() else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let property = &container["properties"][option];
        let mut path = path.to_vec();
        path.push(option.to_string());
        let items = &property["additionalProperties"];
        if let (true, Value::Mapping(entries)) = (items.is_object(), value) {
            for (name, entry) in entries {
                let Some(name) = name.as_str() else {
                    continue;
                };
                let mut path = path.clone();
                path.push(name.to_string());
                match (find_property(defs, items), entry) {
                    (Some(fields), Value::Mapping(entry)) => {
                        push_options(out, area, &path, fields, entry)?;
                    }
                    _ => {
                        let mut candidates = Vec::new();
                        collect_values(defs, items, &mut candidates);
                        let candidates = candidates
                            .into_iter()
                            .filter_map(|v| serde_norway::to_value(v).ok())
                            .collect();
                        push_option(out, area, path, entry, candidates)?;
                    }
                }
            }
            continue;
        }
        if let (Some(group), Value::Mapping(inner)) = (find_property(defs, property), value) {
            push_options(out, area, &path, group, inner)?;
            continue;
        }
        let candidates = option_values(schema(), container, option);
        push_option(out, area, path, value, candidates)?;
    }
    Ok(())
}

/// Adds the `Setting` for the option at `path` in `area`.
fn push_option(
    out: &mut Resources,
    area: &str,
    path: Vec<String>,
    value: &Value,
    candidates: Vec<Value>,
) -> Result<()> {
    let label = format!("settings.{area}.{}", path.join("."));
    let area = area.to_string();
    out.push(Box::new(Setting::new(
        label,
        value.clone(),
        candidates,
        Box::new(move |value| option_resources(&area, &path, value)),
    )?));
    Ok(())
}

/// The JSON schema of the `settings` section.
fn schema() -> &'static serde_json::Value {
    static SCHEMA: OnceLock<serde_json::Value> = OnceLock::new();
    SCHEMA.get_or_init(|| schemars::schema_for!(Settings).to_value())
}

/// The resources for `area` with only the option at `path` (its group or
/// map entry, then its name) set to `value`.
fn option_resources(area: &str, path: &[String], value: &Value) -> Result<Resources> {
    let mut value = value.clone();
    for key in path.iter().rev().chain([&area.to_string()]) {
        let mut parent = Mapping::new();
        parent.insert(key.as_str().into(), value);
        value = Value::Mapping(parent);
    }
    let settings: Settings = serde_norway::from_value(value)?;
    let mut out = Resources::new();
    area_resources(&settings, &mut out)?;
    Ok(out)
}

/// Turns every configured area into resources.
fn area_resources(settings: &Settings, out: &mut Resources) -> Result<()> {
    macro_rules! area {
        ($($field:ident),* $(,)?) => {
            $(if let Some(area) = &settings.$field {
                $field::resources(area, out)?;
            })*
        };
    }
    area!(
        accessibility,
        ai,
        desktop,
        explorer,
        gaming,
        keyboard,
        mouse,
        multitasking,
        network,
        notifications,
        personalization,
        power,
        privacy,
        region,
        search,
        sound,
        start,
        system,
        taskbar,
        windows_update,
    );
    Ok(())
}

/// Builds an option's resources for a given value.
pub type Build = Box<dyn Fn(&Value) -> Result<Resources>>;

/// One option, e.g. `settings.explorer.showHidden: true` or
/// `tweaks.classicContextMenu: true`, and the resources it is made of. The
/// plan shows the option instead of its registry values.
pub struct Setting {
    label: String,
    value: Value,
    /// Other values the option can take, to name the current one.
    candidates: Vec<Value>,
    /// The resources for the option set to a given value.
    build: Build,
    inner: Resources,
}

impl Setting {
    pub fn new(label: String, value: Value, candidates: Vec<Value>, build: Build) -> Result<Self> {
        let inner = build(&value)?;
        Ok(Self {
            label,
            value,
            candidates,
            build,
            inner,
        })
    }

    /// Whether every inner resource already matches. Also returns what the
    /// ones that don't currently hold, as their own `check` shows it.
    fn matches(resources: &Resources, ctx: &mut Context) -> Result<(bool, Vec<String>)> {
        let mut ok = true;
        let mut current = Vec::new();
        for resource in resources {
            match resource.check(ctx).with_context(|| resource.label())? {
                Status::Ok => {}
                Status::Change { from, .. } => {
                    ok = false;
                    current.extend(from);
                }
                Status::Remove { .. } => ok = false,
            }
        }
        Ok((ok, current))
    }

    /// The option's current value: the first other value the option can take
    /// whose resources all match the machine, if any.
    fn current(&self, raw: &[String], ctx: &mut Context) -> Option<Value> {
        let mut candidates = self.candidates.clone();
        for text in raw {
            let text = text
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .unwrap_or(text);
            if let Ok(value) = serde_norway::from_str::<Value>(text) {
                candidates.push(value);
            }
            candidates.push(Value::String(text.to_string()));
        }
        candidates
            .into_iter()
            .filter(|c| *c != self.value)
            .find(|candidate| {
                (self.build)(candidate)
                    .and_then(|resources| Self::matches(&resources, ctx))
                    .is_ok_and(|(ok, _)| ok)
            })
    }
}

impl Resource for Setting {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        let (ok, raw) = Self::matches(&self.inner, ctx)?;
        if ok {
            return Ok(Status::Ok);
        }
        Ok(Status::Change {
            from: self.current(&raw, ctx).map(|v| show(&v)),
            to: show(&self.value),
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        for resource in &self.inner {
            if !matches!(resource.check(ctx), Ok(Status::Ok)) {
                resource.apply(ctx).with_context(|| resource.label())?;
            }
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.inner.iter().flat_map(|r| r.effects()).collect()
    }

    fn needs_admin(&self) -> bool {
        self.inner.iter().any(|r| r.needs_admin())
    }

    /// Only when every part of the option can run there.
    fn specialize(&self) -> bool {
        !self.inner.is_empty() && self.inner.iter().all(|r| r.specialize())
    }
}

/// The current value of every option in `settings`, or in one area, as a
/// `settings` section. Options whose value can't be worked out are left out.
pub fn capture(only: Option<&str>, ctx: &mut Context) -> Result<Mapping> {
    let schema = schema();
    let areas = schema["properties"]
        .as_object()
        .context("settings schema has no areas")?;
    if let Some(only) = only
        && !areas.contains_key(only)
    {
        let names: Vec<&str> = areas.keys().map(String::as_str).collect();
        bail!("no settings area `{only}`; areas are {}", names.join(", "));
    }
    let mut out = Mapping::new();
    for area in areas.keys().filter(|a| only.is_none_or(|o| o == *a)) {
        let container = &schema["properties"][area];
        let Some(options) = find_property(&schema["$defs"], container) else {
            continue;
        };
        let values = capture_options(area, &[], options, ctx);
        if !values.is_empty() {
            out.insert(area.as_str().into(), Value::Mapping(values));
        }
    }
    Ok(out)
}

/// The current value of every option in the part of `area` at `path`, whose
/// schema is `container`, going into groups of options.
fn capture_options(
    area: &str,
    path: &[String],
    container: &serde_json::Value,
    ctx: &mut Context,
) -> Mapping {
    let schema = schema();
    let defs = &schema["$defs"];
    let mut values = Mapping::new();
    for (option, property) in container["properties"].as_object().into_iter().flatten() {
        let mut path = path.to_vec();
        path.push(option.clone());
        let value = match find_property(defs, property) {
            Some(group) if !property["additionalProperties"].is_object() => {
                let inner = capture_options(area, &path, group, ctx);
                (!inner.is_empty()).then_some(Value::Mapping(inner))
            }
            _ => {
                let label = format!("settings.{area}.{}", path.join("."));
                crate::progress::spin(&format!("reading {label}"), || {
                    capture_option(schema, container, option, ctx, &|value| {
                        option_resources(area, &path, value)
                    })
                })
            }
        };
        if let Some(value) = value {
            values.insert(option.clone().into(), value);
        }
    }
    values
}

/// An option's current value: the first value it can take whose resources
/// all match the machine. Tries `true`/`false` and enum names, then what the
/// option's registry values and other resources currently hold.
pub fn capture_option(
    schema: &serde_json::Value,
    container: &serde_json::Value,
    option: &str,
    ctx: &mut Context,
    build: &dyn Fn(&Value) -> Result<Resources>,
) -> Option<Value> {
    let defs = &schema["$defs"];
    let property = &find_property(defs, container)?["properties"][option];
    // A map of named things (network adapters, ...) can't be listed this way.
    if property["additionalProperties"].is_object() {
        return None;
    }
    let matches = |candidate: &Value, ctx: &mut Context| {
        build(candidate)
            .and_then(|resources| {
                // An empty set matches anything and says nothing.
                if resources.is_empty() {
                    return Ok(false);
                }
                Setting::matches(&resources, ctx).map(|(ok, _)| ok)
            })
            .unwrap_or(false)
    };
    let candidates = option_values(schema, container, option);
    if let Some(found) = candidates.iter().find(|c| matches(c, ctx)) {
        return Some(found.clone());
    }

    // Numbers and text: build the option with any value that works, and try
    // what its resources currently hold.
    let mut types = Vec::new();
    collect_types(defs, property, &mut types);
    let mut probes: Vec<Value> = candidates;
    if types.iter().any(|t| t == "integer" || t == "number") {
        probes.extend([1, 100, 200, 0].map(Value::from));
    }
    if types.iter().any(|t| t == "string") {
        // Text that must follow a format: its schema examples are valid.
        let examples = property["examples"].as_array().into_iter().flatten();
        probes.extend(examples.filter_map(|e| serde_norway::to_value(e).ok()));
        probes.push(Value::from("vindu"));
    }
    let mut tried = Vec::new();
    for probe in probes {
        let Ok(resources) = build(&probe) else {
            continue;
        };
        if !tried.contains(&probe) {
            if !resources.is_empty() && Setting::matches(&resources, ctx).is_ok_and(|(ok, _)| ok) {
                return Some(probe);
            }
            tried.push(probe);
        }
        let Ok((_, raw)) = Setting::matches(&resources, ctx) else {
            continue;
        };
        for text in raw {
            let text = text
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .unwrap_or(&text)
                .to_string();
            let mut values = Vec::new();
            if let Ok(value) = serde_norway::from_str::<Value>(&text)
                && !value.is_null()
            {
                values.push(value);
            }
            values.push(Value::String(text));
            for value in values {
                if !tried.contains(&value) {
                    if matches(&value, ctx) {
                        return Some(value);
                    }
                    tried.push(value);
                }
            }
        }
    }
    None
}

/// The JSON types (`string`, `integer`, ...) a schema allows, through `$ref`
/// and `anyOf`.
fn collect_types(defs: &serde_json::Value, schema: &serde_json::Value, out: &mut Vec<String>) {
    if let Some(name) = schema["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/$defs/"))
    {
        collect_types(defs, &defs[name], out);
    }
    for key in ["anyOf", "oneOf"] {
        for part in schema[key].as_array().into_iter().flatten() {
            collect_types(defs, part, out);
        }
    }
    match &schema["type"] {
        serde_json::Value::String(t) => out.push(t.clone()),
        serde_json::Value::Array(ts) => {
            out.extend(ts.iter().filter_map(|t| t.as_str().map(String::from)));
        }
        _ => {}
    }
}

/// A config value as written in YAML, on one line.
fn show(value: &Value) -> String {
    match value {
        // Quoted when spaces would otherwise be invisible.
        Value::String(s) if s.is_empty() || s.trim() != s => format!("{s:?}"),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| format!("{other:?}")),
    }
}

/// The values an option can take, when there are only a few: `true`/`false`
/// and enum names. `container` is the schema of the struct the option is in
/// (or a `$ref` to it), within the whole `schema`.
pub fn option_values(
    schema: &serde_json::Value,
    container: &serde_json::Value,
    option: &str,
) -> Vec<Value> {
    let defs = &schema["$defs"];
    let mut out = Vec::new();
    if let Some(container) = find_property(defs, container) {
        collect_values(defs, &container["properties"][option], &mut out);
    }
    out.into_iter()
        .filter_map(|v| serde_norway::to_value(v).ok())
        .collect()
}

/// The object schema behind `$ref` and `anyOf: [<ref>, null]`.
fn find_property<'a>(
    defs: &'a serde_json::Value,
    schema: &'a serde_json::Value,
) -> Option<&'a serde_json::Value> {
    if schema.get("properties").is_some() {
        return Some(schema);
    }
    let all = [&schema["$ref"]]
        .into_iter()
        .chain(schema["anyOf"].as_array().into_iter().flatten());
    for part in all {
        if let Some(name) = part.as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
            return find_property(defs, &defs[name]);
        }
        if let Some(found) = part.get("$ref").and_then(|_| find_property(defs, part)) {
            return Some(found);
        }
    }
    None
}

fn collect_values(
    defs: &serde_json::Value,
    schema: &serde_json::Value,
    out: &mut Vec<serde_json::Value>,
) {
    if let Some(name) = schema["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/$defs/"))
    {
        collect_values(defs, &defs[name], out);
    }
    for key in ["anyOf", "oneOf"] {
        for part in schema[key].as_array().into_iter().flatten() {
            collect_values(defs, part, out);
        }
    }
    out.extend(schema["enum"].as_array().into_iter().flatten().cloned());
    out.extend(schema.get("const").cloned());
    let types = &schema["type"];
    let boolean = types == "boolean"
        || types
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t == "boolean"));
    if boolean {
        out.extend([true.into(), false.into()]);
    }
}

/// Adds a REG_DWORD value with the given effects.
pub fn dword(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: u32,
    effects: &[Effect],
) -> Result<()> {
    push(out, key, name, RegistryData::Dword(value), effects)
}

/// Adds a REG_SZ value with the given effects.
pub fn string(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: &str,
    effects: &[Effect],
) -> Result<()> {
    push(
        out,
        key,
        name,
        RegistryData::String(value.to_string()),
        effects,
    )
}

/// Adds a REG_QWORD value with the given effects.
pub fn qword(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: u64,
    effects: &[Effect],
) -> Result<()> {
    push(out, key, name, RegistryData::Qword(value), effects)
}

/// Adds a registry value that should not exist, e.g. a policy turned off so
/// Windows goes back to its default.
pub fn absent(out: &mut Resources, key: &str, name: &str, effects: &[Effect]) -> Result<()> {
    let mut resource = RegistryAbsent::value(key, name)?;
    resource.effects = effects.to_vec();
    out.push(Box::new(resource));
    Ok(())
}

/// Adds a registry key that should not exist, with everything in it.
pub fn absent_key(out: &mut Resources, key: &str, effects: &[Effect]) -> Result<()> {
    let mut resource = RegistryAbsent::key(key)?;
    resource.effects = effects.to_vec();
    out.push(Box::new(resource));
    Ok(())
}

/// Adds the bits of a REG_DWORD selected by `mask`, leaving the others alone.
pub fn bits(
    out: &mut Resources,
    key: &str,
    name: &str,
    mask: u32,
    value: u32,
    effects: &[Effect],
) -> Result<()> {
    let mut resource = RegistryBits::new(key, name, mask, value)?;
    resource.effects = effects.to_vec();
    out.push(Box::new(resource));
    Ok(())
}

fn push(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: RegistryData,
    effects: &[Effect],
) -> Result<()> {
    let mut resource = RegistryValue::new(key, name, value)?;
    for effect in effects {
        resource = resource.with_effect(effect.clone());
    }
    out.push(Box::new(resource));
    Ok(())
}

/// `1` for true, `0` for false.
/// Adds a policy that is set to `value` when `on` is false, and not set
/// (the Windows default) when it is true.
pub fn policy(
    out: &mut Resources,
    on: bool,
    key: &str,
    name: &str,
    value: u32,
    effects: &[Effect],
) -> Result<()> {
    if on {
        absent(out, key, name, effects)
    } else {
        dword(out, key, name, value, effects)
    }
}

pub fn flag(on: bool) -> u32 {
    u32::from(on)
}

/// `value` if it is in `range`, else an error naming the option.
pub fn in_range(option: &str, value: u32, range: RangeInclusive<u32>) -> Result<u32> {
    if !range.contains(&value) {
        bail!(
            "{option} must be between {} and {}, got {value}",
            range.start(),
            range.end()
        );
    }
    Ok(value)
}

/// Calls `SystemParametersInfoW`, turning failure into an error.
fn spi(action: u32, ui_param: u32, pv_param: *mut c_void, flags: u32) -> Result<()> {
    // SAFETY: callers pass a `pv_param` that `action` accepts: a pointer to
    // a buffer of the right size, or a plain value for set actions that take
    // their value there.
    let ok = unsafe { SystemParametersInfoW(action, ui_param, pv_param, flags) };
    if ok == 0 {
        bail!(
            "SystemParametersInfo({action:#x}) failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

/// An on/off setting read with a `SPI_GET*` action that fills a BOOL, and
/// written with the matching `SPI_SET*` action that takes TRUE/FALSE in
/// `pvParam`. Setting it also saves it to the user profile.
pub struct SpiToggle {
    name: &'static str,
    get: u32,
    set: u32,
    value: bool,
}

impl SpiToggle {
    pub fn new(name: &'static str, get: u32, set: u32, value: bool) -> Self {
        Self {
            name,
            get,
            set,
            value,
        }
    }
}

impl Resource for SpiToggle {
    fn label(&self) -> String {
        format!("system parameter {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let mut current: i32 = 0;
        spi(self.get, 0, (&raw mut current).cast(), 0)?;
        let current = current != 0;
        Ok(if current == self.value {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current.to_string()),
                to: self.value.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        spi(
            self.set,
            0,
            usize::from(self.value) as *mut c_void,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
}

/// Expands `%VAR%` references, as Windows does; unknown ones are kept.
pub fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let Some(len) = rest[start + 1..].find('%') else {
            break;
        };
        let name = &rest[start + 1..start + 1 + len];
        out.push_str(&rest[..start]);
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_option_values() {
        let values = |area: &str, option| -> Vec<String> {
            option_values(schema(), &schema()["properties"][area], option)
                .iter()
                .map(show)
                .collect()
        };
        assert_eq!(values("explorer", "showHidden"), ["true", "false"]);
        assert_eq!(
            values("explorer", "launchTo"),
            ["home", "thisPc", "downloads", "oneDrive"]
        );
        assert_eq!(values("mouse", "linesToScroll"), ["oneScreen"]);
        assert!(values("mouse", "pointerSpeed").is_empty());
        assert!(values("explorer", "noSuchOption").is_empty());
    }

    #[test]
    fn one_resource_per_option() {
        let config = crate::config::Config::parse(
            "settings: { mouse: { acceleration: false, pointerSpeed: 10 } }\n",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.settings, &mut out).unwrap();
        let labels: Vec<_> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            ["settings.mouse.acceleration", "settings.mouse.pointerSpeed"]
        );
    }

    #[test]
    fn one_resource_per_option_in_groups_and_maps() {
        let config = crate::config::Config::parse(
            "settings:\n  network:\n    proxy: { autoDetect: false }\n    \
             sharing: { public: { networkDiscovery: false } }\n    \
             adapters: { Ethernet: { metered: true } }\n",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.settings, &mut out).unwrap();
        let labels: Vec<_> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "settings.network.proxy.autoDetect",
                "settings.network.sharing.public.networkDiscovery",
                "settings.network.adapters.Ethernet.metered",
            ]
        );
    }
}
