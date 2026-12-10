//! `packages` section: apps from winget, the Microsoft Store and scoop, one
//! map per package manager, keyed by that manager's own id.

pub mod scoop;
pub mod winget;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Result, bail};

use schemars::JsonSchema;
use serde::Deserialize;

use crate::resource::Resource;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Packages {
    /// Apps from the winget repository, keyed by winget package id (e.g.
    /// `Git.Git`). `true` installs the app, `false` uninstalls it.
    #[serde(default)]
    pub winget: BTreeMap<String, bool>,

    /// Microsoft Store apps, installed with winget, keyed by Store id (e.g.
    /// `9PFXXSHC64H3`). `true` installs the app, `false` uninstalls it.
    #[serde(default)]
    pub msstore: BTreeMap<String, bool>,

    /// scoop itself, its buckets and apps, installed for the current user.
    pub scoop: Option<Scoop>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Scoop {
    /// `true` installs scoop, `false` uninstalls it along with every app
    /// installed with it. Required; anything installed with scoop (apps,
    /// buckets, a program's `scoop:` package) needs it to be `true`.
    pub enable: bool,

    /// Buckets to add, keyed by name. `true` adds a known bucket (such as
    /// `extras`), a git URL adds a bucket from that repository, and `false`
    /// removes the bucket.
    #[serde(default)]
    pub buckets: BTreeMap<String, Bucket>,

    /// Apps keyed by name, `bucket/name` to install from a specific bucket,
    /// or the URL of an app manifest (`https://.../app.json`). `true`
    /// installs the app, `false` uninstalls it.
    #[serde(default)]
    pub apps: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Bucket {
    /// `true` to add a known bucket, `false` to remove the bucket.
    Known(bool),
    /// Git URL of the bucket's repository.
    Url(String),
}

/// A package in one package manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    Winget(String),
    Msstore(String),
    /// `name` or `bucket/name`.
    Scoop(String),
}

impl Spec {
    /// Its key in the state file, e.g. `winget:Git.Git` or `scoop:vlc`.
    fn key(&self) -> String {
        match self {
            Spec::Winget(id) => format!("winget:{id}"),
            Spec::Msstore(id) => format!("msstore:{id}"),
            Spec::Scoop(name) => scoop::key(name),
        }
    }

    /// The package a state file key (or a program's `package`) names.
    pub fn from_key(key: &str) -> Option<Spec> {
        let (manager, id) = key.split_once(':')?;
        if id.is_empty() {
            return None;
        }
        let id = id.to_string();
        Some(match manager {
            "winget" => Spec::Winget(id),
            "msstore" => Spec::Msstore(id),
            "scoop" => Spec::Scoop(id),
            _ => return None,
        })
    }

    fn resource(self, install: bool, dropped: bool) -> Box<dyn Resource> {
        let (id, source) = match self {
            Spec::Winget(id) => (id, winget::Source::Winget),
            Spec::Msstore(id) => (id, winget::Source::Msstore),
            Spec::Scoop(name) => {
                return Box::new(scoop::App {
                    name,
                    install,
                    dropped,
                });
            }
        };
        Box::new(winget::Package {
            id,
            source,
            install,
            dropped,
        })
    }
}

/// A package the config asks for, from `packages` or a program.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub spec: Spec,
    /// `false` to uninstall it.
    pub install: bool,
    /// Where the config asks for it, for error messages, e.g. `programs.git`.
    pub from: String,
    /// Removes it instead of the package manager's uninstall, for apps that
    /// come with Windows (Edge, OneDrive). Only used when `install` is false.
    pub uninstaller: Option<fn() -> Box<dyn Resource>>,
}

const SCOOP_ENABLE: &str = "packages.scoop.enable";

/// The packages listed in the `packages` section.
pub fn wanted(packages: &Packages) -> Vec<Wanted> {
    let mut out = Vec::new();
    let no_apps = BTreeMap::new();
    if let Some(scoop) = &packages.scoop {
        out.push(Wanted {
            spec: Spec::Scoop("scoop".into()),
            install: scoop.enable,
            from: SCOOP_ENABLE.into(),
            uninstaller: None,
        });
    }
    let sections = [
        (
            "winget",
            &packages.winget,
            Spec::Winget as fn(String) -> Spec,
        ),
        ("msstore", &packages.msstore, Spec::Msstore),
        (
            "scoop.apps",
            packages.scoop.as_ref().map_or(&no_apps, |s| &s.apps),
            Spec::Scoop,
        ),
    ];
    for (section, apps, spec) in sections {
        for (id, &install) in apps {
            out.push(Wanted {
                spec: spec(id.clone()),
                install,
                from: format!("packages.{section}[\"{id}\"]"),
                uninstaller: None,
            });
        }
    }
    out
}

/// Scoop buckets, the `wanted` packages (one resource per package), then
/// uninstalls for packages vindu installed (`installed`, keys from the state
/// file) that nothing in the config asks for any more.
pub fn resources(
    packages: &Packages,
    wanted: Vec<Wanted>,
    installed: &BTreeSet<String>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    // Anything from scoop needs scoop itself, installed before the rest.
    let is_scoop = |spec: &Spec| matches!(spec, Spec::Scoop(name) if scoop::key(name).eq_ignore_ascii_case("scoop:scoop"));
    let buckets = packages.scoop.as_ref().map(|s| &s.buckets);
    let user = wanted
        .iter()
        .find(|w| w.install && matches!(w.spec, Spec::Scoop(_)) && !is_scoop(&w.spec))
        .map(|w| w.from.clone())
        .or_else(|| {
            buckets?
                .iter()
                .find(|(_, b)| **b != Bucket::Known(false))
                .map(|(name, _)| format!("packages.scoop.buckets[\"{name}\"]"))
        });
    if let Some(user) = user {
        match &packages.scoop {
            Some(scoop) if scoop.enable => {}
            Some(_) => bail!("{user} needs scoop, but {SCOOP_ENABLE} is false"),
            None => bail!("{user} needs scoop; add `{SCOOP_ENABLE}: true`"),
        }
    }
    let (scoop_itself, rest): (Vec<Wanted>, Vec<Wanted>) =
        wanted.into_iter().partition(|w| is_scoop(&w.spec));

    // By lowercased state key, so a package asked for twice is one resource.
    let mut listed: HashMap<String, Wanted> = HashMap::new();
    add_wanted(scoop_itself, &mut listed, out)?;
    // Buckets next: apps may come from them.
    for (name, bucket) in buckets.into_iter().flatten() {
        out.push(Box::new(scoop::BucketResource {
            name: name.clone(),
            bucket: bucket.clone(),
        }));
    }
    add_wanted(rest, &mut listed, out)?;

    for key in installed {
        if listed.contains_key(&key.to_lowercase()) {
            continue;
        }
        if let Some(spec) = Spec::from_key(key) {
            out.push(spec.resource(false, true));
        }
    }
    Ok(())
}

/// One resource per wanted package not already in `listed`. Fails if two
/// places disagree on whether to install the same package.
fn add_wanted(
    wanted: Vec<Wanted>,
    listed: &mut HashMap<String, Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    for want in wanted {
        let key = want.spec.key().to_lowercase();
        if let Some(first) = listed.get(&key) {
            if first.install != want.install {
                let says = |w: &Wanted| if w.install { "install" } else { "uninstall" };
                bail!(
                    "{} says to {} {}, but {} says to {} it",
                    first.from,
                    says(first),
                    want.spec.key(),
                    want.from,
                    says(&want)
                );
            }
            continue;
        }
        match want.uninstaller {
            Some(uninstaller) if !want.install => out.push(uninstaller()),
            _ => out.push(want.spec.clone().resource(want.install, false)),
        }
        listed.insert(key, want);
    }
    Ok(())
}

/// What a `Status::Remove` says for an uninstall.
fn uninstall(dropped: bool) -> String {
    if dropped {
        "uninstall (no longer in config)".into()
    } else {
        "uninstall".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_installed_packages_that_left_the_config() {
        let packages = Packages {
            winget: [("git.git".to_string(), true)].into(),
            scoop: Some(Scoop {
                enable: true,
                apps: [("extras/vlc".to_string(), true)].into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let installed: BTreeSet<String> = [
            "winget:Git.Git",
            "winget:Valve.Steam",
            "msstore:9PFXXSHC64H3",
            "scoop:vlc",
            "scoop:ripgrep",
        ]
        .map(String::from)
        .into();
        let mut out = Vec::new();
        resources(&packages, wanted(&packages), &installed, &mut out).unwrap();
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "package scoop:scoop",
                "package winget:git.git",
                "package scoop:extras/vlc",
                "package msstore:9PFXXSHC64H3",
                "package scoop:ripgrep",
                "package winget:Valve.Steam",
            ]
        );
    }
}

#[cfg(test)]
mod wanted_tests {
    use super::*;

    fn want(spec: Spec, install: bool, from: &str) -> Wanted {
        Wanted {
            spec,
            install,
            from: from.into(),
            uninstaller: None,
        }
    }

    #[test]
    fn a_package_asked_for_twice_is_one_resource() {
        let mut out = Vec::new();
        let wanted = vec![
            want(Spec::Winget("Git.Git".into()), true, "packages.winget"),
            want(Spec::Winget("git.git".into()), true, "programs.git"),
        ];
        resources(&Packages::default(), wanted, &BTreeSet::new(), &mut out).unwrap();
        assert_eq!(out.len(), 1);
    }

    fn with_scoop(enable: bool) -> Packages {
        Packages {
            scoop: Some(Scoop {
                enable,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn error(packages: &Packages, extra: Vec<Wanted>) -> String {
        let mut all = wanted(packages);
        all.extend(extra);
        resources(packages, all, &BTreeSet::new(), &mut Vec::new())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn scoop_itself_comes_before_buckets_and_apps() {
        let mut packages = with_scoop(true);
        let scoop = packages.scoop.as_mut().unwrap();
        scoop.buckets.insert("extras".into(), Bucket::Known(true));
        let mut all = vec![want(Spec::Scoop("ripgrep".into()), true, "x")];
        all.extend(wanted(&packages));
        let mut out = Vec::new();
        resources(&packages, all, &BTreeSet::new(), &mut out).unwrap();
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "package scoop:scoop",
                "scoop bucket extras",
                "package scoop:ripgrep"
            ]
        );
    }

    #[test]
    fn scoop_enable_installs_or_uninstalls_scoop() {
        for enable in [true, false] {
            let packages = with_scoop(enable);
            let mut out = Vec::new();
            resources(&packages, wanted(&packages), &BTreeSet::new(), &mut out).unwrap();
            assert_eq!(out[0].label(), "package scoop:scoop");
        }
        // Without a scoop section, scoop isn't managed.
        let mut out = Vec::new();
        resources(&Packages::default(), Vec::new(), &BTreeSet::new(), &mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn using_scoop_needs_enable_true() {
        let app = || vec![want(Spec::Scoop("git".into()), true, "programs.git")];
        assert_eq!(
            error(&Packages::default(), app()),
            "programs.git needs scoop; add `packages.scoop.enable: true`"
        );
        assert_eq!(
            error(&with_scoop(false), app()),
            "programs.git needs scoop, but packages.scoop.enable is false"
        );
        let mut packages = with_scoop(false);
        let scoop = packages.scoop.as_mut().unwrap();
        scoop.buckets.insert("extras".into(), Bucket::Known(true));
        assert_eq!(
            error(&packages, Vec::new()),
            "packages.scoop.buckets[\"extras\"] needs scoop, but packages.scoop.enable is false"
        );
        // Uninstalling scoop apps doesn't need scoop.
        let gone = vec![want(Spec::Scoop("ripgrep".into()), false, "x")];
        let mut out = Vec::new();
        resources(&Packages::default(), gone, &BTreeSet::new(), &mut out).unwrap();
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn install_and_uninstall_of_one_package_conflict() {
        let wanted = vec![
            want(Spec::Scoop("extras/git".into()), true, "packages.scoop"),
            want(Spec::Scoop("git".into()), false, "programs.git"),
        ];
        assert_eq!(
            error(&with_scoop(true), wanted),
            "packages.scoop says to install scoop:git, but programs.git says to uninstall it"
        );
    }
}
