//! `vindu export`: a config that matches the machine as it is now, for the
//! whole machine or one section.
//!
//! Settings and tweaks are read through their own resources: an option's
//! value is the one whose resources all match the machine, so nothing here
//! knows about registry values. Options whose value can't be worked out
//! that way (maps of named things, values stored in another form) are left
//! out.

use std::collections::HashMap;
use std::sync::OnceLock;

use anyhow::{Result, bail};
use serde_norway::{Mapping, Value};

use crate::packages::{Bucket, scoop};
use crate::progress::spin;
use crate::resource::Context;

/// Sections `export` can write, as `vindu export <section>` takes them.
const SECTIONS: &[&str] = &[
    "settings",
    "settings.<area>",
    "tweaks",
    "packages",
    "packages.winget",
    "packages.msstore",
    "packages.scoop",
    "wsl",
];

/// The config for `section` (e.g. `settings.mouse`), or for everything.
/// An exported config, with the paths of the options at their Windows
/// default (e.g. `settings.explorer.showHidden`).
pub struct Exported {
    pub config: Mapping,
    pub defaults: Vec<String>,
}

pub fn export(section: Option<&str>) -> Result<Exported> {
    let mut ctx = Context::default();
    let (top, rest) = match section {
        Some(s) => match s.split_once('.') {
            Some((top, rest)) => (Some(top), Some(rest)),
            None => (Some(s), None),
        },
        None => (None, None),
    };
    let known = ["packages", "settings", "tweaks", "wsl"];
    if let Some(top) = top
        && (!known.contains(&top) || (rest.is_some() && matches!(top, "tweaks" | "wsl")))
    {
        bail!(
            "can't export `{}`; sections are {}",
            section.unwrap_or_default(),
            SECTIONS.join(", ")
        );
    }
    let wants = |name: &str| top.is_none_or(|t| t == name);
    let mut out = Mapping::new();
    let mut defaults = Vec::new();

    if wants("packages") {
        let packages = packages(rest)?;
        if !packages.is_empty() {
            out.insert("packages".into(), Value::Mapping(packages));
        }
    }
    if wants("settings") {
        let settings = crate::settings::capture(rest, &mut ctx, &mut defaults)?;
        if !settings.is_empty() {
            out.insert("settings".into(), Value::Mapping(settings));
        }
    }
    if wants("tweaks") && rest.is_none() {
        let tweaks = crate::tweaks::capture(&mut ctx, &mut defaults);
        if !tweaks.is_empty() {
            out.insert("tweaks".into(), Value::Mapping(tweaks));
        }
    }
    if wants("wsl") && rest.is_none() {
        let (distros, default) = crate::wsl::capture();
        if !distros.is_empty() {
            let mut wsl = Mapping::new();
            if let Some(default) = default {
                wsl.insert("defaultDistro".into(), default.into());
            }
            let distros = distros.into_iter().map(|d| (d.into(), true.into()));
            wsl.insert("distros".into(), Value::Mapping(distros.collect()));
            out.insert("wsl".into(), Value::Mapping(wsl));
        }
    }

    Ok(Exported {
        config: out,
        defaults,
    })
}

/// The Windows default of an option (e.g. `settings.explorer.showHidden`),
/// from the `default: ...` comment after it in `examples/vindu.yaml`, when
/// that is a value rather than a description.
pub fn example_default(path: &str) -> Option<Value> {
    static DEFAULTS: OnceLock<HashMap<String, Value>> = OnceLock::new();
    DEFAULTS
        .get_or_init(|| example_defaults(include_str!("../examples/vindu.yaml")))
        .get(path)
        .cloned()
}

/// Every `default: ...` comment in an example config, by the dotted path of
/// the key it follows.
fn example_defaults(text: &str) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    // (indent, key) of the keys enclosing the current line.
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in text.lines() {
        let body = line.trim_start();
        if body.is_empty() || body.starts_with('#') || body.starts_with('-') {
            continue;
        }
        let indent = line.len() - body.len();
        let (code, comment) = split_comment(body);
        let Some((key, _)) = code.split_once(':') else {
            continue;
        };
        while stack.last().is_some_and(|(i, _)| *i >= indent) {
            stack.pop();
        }
        stack.push((indent, key.trim().trim_matches('"').to_string()));
        let Some(default) = comment.and_then(|c| c.rsplit_once("default:")) else {
            continue;
        };
        let Ok(value) = serde_norway::from_str::<Value>(default.1.trim()) else {
            continue;
        };
        // Prose ("from your region format") parses as text with spaces.
        if value.is_null() || value.as_str().is_some_and(|v| v.contains(' ')) {
            continue;
        }
        let path: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
        out.insert(path.join("."), value);
    }
    out
}

/// A YAML line split at the ` #` that starts its comment, outside quotes.
fn split_comment(line: &str) -> (&str, Option<&str>) {
    let mut quote = None;
    let mut previous = ' ';
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') if previous == ' ' => return (&line[..i], Some(&line[i + 1..])),
            _ => {}
        }
        previous = c;
    }
    (line, None)
}

/// `packages`, or one package manager in it.
fn packages(only: Option<&str>) -> Result<Mapping> {
    if let Some(only) = only
        && !["winget", "msstore", "scoop"].contains(&only)
    {
        bail!("no package manager `{only}`; they are winget, msstore, scoop");
    }
    let wants = |name: &str| only.is_none_or(|o| o == name);
    let mut out = Mapping::new();
    if wants("winget") || wants("msstore") {
        let inventory = spin(
            "reading winget packages",
            crate::packages::winget::Inventory::load,
        )?;
        for source in ["winget", "msstore"].into_iter().filter(|s| wants(s)) {
            let ids: Mapping = inventory
                .packages
                .iter()
                .filter(|(s, _)| s == source)
                .map(|(_, id)| (id.as_str().into(), true.into()))
                .collect();
            if !ids.is_empty() {
                out.insert(source.into(), Value::Mapping(sorted(ids)));
            }
        }
    }
    if wants("scoop")
        && let Some(found) = spin("reading scoop apps", scoop::capture)?
    {
        let mut scoop = Mapping::new();
        scoop.insert("enable".into(), true.into());
        if !found.buckets.is_empty() {
            let buckets = found.buckets.into_iter().map(|(name, bucket)| {
                let value = match bucket {
                    Bucket::Known(on) => Value::from(on),
                    Bucket::Url(url) => Value::from(url),
                };
                (name.into(), value)
            });
            scoop.insert("buckets".into(), Value::Mapping(buckets.collect()));
        }
        if !found.apps.is_empty() {
            let apps = found.apps.into_iter().map(|(n, on)| (n.into(), on.into()));
            scoop.insert("apps".into(), Value::Mapping(apps.collect()));
        }
        out.insert("scoop".into(), Value::Mapping(scoop));
    }
    Ok(out)
}

/// A mapping with its keys sorted, ignoring case.
fn sorted(map: Mapping) -> Mapping {
    let mut entries: Vec<(Value, Value)> = map.into_iter().collect();
    entries.sort_by_key(|(k, _)| k.as_str().unwrap_or_default().to_lowercase());
    entries.into_iter().collect()
}

/// The YAML text for an exported config, with options at their Windows
/// default marked as such.
pub fn to_yaml(exported: &Exported) -> Result<String> {
    let header = "# yaml-language-server: \
                  $schema=https://raw.githubusercontent.com/lmrisdal/vindu/main/schema.json\n\
                  # Written by `vindu export` from this machine's current state.\n\
                  # Review it before applying: it lists everything vindu could read,\n\
                  # including Windows defaults and apps that came with the PC.\n\n";
    if exported.config.is_empty() {
        return Ok(format!("{header}{{}}\n"));
    }
    let yaml = show_invisible(&serde_norway::to_string(&exported.config)?);
    Ok(format!(
        "{header}{}",
        mark_defaults(&yaml, &exported.defaults)
    ))
}

/// Adds `# default` after the lines of the options in `defaults`.
fn mark_defaults(yaml: &str, defaults: &[String]) -> String {
    let mut out = String::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in yaml.lines() {
        out.push_str(line);
        let body = line.trim_start();
        let indent = line.len() - body.len();
        if let Some((key, _)) = body.split_once(':') {
            while stack.last().is_some_and(|(i, _)| *i >= indent) {
                stack.pop();
            }
            stack.push((indent, key.to_string()));
            let path: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
            if defaults.contains(&path.join(".")) {
                out.push_str(" # default");
            }
        }
        out.push('\n');
    }
    out
}

/// Writes values with invisible characters (such as the no-break space some
/// regions group digits with) as escaped, double-quoted strings, which the
/// YAML writer leaves plain.
fn show_invisible(yaml: &str) -> String {
    let invisible = |c: char| c.is_whitespace() && c != ' ' || c.is_control();
    let mut out = String::new();
    for line in yaml.lines() {
        match line.split_once(": ") {
            Some((key, value)) if value.chars().any(invisible) => {
                let value = value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .map_or(value.to_string(), |v| v.replace("''", "'"));
                out.push_str(&format!("{key}: \""));
                for c in value.chars() {
                    match c {
                        '"' | '\\' => out.extend(['\\', c]),
                        c if invisible(c) => out.push_str(&format!("\\u{:04x}", c as u32)),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_invisible_values() {
        assert_eq!(
            show_invisible("a:\n  b: \u{a0}\n  c: ','\n  d: 'x\u{a0}''y'\n"),
            "a:\n  b: \"\\u00a0\"\n  c: ','\n  d: \"x\\u00a0'y\"\n"
        );
    }

    #[test]
    fn reads_example_defaults() {
        let defaults = example_defaults(
            "settings:\n  personalization:\n    accentColor: \"#0078D4\" # \"#RRGGBB\"; default: \"#0078D4\"\n    \
             windowsMode: light # light or dark; default: light\n  region:\n    \
             shortDate: yyyy-MM-dd # default: from your region format\n\
             tweaks:\n  ipv6: enabled # default: enabled\n",
        );
        assert_eq!(defaults.len(), 3);
        assert_eq!(
            defaults["settings.personalization.accentColor"],
            Value::from("#0078D4")
        );
        assert_eq!(
            defaults["settings.personalization.windowsMode"],
            Value::from("light")
        );
        assert_eq!(defaults["tweaks.ipv6"], Value::from("enabled"));
        assert_eq!(
            example_default("settings.explorer.showHidden"),
            Some(Value::from(false))
        );
    }

    #[test]
    fn marks_defaults() {
        let yaml = "settings:\n  mouse:\n    acceleration: true\n    pointerSpeed: 10\n";
        assert_eq!(
            mark_defaults(yaml, &["settings.mouse.pointerSpeed".to_string()]),
            "settings:\n  mouse:\n    acceleration: true\n    pointerSpeed: 10 # default\n"
        );
    }

    #[test]
    fn rejects_unknown_sections() {
        for section in ["service", "tweaks.ipv6", "wsl.distros", "packages.npm"] {
            assert!(export(Some(section)).is_err(), "{section}");
        }
        assert!(export(Some("settings.nope")).is_err());
    }
}
