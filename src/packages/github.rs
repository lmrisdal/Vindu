//! Portable apps from GitHub releases, for the current user.
//!
//! Each app goes in its own folder, `%LOCALAPPDATA%\vindu\apps\<repo>`, which
//! is added to the user PATH. A release asset is either a single `.exe`
//! (saved as `<repo>.exe`) or a `.zip` (extracted; a single top folder in it
//! is left out). `.vindu.json` in the folder records the repo, release tag
//! and asset, so `check` can tell whether the app is installed and up to
//! date. Installers (`.msi`, setup programs) are not supported.
//!
//! A running exe can't be overwritten but can be renamed, so an update first
//! renames the old files to `*.vindu-old` and deletes the ones it can; the
//! rest are deleted on a later run.

use std::cell::OnceCell;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::http;
use crate::resource::{Context, Effect, Resource, Status, Tracked};

/// The file in an app's folder that says what is installed there.
const MARKER: &str = ".vindu.json";
/// Suffix of old files left behind by an update because they were in use.
const OLD: &str = ".vindu-old";
/// The user's PATH, in the registry.
const ENVIRONMENT: &str = "Environment";

/// An app from GitHub releases, as the config asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// `owner/repo`.
    pub repo: String,
    /// Glob for the release asset to install; `None` picks it.
    pub asset: Option<String>,
    /// Release tag to install; `None` for the latest release.
    pub version: Option<String>,
    /// SHA-256 the release file must have (lowercase hex), with `version`.
    /// Empty to have `plan` say what it is.
    pub sha256: Option<String>,
}

impl Repo {
    /// Checks that `repo` is `owner/repo`.
    pub fn parse(repo: &str) -> Option<Repo> {
        let (owner, name) = repo.split_once('/')?;
        let valid = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        (valid(owner) && valid(name)).then(|| Repo {
            repo: repo.to_string(),
            asset: None,
            version: None,
            sha256: None,
        })
    }

    /// The repository name, which names the app's folder.
    pub fn name(&self) -> &str {
        self.repo
            .split_once('/')
            .map_or(&self.repo, |(_, name)| name)
    }
}

/// Its key in the state file, e.g. `github:sharkdp/fd`.
pub fn key(repo: &str) -> String {
    format!("github:{repo}")
}

/// Where apps are installed: `%LOCALAPPDATA%\vindu\apps`.
fn root() -> Result<PathBuf> {
    let dir = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(dir).join(r"vindu\apps"))
}

/// The folder an app is installed in.
pub fn app_dir(repo: &Repo) -> Result<PathBuf> {
    Ok(root()?.join(repo.name()))
}

/// The folder as it is written in PATH, unexpanded.
fn path_entry(name: &str) -> String {
    format!(r"%LOCALAPPDATA%\vindu\apps\{name}")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Marker {
    repo: String,
    tag: String,
    /// The asset's file name.
    asset: String,
    /// The `asset` glob from the config, if one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pattern: Option<String>,
    /// The SHA-256 of the downloaded file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
}

fn read_marker(dir: &Path) -> Option<Marker> {
    let text = std::fs::read_to_string(dir.join(MARKER)).ok()?;
    serde_json::from_str(&text).ok()
}

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, given by GitHub for assets uploaded since mid-2025.
    #[serde(default)]
    digest: Option<String>,
}

/// A GitHub API token from `GITHUB_TOKEN` or `GH_TOKEN`, if set.
fn token() -> Option<String> {
    ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|t| !t.is_empty()))
}

/// The release `version`, or the latest one.
fn fetch_release(repo: &str, version: Option<&str>) -> Result<Release> {
    let url = match version {
        Some(tag) => format!("https://api.github.com/repos/{repo}/releases/tags/{tag}"),
        None => format!("https://api.github.com/repos/{repo}/releases/latest"),
    };
    let auth = token().map(|t| format!("Bearer {t}"));
    let mut headers = vec![
        ("Accept", "application/vnd.github+json"),
        ("X-GitHub-Api-Version", "2022-11-28"),
    ];
    if let Some(auth) = &auth {
        headers.push(("Authorization", auth));
    }
    let response = http::get(&url, &headers)?;
    match response.status {
        200 => serde_json::from_slice(&response.body)
            .with_context(|| format!("unexpected answer from {url}")),
        404 => match version {
            Some(tag) => bail!("{repo} has no release {tag}"),
            None => bail!("{repo} has no releases, or the repository doesn't exist"),
        },
        403 | 429 if auth.is_none() => bail!(
            "GitHub's limit for unauthenticated requests is reached; \
             set GITHUB_TOKEN to a token to raise it"
        ),
        status => bail!(
            "GitHub answered {status} for {url}: {}",
            String::from_utf8_lossy(&response.body).trim()
        ),
    }
}

/// Whether `name` matches `pattern`, where `*` matches any run of
/// characters and `?` one character. Ignores case.
fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

fn is_portable(name: &str) -> bool {
    let name = name.to_lowercase();
    name.ends_with(".exe") || name.ends_with(".zip")
}

/// The words in an asset's name, lowercased, with `x86_64` and `x86-64`
/// kept as `x64`.
fn words(name: &str) -> Vec<String> {
    let name = name
        .to_lowercase()
        .replace("x86_64", "x64")
        .replace("x86-64", "x64");
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// Words that mark an asset as not for 64-bit Windows on x64, or not
/// portable.
const NOT_FOR_US: [&str; 23] = [
    "linux",
    "darwin",
    "macos",
    "mac",
    "osx",
    "apple",
    "freebsd",
    "netbsd",
    "openbsd",
    "android",
    "arm",
    "arm64",
    "aarch64",
    "armv7",
    "armv6",
    "i386",
    "i686",
    "386",
    "x86",
    "win32",
    "setup",
    "installer",
    "src",
];
const WINDOWS: [&str; 3] = ["windows", "win", "win64"];
const X64: [&str; 3] = ["x64", "amd64", "win64"];

/// The asset to install: the one `pattern` matches, or else the single
/// `.exe` or `.zip` for x64 Windows.
fn choose_asset<'a>(assets: &'a [Asset], pattern: Option<&str>) -> Result<&'a Asset> {
    let names = |list: &[&Asset]| {
        list.iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let all: Vec<&Asset> = assets.iter().collect();
    if all.is_empty() {
        bail!("the release has no files");
    }
    if let Some(pattern) = pattern {
        let found: Vec<&Asset> = all
            .iter()
            .copied()
            .filter(|a| glob_match(pattern, &a.name))
            .collect();
        return match found.as_slice() {
            [one] if is_portable(&one.name) => Ok(one),
            [one] => bail!(
                "{}: only a portable .exe or .zip can be installed",
                one.name
            ),
            [] => bail!(
                "no file matches `{pattern}`; the release has {}",
                names(&all)
            ),
            many => bail!("`{pattern}` matches several files: {}", names(many)),
        };
    }
    let mut found: Vec<&Asset> = all
        .iter()
        .copied()
        .filter(|a| is_portable(&a.name))
        .filter(|a| {
            !words(&a.name)
                .iter()
                .any(|w| NOT_FOR_US.contains(&w.as_str()))
        })
        .collect();
    // Narrow down by what names Windows and x64, when some do.
    for wanted in [&WINDOWS[..], &X64[..]] {
        let narrower: Vec<&Asset> = found
            .iter()
            .copied()
            .filter(|a| words(&a.name).iter().any(|w| wanted.contains(&w.as_str())))
            .collect();
        if !narrower.is_empty() {
            found = narrower;
        }
    }
    match found.as_slice() {
        [one] => Ok(one),
        [] => bail!(
            "no portable Windows .exe or .zip among {}; pick one with `asset`",
            names(&all)
        ),
        many => bail!(
            "several files could be the Windows app: {}; pick one with `asset`",
            names(many)
        ),
    }
}

/// The SHA-256 the release gives for `asset`: GitHub's digest, or else its
/// line in a checksums file (`SHA256SUMS`, `checksums.txt`,
/// `<asset>.sha256`).
fn expected_hash(release: &Release, asset: &Asset) -> Result<Option<String>> {
    if let Some(hex) = github_digest(asset) {
        return Ok(Some(hex));
    }
    let Some(sums) = checksum_file(release, asset) else {
        return Ok(None);
    };
    let response = http::get(&sums.browser_download_url, &[])?;
    if response.status != 200 {
        bail!("could not download {}: {}", sums.name, response.status);
    }
    Ok(find_hash(
        &String::from_utf8_lossy(&response.body),
        &asset.name,
    ))
}

/// The SHA-256 GitHub gives for `asset`, if it has one.
fn github_digest(asset: &Asset) -> Option<String> {
    asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_lowercase)
}

/// The release's checksums file for `asset`, if it has one.
fn checksum_file<'a>(release: &'a Release, asset: &Asset) -> Option<&'a Asset> {
    let own = format!("{}.sha256", asset.name.to_lowercase());
    release.assets.iter().find(|a| {
        let name = a.name.to_lowercase();
        name == own || name.contains("sha256sums") || name.starts_with("checksums")
    })
}

/// The hash for `name` in a checksums file: lines of `<hash> [*]<name>`, or
/// a single hash on its own.
fn find_hash(text: &str, name: &str) -> Option<String> {
    let is_hash = |h: &str| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit());
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    for line in &lines {
        let mut parts = line.split_whitespace();
        let (Some(hash), file) = (parts.next(), parts.next()) else {
            continue;
        };
        match file {
            Some(file) if file.trim_start_matches('*').eq_ignore_ascii_case(name) => {
                return is_hash(hash).then(|| hash.to_lowercase());
            }
            None if lines.len() == 1 && is_hash(hash) => return Some(hash.to_lowercase()),
            _ => {}
        }
    }
    None
}

/// Downloads `asset` and checks it against the release's hash, if any, and
/// against `pinned`, the `sha256` from the config. Returns the file and its
/// SHA-256.
fn download(release: &Release, asset: &Asset, pinned: Option<&str>) -> Result<(Vec<u8>, String)> {
    let response = http::get(&asset.browser_download_url, &[])?;
    if response.status != 200 {
        bail!("could not download {}: {}", asset.name, response.status);
    }
    let actual = http::sha256(&response.body)?;
    if let Some(expected) = expected_hash(release, asset)?
        && actual != expected
    {
        bail!(
            "{} doesn't match its checksum (expected {expected}, got {actual})",
            asset.name
        );
    }
    if let Some(pinned) = pinned
        && actual != pinned
    {
        bail!(
            "{} has sha256 {actual}, but the config says {pinned}; it was replaced \
             after you pinned it",
            asset.name
        );
    }
    Ok((response.body, actual))
}

/// Writes the asset's files into `dir`: an `.exe` as `<name>.exe`, a
/// `.zip` extracted.
fn unpack(asset: &str, data: Vec<u8>, name: &str, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    if !asset.to_lowercase().ends_with(".zip") {
        std::fs::write(dir.join(format!("{name}.exe")), data)?;
        return Ok(());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).context("not a valid zip file")?;
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let Some(path) = entry.enclosed_name() else {
            bail!(
                "{asset} has a file outside its folder: {}",
                entry.name().unwrap_or_default()
            );
        };
        files.push((i, path, entry.is_dir()));
    }
    let top = single_top_folder(files.iter().map(|(_, p, d)| (p.as_path(), *d)));
    for (i, path, is_dir) in files {
        let path = match &top {
            Some(top) => path.strip_prefix(top).unwrap_or(&path).to_path_buf(),
            None => path,
        };
        if path.as_os_str().is_empty() {
            continue;
        }
        let target = dir.join(&path);
        if is_dir {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut entry = zip.by_index(i)?;
        let mut out = std::fs::File::create(&target)
            .with_context(|| format!("could not write {}", target.display()))?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

/// The folder everything in a zip is in, if there is exactly one.
fn single_top_folder<'a>(entries: impl Iterator<Item = (&'a Path, bool)>) -> Option<PathBuf> {
    let mut top: Option<PathBuf> = None;
    for (path, is_dir) in entries {
        let mut parts = path.components();
        let first = PathBuf::from(parts.next()?.as_os_str());
        // A file at the top level means there is no single folder.
        if parts.next().is_none() && !is_dir {
            return None;
        }
        match &top {
            Some(t) if *t != first => return None,
            _ => top = Some(first),
        }
    }
    top
}

/// Every file under `dir`.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

/// Removes empty folders under `dir` (not `dir` itself).
fn remove_empty_dirs(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty_dirs(&entry.path());
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

/// Whether `file` could be deleted now. A running program can't be opened
/// for writing; opening it (without truncating) changes nothing.
fn deletable(file: &Path) -> bool {
    std::fs::OpenOptions::new().write(true).open(file).is_ok()
}

/// The `*.vindu-old` files a previous update left behind that can be
/// deleted now.
fn deletable_old_files(dir: &Path) -> Vec<PathBuf> {
    files_in(dir)
        .into_iter()
        .filter(|f| f.to_string_lossy().ends_with(OLD) && deletable(f))
        .collect()
}

/// Deletes the `*.vindu-old` files a previous update left behind.
fn delete_old_files(dir: &Path) {
    for file in files_in(dir) {
        if file.to_string_lossy().ends_with(OLD) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Replaces what is in `dir` with what is in `new`, which is removed.
/// Files that are in use are renamed out of the way.
fn replace_contents(dir: &Path, new: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    delete_old_files(dir);
    for file in files_in(dir) {
        if file.to_string_lossy().ends_with(OLD) {
            continue;
        }
        if std::fs::remove_file(&file).is_err() {
            let mut old = file.clone().into_os_string();
            old.push(OLD);
            std::fs::rename(&file, &old)
                .with_context(|| format!("could not replace {}", file.display()))?;
        }
    }
    for file in files_in(new) {
        let target = dir.join(file.strip_prefix(new)?);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&file, &target)
            .with_context(|| format!("could not write {}", target.display()))?;
    }
    remove_empty_dirs(dir);
    let _ = std::fs::remove_dir_all(new);
    Ok(())
}

/// The user's PATH from the registry, unexpanded.
fn user_path() -> Result<String> {
    let key = windows_registry::CURRENT_USER.create(ENVIRONMENT)?;
    Ok(key.get_string("Path").unwrap_or_default())
}

fn same_dir(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        crate::settings::expand_env(s.trim())
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn on_path(path: &str, entry: &str) -> bool {
    path.split(';').any(|e| same_dir(e, entry))
}

/// `path` with `entry` added at the end, or removed.
fn edit_path(path: &str, entry: &str, add: bool) -> String {
    let mut entries: Vec<&str> = path
        .split(';')
        .filter(|e| !e.is_empty() && !same_dir(e, entry))
        .collect();
    if add {
        entries.push(entry);
    }
    entries.join(";")
}

fn set_on_path(entry: &str, add: bool) -> Result<()> {
    let path = user_path()?;
    if on_path(&path, entry) == add {
        return Ok(());
    }
    let key = windows_registry::CURRENT_USER.create(ENVIRONMENT)?;
    key.set_expand_string("Path", edit_path(&path, entry, add))
        .context("could not change the user PATH")
}

/// What `packages.github` would be to keep the apps installed here.
pub fn capture() -> Result<std::collections::BTreeMap<String, Option<String>>> {
    let mut out = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(root()?).into_iter().flatten().flatten() {
        if let Some(marker) = read_marker(&entry.path()) {
            out.insert(marker.repo, marker.pattern);
        }
    }
    Ok(out)
}

/// An app from a GitHub release.
pub struct App {
    pub repo: Repo,
    /// `false` to make sure the app is not installed.
    pub install: bool,
    /// Uninstalled because it left the config.
    pub dropped: bool,
    /// The release to install, looked up once.
    release: OnceCell<Release>,
}

impl App {
    pub fn new(repo: Repo, install: bool, dropped: bool) -> App {
        App {
            repo,
            install,
            dropped,
            release: OnceCell::new(),
        }
    }

    fn dir(&self) -> Result<PathBuf> {
        app_dir(&self.repo)
    }

    fn release(&self) -> Result<&Release> {
        if let Some(release) = self.release.get() {
            return Ok(release);
        }
        let release = fetch_release(&self.repo.repo, self.repo.version.as_deref())?;
        Ok(self.release.get_or_init(|| release))
    }

    /// The installed marker, failing if the folder holds another repo's app.
    fn installed(&self) -> Result<Option<Marker>> {
        let marker = read_marker(&self.dir()?);
        if let Some(m) = &marker
            && !m.repo.eq_ignore_ascii_case(&self.repo.repo)
        {
            bail!(
                "{} already holds {}; two apps can't share a repository name",
                self.dir()?.display(),
                m.repo
            );
        }
        Ok(marker)
    }

    /// Whether the installed release is the one wanted. A pinned version
    /// that is installed needs no request to GitHub.
    fn up_to_date(&self, marker: &Marker) -> Result<bool> {
        if self
            .repo
            .sha256
            .as_ref()
            .is_some_and(|h| marker.sha256.as_ref() != Some(h))
        {
            return Ok(false);
        }
        let pattern_ok = self
            .repo
            .asset
            .as_deref()
            .is_none_or(|p| glob_match(p, &marker.asset));
        if pattern_ok
            && marker.pattern == self.repo.asset
            && let Some(version) = &self.repo.version
        {
            return Ok(*version == marker.tag);
        }
        let release = self.release()?;
        let asset = choose_asset(&release.assets, self.repo.asset.as_deref())?;
        Ok(release.tag_name == marker.tag
            && asset.name == marker.asset
            && marker.pattern == self.repo.asset)
    }
}

impl App {
    /// The file to install, checked against `sha256` as far as possible
    /// before downloading it, and what `plan` adds when nothing can check
    /// the download.
    fn chosen_asset(&self) -> Result<(&Release, &Asset, &'static str)> {
        let release = self.release()?;
        let asset = choose_asset(&release.assets, self.repo.asset.as_deref())?;
        let digest = github_digest(asset);
        match self.repo.sha256.as_deref() {
            Some("") => {
                let actual = match digest {
                    Some(digest) => digest,
                    None => download(release, asset, None)?.1,
                };
                bail!(
                    "{} has sha256 {actual}; check it, then set `sha256: {actual}`",
                    asset.name
                );
            }
            Some(pinned) => {
                if let Some(digest) = digest
                    && digest != pinned
                {
                    bail!(
                        "{} has sha256 {digest} on GitHub, but the config says {pinned}; \
                         it was replaced after you pinned it",
                        asset.name
                    );
                }
                Ok((release, asset, ""))
            }
            None if digest.is_none() && checksum_file(release, asset).is_none() => {
                Ok((release, asset, " (no checksum to verify against)"))
            }
            None => Ok((release, asset, "")),
        }
    }
}

impl Resource for App {
    fn label(&self) -> String {
        format!("package {}", key(&self.repo.repo))
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let marker = self.installed()?;
        let entry = path_entry(self.repo.name());
        if !self.install {
            return Ok(if marker.is_some() {
                Status::Remove {
                    what: super::uninstall(self.dropped),
                }
            } else {
                Status::Ok
            });
        }
        if self.repo.sha256.as_deref() == Some("") {
            self.chosen_asset()?;
        }
        match marker {
            None => {
                let (release, _, note) = self.chosen_asset()?;
                Ok(Status::Change {
                    from: None,
                    to: format!("install {}{note}", release.tag_name),
                })
            }
            Some(m) if !self.up_to_date(&m)? => {
                let (release, asset, note) = self.chosen_asset()?;
                // File names usually carry the version, so the file is only
                // worth showing when the choice of file changed.
                let to = if m.pattern == self.repo.asset && release.tag_name != m.tag {
                    release.tag_name.clone()
                } else {
                    format!("{} ({})", release.tag_name, asset.name)
                };
                Ok(Status::Change {
                    from: Some(m.tag),
                    to: format!("{to}{note}"),
                })
            }
            Some(_) if !on_path(&user_path()?, &entry) => Ok(Status::Change {
                from: Some("not on PATH".into()),
                to: "add to PATH".into(),
            }),
            Some(_) => {
                let old = deletable_old_files(&self.dir()?).len();
                Ok(if old == 0 {
                    Status::Ok
                } else {
                    Status::Change {
                        from: Some(format!("{old} old file(s) left by an update")),
                        to: "delete them".into(),
                    }
                })
            }
        }
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let dir = self.dir()?;
        let entry = path_entry(self.repo.name());
        if !self.install {
            set_on_path(&entry, false)?;
            delete_old_files(&dir);
            for file in files_in(&dir) {
                if file.file_name().is_some_and(|n| n == MARKER) {
                    continue;
                }
                std::fs::remove_file(&file).with_context(|| {
                    format!("could not delete {} (is it running?)", file.display())
                })?;
            }
            return std::fs::remove_dir_all(&dir)
                .with_context(|| format!("could not delete {}", dir.display()));
        }
        let current = self.installed()?;
        if current.as_ref().map_or(Ok(false), |m| self.up_to_date(m))? {
            delete_old_files(&dir);
            return set_on_path(&entry, true);
        }
        let (release, asset, _) = self.chosen_asset()?;
        let (data, sha256) = download(release, asset, self.repo.sha256.as_deref())?;
        let staging = root()?.join(format!(".{}.new", self.repo.name()));
        let _ = std::fs::remove_dir_all(&staging);
        unpack(&asset.name, data, self.repo.name(), &staging)
            .with_context(|| format!("could not unpack {}", asset.name))?;
        let marker = Marker {
            repo: self.repo.repo.clone(),
            tag: release.tag_name.clone(),
            asset: asset.name.clone(),
            pattern: self.repo.asset.clone(),
            sha256: Some(sha256),
        };
        std::fs::write(staging.join(MARKER), serde_json::to_string_pretty(&marker)?)?;
        replace_contents(&dir, &staging)?;
        set_on_path(&entry, true)
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::SettingChange("Environment")]
    }

    fn tracked(&self) -> Option<Tracked> {
        let key = key(&self.repo.repo);
        Some(if self.install {
            Tracked::Installs(key)
        } else if self.dropped {
            Tracked::Dropped(key)
        } else {
            Tracked::Removes(key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets(names: &[&str]) -> Vec<Asset> {
        names
            .iter()
            .map(|n| Asset {
                name: n.to_string(),
                browser_download_url: String::new(),
                digest: None,
            })
            .collect()
    }

    fn chosen(names: &[&str], pattern: Option<&str>) -> Result<String> {
        choose_asset(&assets(names), pattern).map(|a| a.name.clone())
    }

    #[test]
    fn picks_the_windows_x64_asset() {
        let tool = [
            "tool-linux-amd64",
            "tool-linux-arm64",
            "tool-windows-amd64.exe",
            "SHA256SUMS.txt",
        ];
        assert_eq!(chosen(&tool, None).unwrap(), "tool-windows-amd64.exe");
        assert_eq!(chosen(&["tool.exe"], None).unwrap(), "tool.exe");
        let ripgrep = [
            "ripgrep-14.1.1-aarch64-apple-darwin.tar.gz",
            "ripgrep-14.1.1-i686-pc-windows-msvc.zip",
            "ripgrep-14.1.1-x86_64-pc-windows-gnu.zip",
            "ripgrep-14.1.1-x86_64-pc-windows-msvc.zip",
            "ripgrep-14.1.1-x86_64-pc-windows-msvc.zip.sha256",
            "ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz",
        ];
        let err = chosen(&ripgrep, None).unwrap_err().to_string();
        assert!(err.contains("pick one with `asset`"), "{err}");
        assert_eq!(
            chosen(&ripgrep, Some("*x86_64-pc-windows-msvc.zip")).unwrap(),
            "ripgrep-14.1.1-x86_64-pc-windows-msvc.zip"
        );
        assert!(chosen(&["tool-setup.exe", "tool.msi"], None).is_err());
        assert!(chosen(&["tool.msi"], Some("*.msi")).is_err());
    }

    #[test]
    fn globs() {
        assert!(glob_match("*windows*.exe", "Tool-Windows-x64.EXE"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("*.zip", "a.zip.sha256"));
        assert!(glob_match("*", ""));
    }

    #[test]
    fn finds_hashes_in_checksum_files() {
        let h = "a".repeat(64);
        let text = format!("{} other.exe\n{h} *tool.exe\n", "b".repeat(64));
        assert_eq!(find_hash(&text, "tool.exe"), Some(h.clone()));
        assert_eq!(find_hash(&format!("{h}\n"), "tool.exe"), Some(h));
        assert_eq!(find_hash(&text, "missing.exe"), None);
    }

    #[test]
    fn edits_path() {
        let entry = r"%LOCALAPPDATA%\vindu\apps\tool";
        let path = r"C:\bin;%USERPROFILE%\go\bin";
        let added = edit_path(path, entry, true);
        assert_eq!(added, format!(r"{path};{entry}"));
        assert!(on_path(&added, entry));
        assert_eq!(edit_path(&added, entry, false), path);
        // Matched with variables expanded and a trailing backslash ignored.
        let local = std::env::var("LOCALAPPDATA").unwrap();
        assert!(on_path(&format!(r"{local}\vindu\apps\tool\"), entry));
    }

    #[test]
    fn finds_a_single_top_folder() {
        let entries = [
            (Path::new("rg-14"), true),
            (Path::new("rg-14/rg.exe"), false),
            (Path::new("rg-14/doc/README"), false),
        ];
        assert_eq!(
            single_top_folder(entries.into_iter()),
            Some(PathBuf::from("rg-14"))
        );
        let flat = [(Path::new("rg.exe"), false), (Path::new("doc/x"), false)];
        assert_eq!(single_top_folder(flat.into_iter()), None);
    }

    #[test]
    fn repos_are_owner_slash_name() {
        assert_eq!(Repo::parse("sharkdp/fd").unwrap().name(), "fd");
        assert!(Repo::parse("fd").is_none());
        assert!(Repo::parse("a/b/c").is_none());
        assert!(Repo::parse("a/").is_none());
    }
}
