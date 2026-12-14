//! `vindu export`: a config that matches the machine as it is now, for the
//! whole machine or one section.
//!
//! Settings and tweaks are read through their own resources: an option's
//! value is the one whose resources all match the machine, so nothing here
//! knows about registry values. Options whose value can't be worked out
//! that way (maps of named things, values stored in another form) are left
//! out, and so are options at their Windows default, as the example config
//! gives it.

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
    "packages.github",
    "wsl",
];

/// The config for `section` (e.g. `settings.mouse`), or for everything.
/// Settings and tweaks at their Windows default are left out unless
/// `include_defaults`.
pub fn export(section: Option<&str>, include_defaults: bool) -> Result<Mapping> {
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

    if wants("packages") {
        let packages = packages(rest)?;
        if !packages.is_empty() {
            out.insert("packages".into(), Value::Mapping(packages));
        }
    }
    let defaults = if include_defaults {
        Mapping::new()
    } else {
        defaults()
    };
    if wants("settings") {
        let mut settings = crate::settings::capture(rest, &mut ctx)?;
        if let Some(Value::Mapping(defaults)) = defaults.get("settings") {
            without_defaults(&mut settings, defaults);
        }
        if !settings.is_empty() {
            out.insert("settings".into(), Value::Mapping(settings));
        }
    }
    if wants("tweaks") && rest.is_none() {
        let mut tweaks = crate::tweaks::capture(&mut ctx);
        if let Some(Value::Mapping(defaults)) = defaults.get("tweaks") {
            without_defaults(&mut tweaks, defaults);
        }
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

    Ok(out)
}

/// The Windows defaults the example config gives in its `# default: X`
/// comments, as a config of the same shape. `settings.region` comes from
/// the user's region format instead.
fn defaults() -> Mapping {
    let mut defaults = parse_defaults(include_str!("../examples/vindu.yaml"));
    if let Some(Value::Mapping(settings)) = defaults.get_mut("settings") {
        let region = crate::settings::region::defaults();
        settings.insert("region".into(), Value::Mapping(region));
    }
    defaults
}

fn parse_defaults(text: &str) -> Mapping {
    let mut out = Mapping::new();
    // The keys leading to the current line, with their indentation.
    let mut path: Vec<(usize, String)> = Vec::new();
    'lines: for line in text.lines() {
        let body = line.trim_start();
        if body.is_empty() || body.starts_with('#') || body.starts_with('-') {
            continue;
        }
        let indent = line.len() - body.len();
        let (code, comment) = match comment_start(body) {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => (body, ""),
        };
        let Some((key, _)) = code.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches('"').to_string();
        while path.last().is_some_and(|(i, _)| *i >= indent) {
            path.pop();
        }
        path.push((indent, key));
        let Some((_, default)) = comment.split_once("default:") else {
            continue;
        };
        let Ok(value) = serde_norway::from_str::<Value>(default.trim()) else {
            continue;
        };
        let mut map = &mut out;
        for (_, key) in &path[..path.len() - 1] {
            let entry = map
                .entry(key.as_str().into())
                .or_insert_with(|| Value::Mapping(Mapping::new()));
            let Value::Mapping(inner) = entry else {
                continue 'lines;
            };
            map = inner;
        }
        map.insert(path[path.len() - 1].1.as_str().into(), value);
    }
    out
}

/// Where a YAML line's comment starts: a `#` after a space, outside quotes.
fn comment_start(line: &str) -> Option<usize> {
    let mut quote = None;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '#') if prev.is_whitespace() => return Some(i),
            _ => {}
        }
        prev = c;
    }
    None
}

/// Removes the values in `config` that equal the one in `defaults`, and
/// mappings left empty.
fn without_defaults(config: &mut Mapping, defaults: &Mapping) {
    let same = |a: &Value, b: &Value| {
        // Compared as YAML text, so numbers match whatever their form.
        let text = |v: &Value| serde_norway::to_string(v).ok();
        text(a).is_some() && text(a) == text(b)
    };
    config.retain(|key, value| {
        let Some(default) = defaults.get(key) else {
            return true;
        };
        match (value, default) {
            (Value::Mapping(inner), Value::Mapping(defaults)) => {
                without_defaults(inner, defaults);
                !inner.is_empty()
            }
            (value, default) => !same(value, default),
        }
    });
}

/// `packages`, or one package manager in it.
fn packages(only: Option<&str>) -> Result<Mapping> {
    if let Some(only) = only
        && !["winget", "msstore", "scoop", "github"].contains(&only)
    {
        bail!("no package manager `{only}`; they are winget, msstore, scoop, github");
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
    if wants("github") {
        let apps: Mapping = crate::packages::github::capture()?
            .into_iter()
            .map(|(repo, pattern)| {
                let value = match pattern {
                    Some(asset) => {
                        let mut options = Mapping::new();
                        options.insert("asset".into(), asset.into());
                        Value::Mapping(options)
                    }
                    None => true.into(),
                };
                (repo.into(), value)
            })
            .collect();
        if !apps.is_empty() {
            out.insert("github".into(), Value::Mapping(sorted(apps)));
        }
    }
    Ok(out)
}

/// A mapping with its keys sorted, ignoring case.
fn sorted(map: Mapping) -> Mapping {
    let mut entries: Vec<(Value, Value)> = map.into_iter().collect();
    entries.sort_by_key(|(k, _)| k.as_str().unwrap_or_default().to_lowercase());
    entries.into_iter().collect()
}

/// The YAML text for an exported config.
pub fn to_yaml(config: &Mapping, include_defaults: bool) -> Result<String> {
    let lists = if include_defaults {
        "everything vindu could read,\n# including Windows defaults"
    } else {
        "everything vindu could read\n# that differs from the Windows defaults"
    };
    let header = format!(
        "# yaml-language-server: \
         $schema=https://raw.githubusercontent.com/lmrisdal/Vindu/main/schema.json\n\
         # Written by `vindu export` from this machine's current state.\n\
         # Review it before applying: it lists {lists}, and apps that came with the PC.\n\n"
    );
    if config.is_empty() {
        return Ok(format!("{header}{{}}\n"));
    }
    let yaml = serde_norway::to_string(config)?;
    Ok(format!("{header}{}", show_invisible(&yaml)))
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
    fn reads_defaults_from_comments() {
        let defaults = parse_defaults(
            "settings:\n  personalization:\n    accentColor: \"#0078D4\" # \"#RRGGBB\"; default: \"#0078D4\"\n    \
             wallpaper: x.jpg # default: this file\n  mouse:\n    pointerSpeed: 10 # default: 10\n    \
             pointerTrails: 0\ntweaks:\n  ipv6: enabled # default: enabled\n",
        );
        let expected: Mapping = serde_norway::from_str(
            "settings:\n  personalization:\n    accentColor: \"#0078D4\"\n    \
             wallpaper: this file\n  mouse:\n    pointerSpeed: 10\ntweaks:\n  ipv6: enabled\n",
        )
        .unwrap();
        assert_eq!(defaults, expected);
    }

    #[test]
    fn leaves_out_defaults() {
        let mut config: Mapping = serde_norway::from_str(
            "mouse:\n  pointerSpeed: 10\n  primaryButton: right\npersonalization:\n  \
             accentColor: \"#0078D4\"\n  appMode: Dark\n",
        )
        .unwrap();
        let defaults: Mapping = serde_norway::from_str(
            "mouse:\n  pointerSpeed: 10\n  primaryButton: left\npersonalization:\n  \
             accentColor: \"#0078D4\"\n  appMode: dark\n",
        )
        .unwrap();
        without_defaults(&mut config, &defaults);
        let expected: Mapping = serde_norway::from_str(
            "mouse:\n  primaryButton: right\npersonalization:\n  appMode: Dark\n",
        )
        .unwrap();
        assert_eq!(config, expected);
    }

    #[test]
    fn example_has_defaults() {
        let defaults = defaults();
        assert_eq!(
            defaults["settings"]["mouse"]["pointerSpeed"],
            Value::from(10)
        );
        assert_eq!(
            defaults["settings"]["network"]["ipv6"],
            Value::from("enabled")
        );
    }

    #[test]
    fn rejects_unknown_sections() {
        for section in [
            "service",
            "tweaks.hardwareClockUtc",
            "wsl.distros",
            "packages.npm",
        ] {
            assert!(export(Some(section), false).is_err(), "{section}");
        }
        assert!(export(Some("settings.nope"), false).is_err());
    }
}
