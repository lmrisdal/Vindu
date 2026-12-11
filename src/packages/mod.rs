//! `packages` section: apps from winget, the Microsoft Store, scoop and
//! GitHub releases, and app packages to remove, one map per package
//! manager, keyed by that manager's own id.

pub mod appx;
pub mod github;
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
    /// `Git.Git`). `true` installs the app, `false` uninstalls it; an object
    /// with `enable` also takes extra arguments for `winget install`.
    #[serde(default)]
    pub winget: BTreeMap<String, WingetApp>,

    /// Microsoft Store apps, installed with winget, keyed by Store id (e.g.
    /// `9PFXXSHC64H3`). `true` installs the app, `false` uninstalls it.
    #[serde(default)]
    pub msstore: BTreeMap<String, bool>,

    /// scoop itself, its buckets and apps, installed for the current user.
    pub scoop: Option<Scoop>,

    /// Portable apps from GitHub releases, keyed by `owner/repo`, installed
    /// for the current user in `%LOCALAPPDATA%\vindu\apps\<repo>` and added
    /// to the user PATH. `true` installs the latest release and keeps it up
    /// to date, `false` uninstalls the app. The release file must be a
    /// single `.exe` (saved as `<repo>.exe`) or a `.zip`; installers are not
    /// supported.
    #[serde(default)]
    pub github: BTreeMap<String, GithubApp>,

    /// App packages (Appx/MSIX), such as the apps that come with Windows or
    /// with the PC, keyed by package name (e.g. `Microsoft.BingNews`; see
    /// `Get-AppxPackage`). Names match exactly, in any case. `false` removes
    /// the app for every user, and its provisioned copy so it doesn't come
    /// back for new users or after feature updates; needs admin. `true`
    /// only checks that the app is installed: vindu can't install app
    /// packages, so install a missing one from the Store with `msstore`.
    /// Dropping an entry leaves the app as it is.
    #[serde(default)]
    pub appx: BTreeMap<String, bool>,
}

/// An app from the winget repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum WingetApp {
    /// `true` to install the app, `false` to uninstall it.
    Enabled(bool),
    /// Whether to install the app, and how.
    Options(WingetOptions),
}

impl WingetApp {
    pub fn enable(&self) -> bool {
        match self {
            WingetApp::Enabled(enable) => *enable,
            WingetApp::Options(options) => options.enable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WingetOptions {
    /// `true` installs the app, `false` uninstalls it.
    pub enable: bool,
    /// Extra arguments for `winget install`, after the ones vindu always
    /// passes (`--exact --silent --source winget --accept-package-agreements
    /// --accept-source-agreements --disable-interactivity`). Giving one of
    /// those yourself replaces it, and `--interactive` replaces `--silent`.
    /// Only used when installing.
    #[serde(default)]
    #[schemars(example = ["--location", "D:\\Games\\Battle.net"])]
    pub args: Vec<String>,
}

/// An app from GitHub releases.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum GithubApp {
    /// `true` to install the latest release, `false` to uninstall the app.
    Enabled(bool),
    /// Which file or release to install.
    Options(GithubOptions),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GithubOptions {
    /// The release file to install, by name; `*` matches any text. Needed
    /// when the release has more than one file for 64-bit Windows. Default:
    /// the single `.exe` or `.zip` for 64-bit Windows.
    #[schemars(example = "*x86_64-pc-windows-msvc.zip")]
    pub asset: Option<String>,
    /// The release to install, by tag. Default: the latest release, updated
    /// on every apply.
    #[schemars(example = "v1.2.0")]
    pub version: Option<String>,
    /// The SHA-256 the release file must have, so it can't change without
    /// you noticing. Only with `version`. Leave it empty (`""`) and `plan`
    /// says what it is.
    pub sha256: Option<String>,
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
    Github(github::Repo),
}

impl Spec {
    /// Its key in the state file, e.g. `winget:Git.Git` or `scoop:vlc`.
    pub fn key(&self) -> String {
        match self {
            Spec::Winget(id) => format!("winget:{id}"),
            Spec::Msstore(id) => format!("msstore:{id}"),
            Spec::Scoop(name) => scoop::key(name),
            Spec::Github(repo) => github::key(&repo.repo),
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
            "github" => Spec::Github(github::Repo::parse(&id)?),
            _ => return None,
        })
    }

    /// `args`: extra arguments for `winget install` (winget packages only).
    fn resource(self, install: bool, dropped: bool, args: Vec<String>) -> Box<dyn Resource> {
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
            Spec::Github(repo) => return Box::new(github::App::new(repo, install, dropped)),
        };
        Box::new(winget::Package {
            id,
            source,
            install,
            dropped,
            args,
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
pub fn wanted(packages: &Packages) -> Result<Vec<Wanted>> {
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
    for (id, app) in &packages.winget {
        out.push(Wanted {
            spec: Spec::Winget(id.clone()),
            install: app.enable(),
            from: format!("packages.winget[\"{id}\"]"),
            uninstaller: None,
        });
    }
    let sections = [
        (
            "msstore",
            &packages.msstore,
            Spec::Msstore as fn(String) -> Spec,
        ),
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
    for (repo, app) in &packages.github {
        let from = format!("packages.github[\"{repo}\"]");
        let Some(mut spec) = github::Repo::parse(repo) else {
            bail!("{from}: expected owner/repo");
        };
        let install = match app {
            GithubApp::Enabled(install) => *install,
            GithubApp::Options(options) => {
                if options.sha256.is_some() && options.version.is_none() {
                    bail!("{from}: `sha256` needs `version`, since the latest release changes");
                }
                spec.asset.clone_from(&options.asset);
                spec.version.clone_from(&options.version);
                spec.sha256 = options.sha256.as_ref().map(|h| h.trim().to_lowercase());
                true
            }
        };
        out.push(Wanted {
            spec: Spec::Github(spec),
            install,
            from,
            uninstaller: None,
        });
    }
    Ok(out)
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
    let mut wanted = wanted;
    merge_github_options(&mut wanted)?;
    let (scoop_itself, rest): (Vec<Wanted>, Vec<Wanted>) =
        wanted.into_iter().partition(|w| is_scoop(&w.spec));

    // By lowercased state key, so a package asked for twice is one resource.
    let mut listed: HashMap<String, Wanted> = HashMap::new();
    // `winget install` arguments by lowercased state key, so a program's
    // winget package gets them too.
    let args: HashMap<String, Vec<String>> = packages
        .winget
        .iter()
        .filter_map(|(id, app)| match app {
            WingetApp::Options(o) if !o.args.is_empty() => Some((
                Spec::Winget(id.clone()).key().to_lowercase(),
                o.args.clone(),
            )),
            _ => None,
        })
        .collect();
    add_wanted(scoop_itself, &args, &mut listed, out)?;
    // Buckets next: apps may come from them.
    for (name, bucket) in buckets.into_iter().flatten() {
        out.push(Box::new(scoop::BucketResource {
            name: name.clone(),
            bucket: bucket.clone(),
        }));
    }
    add_wanted(rest, &args, &mut listed, out)?;
    for (name, &install) in &packages.appx {
        out.push(Box::new(appx::App {
            name: name.clone(),
            install,
        }));
    }

    for key in installed {
        if listed.contains_key(&key.to_lowercase()) {
            continue;
        }
        if let Some(spec) = Spec::from_key(key) {
            out.push(spec.resource(false, true, Vec::new()));
        }
    }
    Ok(())
}

/// Gives every request for the same GitHub app the `asset`, `version` and
/// `sha256` any of them sets, so a program's `github:` package can take
/// them from `packages.github`. Fails if two set different ones.
fn merge_github_options(wanted: &mut [Wanted]) -> Result<()> {
    const FIELDS: [&str; 3] = ["asset", "version", "sha256"];
    fn fields(repo: &mut github::Repo) -> [&mut Option<String>; 3] {
        [&mut repo.asset, &mut repo.version, &mut repo.sha256]
    }
    // By lowercased key: the merged fields and where they were first set.
    let mut merged: HashMap<String, ([Option<String>; 3], String)> = HashMap::new();
    for want in wanted.iter_mut().filter(|w| w.install) {
        let key = want.spec.key();
        let Spec::Github(repo) = &mut want.spec else {
            continue;
        };
        let (chosen, first) = merged
            .entry(key.to_lowercase())
            .or_insert_with(|| (Default::default(), want.from.clone()));
        for ((field, ours), theirs) in FIELDS.iter().zip(fields(repo)).zip(chosen.iter_mut()) {
            match (&*ours, &*theirs) {
                (Some(a), Some(b)) if a != b => bail!(
                    "{first} and {} give different `{field}` for {key}",
                    want.from
                ),
                (Some(a), None) => *theirs = Some(a.clone()),
                _ => {}
            }
        }
    }
    for want in wanted.iter_mut() {
        let key = want.spec.key().to_lowercase();
        if let (Spec::Github(repo), Some((chosen, _))) = (&mut want.spec, merged.get(&key)) {
            for (field, value) in fields(repo).into_iter().zip(chosen) {
                field.clone_from(value);
            }
        }
    }
    Ok(())
}

/// One resource per wanted package not already in `listed`. Fails if two
/// places disagree on whether to install the same package.
fn add_wanted(
    wanted: Vec<Wanted>,
    args: &HashMap<String, Vec<String>>,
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
            _ => {
                let args = args.get(&key).cloned().unwrap_or_default();
                out.push(want.spec.clone().resource(want.install, false, args));
            }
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
            winget: [("git.git".to_string(), WingetApp::Enabled(true))].into(),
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
        let packages = Packages {
            appx: [("Microsoft.BingNews".to_string(), false)].into(),
            ..packages
        };
        let mut out = Vec::new();
        resources(&packages, wanted(&packages).unwrap(), &installed, &mut out).unwrap();
        let labels: Vec<String> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "package scoop:scoop",
                "package winget:git.git",
                "package scoop:extras/vlc",
                "package appx:Microsoft.BingNews",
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
        let mut all = wanted(packages).unwrap();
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
        all.extend(wanted(&packages).unwrap());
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
            resources(
                &packages,
                wanted(&packages).unwrap(),
                &BTreeSet::new(),
                &mut out,
            )
            .unwrap();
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
    fn github_options_apply_to_every_request() {
        let repo = |asset: Option<&str>| {
            let mut repo = github::Repo::parse("sharkdp/fd").unwrap();
            repo.asset = asset.map(String::from);
            Spec::Github(repo)
        };
        let mut wanted = vec![
            want(repo(None), true, "programs.fd"),
            want(repo(Some("*msvc.zip")), true, "packages.github"),
        ];
        merge_github_options(&mut wanted).unwrap();
        assert_eq!(wanted[0].spec, repo(Some("*msvc.zip")));
        let mut pinned = github::Repo::parse("sharkdp/fd").unwrap();
        pinned.sha256 = Some("abc".into());
        let mut with_hash = vec![
            want(Spec::Github(pinned.clone()), true, "packages.github"),
            want(repo(None), true, "programs.fd"),
        ];
        merge_github_options(&mut with_hash).unwrap();
        assert_eq!(with_hash[1].spec, Spec::Github(pinned));
        wanted.push(want(repo(Some("*gnu.zip")), true, "x"));
        assert!(merge_github_options(&mut wanted).is_err());
    }

    #[test]
    fn github_sha256_needs_version() {
        let packages = |options: &str| -> Packages {
            serde_norway::from_str(&format!("github:\n  sharkdp/fd: {options}")).unwrap()
        };
        let err = wanted(&packages("{sha256: abc}")).unwrap_err().to_string();
        assert!(err.contains("`sha256` needs `version`"), "{err}");
        let found = wanted(&packages("{version: v1, sha256: ' ABC '}")).unwrap();
        let Spec::Github(repo) = &found[0].spec else {
            panic!("not a github package");
        };
        assert_eq!(repo.sha256.as_deref(), Some("abc"));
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
