//! What vindu sets up inside a distro: the default user, `/etc/wsl.conf`,
//! apt packages, Docker, git settings, cloned repositories and scripts, in that order.
//!
//! All of these run commands in the distro through `wsl.exe`. While the
//! distro is not installed yet (on a fresh machine, during `plan`) they don't
//! try, and show that they will be done after the distro is installed.

use std::collections::HashSet;
use std::io::Write as _;
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};

use super::{DistroOptions, ScriptSource, check_output, distro_key, is_registered, wsl_ok};
use crate::programs::git::GitFile;
use crate::resource::{Context, Effect, Resource, Status};

/// Where vindu keeps a copy of each script that ran, inside the distro.
const SCRIPTS: &str = "/var/lib/vindu/scripts";

pub fn resources(distro: &str, o: &DistroOptions, out: &mut Vec<Box<dyn Resource>>) -> Result<()> {
    if let Some(user) = &o.user {
        out.push(Box::new(DistroUser {
            distro: distro.into(),
            user: user.clone(),
        }));
    }

    let bool = |b: Option<bool>| b.map(|b| b.to_string());
    let typed = [
        ("boot", "systemd", bool(o.enable_systemd)),
        ("interop", "enabled", bool(o.enable_interop)),
        ("interop", "appendWindowsPath", bool(o.enable_windows_path)),
        ("automount", "enabled", bool(o.enable_automount)),
        ("network", "hostname", o.hostname.clone()),
    ];
    let raw = o.wsl_conf.iter().flat_map(|(section, keys)| {
        keys.iter()
            .map(move |(key, value)| (section.as_str(), key.as_str(), Some(value.to_string())))
    });
    let mut seen = HashSet::new();
    for (section, key, value) in typed.into_iter().chain(raw) {
        let Some(value) = value else { continue };
        if !seen.insert((section.to_lowercase(), key.to_lowercase())) {
            bail!("wsl.conf [{section}] {key} is set twice (by an option and in wslConf)");
        }
        out.push(Box::new(WslConfKey {
            distro: distro.into(),
            section: section.into(),
            key: key.into(),
            value,
        }));
    }

    for package in o.apt.keys() {
        out.push(Box::new(AptPackage {
            distro: distro.into(),
            package: package.clone(),
        }));
    }

    match o.docker {
        Some(true) => {
            if o.enable_systemd != Some(true) {
                bail!("docker needs `enableSystemd: true`");
            }
            out.push(Box::new(DockerEngine {
                distro: distro.into(),
            }));
            out.push(Box::new(DockerGroup {
                distro: distro.into(),
                user: o.user.clone(),
            }));
        }
        Some(false) => bail!("`docker: false` (uninstall) is not supported; remove it instead"),
        None => {}
    }

    if let Some(git) = &o.git {
        let file = GitFile::Distro {
            distro: distro.into(),
            user: o.user.clone(),
        };
        git.resources(&format!("wsl distro {distro} git"), &file, out)?;
    }

    for (path, url) in &o.repos {
        if !(path == "~" || path.starts_with("~/") || path.starts_with('/')) {
            bail!("repo path `{path}` must start with `~/` or `/`");
        }
        out.push(Box::new(Repo {
            distro: distro.into(),
            user: o.user.clone(),
            path: path.clone(),
            url: url.clone(),
        }));
    }

    for (name, script) in &o.scripts {
        let valid = !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if !valid {
            bail!("script name `{name}` may only use letters, digits, `-`, `_` and `.`");
        }
        out.push(Box::new(ScriptRun {
            distro: distro.into(),
            name: name.clone(),
            source: script.source().with_context(|| format!("script {name}"))?,
            user: script.user().or(o.user.as_deref()).map(str::to_string),
        }));
    }
    Ok(())
}

/// A command run in `distro` as `user` (`None`: the default user), with
/// `args` run directly, not through a shell. `home` starts it in the user's
/// home folder.
fn command(distro: &str, user: Option<&str>, home: bool, args: &[&str]) -> Command {
    let mut cmd = Command::new("wsl.exe");
    cmd.env("WSL_UTF8", "1").args(["--distribution", distro]);
    if let Some(user) = user {
        cmd.args(["--user", user]);
    }
    if home {
        cmd.args(["--cd", "~"]);
    }
    cmd.arg("--exec").args(args);
    cmd
}

/// Runs `sh -c script` as root in `distro`, with `args` as `$1`, `$2`, ...
/// and `stdin` as its input, and returns its output.
fn root_sh(distro: &str, script: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<String> {
    sh(distro, Some("root"), script, args, stdin)
}

/// Like `root_sh`, as `user` (`None`: the default user).
fn sh(
    distro: &str,
    user: Option<&str>,
    script: &str,
    args: &[&str],
    stdin: Option<&[u8]>,
) -> Result<String> {
    let mut all = vec!["sh", "-c", script, "sh"];
    all.extend_from_slice(args);
    let mut cmd = command(distro, user, false, &all);
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("could not run wsl.exe")?;
    if let Some(input) = stdin {
        let mut pipe = child.stdin.take().expect("stdin is piped");
        pipe.write_all(input)
            .context("could not send input to wsl.exe")?;
    }
    let output = child.wait_with_output().context("could not run wsl.exe")?;
    check_output(&format!("in {distro}: {}", first_line(script)), output)
}

fn first_line(script: &str) -> &str {
    script.lines().next().unwrap_or("").trim()
}

/// What a resource in a distro that isn't installed yet will do.
fn after_install(to: impl Into<String>) -> Status {
    Status::Change {
        from: None,
        to: format!("{} (after the distro is installed)", to.into()),
    }
}

/// The login name of `user` (`None`: the distro's default user), or `None`
/// if that user doesn't exist yet.
fn find_user(distro: &str, user: Option<&str>) -> Result<Option<String>> {
    let out = match user {
        Some(user) => root_sh(distro, r#"id -un "$1" 2>/dev/null || true"#, &[user], None)?,
        None => sh(distro, None, "id -un", &[], None)?,
    };
    let name = out.trim();
    Ok((!name.is_empty()).then(|| name.to_string()))
}

/// Like `find_user`, for apply, when the user must exist by now.
fn user_name(distro: &str, user: Option<&str>) -> Result<String> {
    find_user(distro, user)?
        .with_context(|| format!("user {} does not exist in {distro}", user.unwrap_or("")))
}

/// For a resource that belongs to `user` in `distro`: what it will do (`to`)
/// while the distro or the user isn't there yet, so there is nothing to
/// check. `None` once both exist.
pub fn pending(distro: &str, user: Option<&str>, to: &str) -> Result<Option<Status>> {
    if !is_registered(distro) {
        return Ok(Some(after_install(to)));
    }
    if find_user(distro, user)?.is_none() {
        return Ok(Some(Status::Change {
            from: None,
            to: format!("{to} (after the user is created)"),
        }));
    }
    Ok(None)
}

/// Shell code that sets `h` to the home folder of user `$1`.
const HOME: &str = r#"h=$(getent passwd "$1" | cut -d: -f6); [ -n "$h" ] || exit 1"#;

/// The file at `name` (relative to the home folder) of `user`, or "" if
/// it doesn't exist.
pub fn read_home_file(distro: &str, user: Option<&str>, name: &str) -> Result<String> {
    let user = user_name(distro, user)?;
    root_sh(
        distro,
        &format!(r#"{HOME}; cat -- "$h/$2" 2>/dev/null; true"#),
        &[&user, name],
        None,
    )
}

/// Writes `text` to `name` (relative to the home folder) of `user`, owned
/// by that user.
pub fn write_home_file(distro: &str, user: Option<&str>, name: &str, text: &str) -> Result<()> {
    let user = user_name(distro, user)?;
    root_sh(
        distro,
        // The group is named: uutils' `chown user:` (Ubuntu 25.10+) doesn't
        // fall back to the user's login group as GNU's does.
        &format!(r#"{HOME}; cat > "$h/$2" && chown "$1:$(id -gn "$1")" "$h/$2""#),
        &[&user, name],
        Some(text.as_bytes()),
    )?;
    Ok(())
}

/// Installed dpkg packages in `distro`, from one `dpkg-query` per run.
fn apt_installed<'a>(ctx: &'a mut Context, distro: &str) -> Result<&'a mut HashSet<String>> {
    let id = distro.to_lowercase();
    if !ctx.wsl.apt.contains_key(&id) {
        let out = root_sh(
            distro,
            r#"dpkg-query -W -f='${Package}\t${db:Status-Status}\n'"#,
            &[],
            None,
        )
        .context("apt packages need a Debian-based distro")?;
        let installed = out
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter(|(_, status)| *status == "installed")
            .map(|(name, _)| name.to_string())
            .collect();
        ctx.wsl.apt.insert(id.clone(), installed);
    }
    Ok(ctx.wsl.apt.get_mut(&id).expect("just inserted"))
}

/// `apt-get update`, once per distro and run.
fn apt_update(ctx: &mut Context, distro: &str) -> Result<()> {
    let id = distro.to_lowercase();
    if !ctx.wsl.apt_updated.contains(&id) {
        root_sh(
            distro,
            "DEBIAN_FRONTEND=noninteractive apt-get update -q",
            &[],
            None,
        )?;
        ctx.wsl.apt_updated.insert(id);
    }
    Ok(())
}

/// Before running anything in `distro` during apply: if its `wsl.conf`
/// changed earlier in this run and `--restart-wsl` was given, restart it so
/// the change (e.g. systemd) is in effect.
fn prepare(ctx: &mut Context, distro: &str) -> Result<()> {
    if ctx.restart_wsl && ctx.wsl.needs_restart.remove(&distro.to_lowercase()) {
        println!("    restarting {distro} for its wsl.conf changes");
        wsl_ok(&["--terminate", distro])?;
    }
    Ok(())
}

/// The distro's default user: created if missing, then made the default.
pub struct DistroUser {
    pub distro: String,
    pub user: String,
}

impl DistroUser {
    /// The user's uid, or `None` if there is no such user.
    fn uid(&self) -> Result<Option<u32>> {
        let out = root_sh(
            &self.distro,
            r#"id -u "$1" 2>/dev/null || true"#,
            &[&self.user],
            None,
        )?;
        Ok(out.trim().parse().ok())
    }
}

impl Resource for DistroUser {
    fn label(&self) -> String {
        format!("wsl distro {} user {}", self.distro, self.user)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let Some(key) = distro_key(&self.distro) else {
            return Ok(after_install("create as default user"));
        };
        let Some(uid) = self.uid()? else {
            return Ok(Status::Change {
                from: None,
                to: "create as default user".into(),
            });
        };
        let default = key.get_u32("DefaultUid").unwrap_or(0);
        if default == uid {
            return Ok(Status::Ok);
        }
        let current = root_sh(
            &self.distro,
            r#"id -nu "$1" 2>/dev/null || echo "uid $1""#,
            &[&default.to_string()],
            None,
        )?;
        Ok(Status::Change {
            from: Some(format!("default {}", current.trim())),
            to: "default".into(),
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        root_sh(
            &self.distro,
            r#"id -u "$1" >/dev/null 2>&1 || useradd --create-home --shell /bin/bash "$1" || exit 1
for group in sudo wheel; do
    getent group "$group" >/dev/null && usermod -aG "$group" "$1"
done
true"#,
            &[&self.user],
            None,
        )?;
        wsl_ok(&["--manage", &self.distro, "--set-default-user", &self.user])
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Note(
            "A WSL user vindu creates has no password; set one with `wsl -d <distro> -u root passwd <user>` to use sudo.",
        )]
    }
}

/// One key in the distro's `/etc/wsl.conf`.
pub struct WslConfKey {
    pub distro: String,
    pub section: String,
    pub key: String,
    pub value: String,
}

impl WslConfKey {
    fn read(&self, ctx: &mut Context) -> Result<String> {
        let id = self.distro.to_lowercase();
        if let Some(text) = ctx.wsl.wsl_conf.get(&id) {
            return Ok(text.clone());
        }
        let text = root_sh(
            &self.distro,
            "cat /etc/wsl.conf 2>/dev/null || true",
            &[],
            None,
        )?;
        ctx.wsl.wsl_conf.insert(id, text.clone());
        Ok(text)
    }
}

impl Resource for WslConfKey {
    fn label(&self) -> String {
        format!(
            "wsl distro {} wsl.conf [{}] {}",
            self.distro, self.section, self.key
        )
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        if !is_registered(&self.distro) {
            return Ok(after_install(&self.value));
        }
        let current = crate::formats::ini::get(&self.read(ctx)?, &self.section, &self.key);
        Ok(match current {
            Some(c) if c.eq_ignore_ascii_case(&self.value) => Status::Ok,
            current => Status::Change {
                from: current,
                to: self.value.clone(),
            },
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        let text =
            crate::formats::ini::set(&self.read(ctx)?, &self.section, &self.key, &self.value);
        root_sh(
            &self.distro,
            "cat > /etc/wsl.conf",
            &[],
            Some(text.as_bytes()),
        )?;
        let id = self.distro.to_lowercase();
        ctx.wsl.wsl_conf.insert(id.clone(), text);
        ctx.wsl.needs_restart.insert(id);
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::RestartWsl]
    }
}

/// An apt package in the distro.
pub struct AptPackage {
    pub distro: String,
    pub package: String,
}

impl Resource for AptPackage {
    fn label(&self) -> String {
        format!("wsl distro {} apt {}", self.distro, self.package)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        if !is_registered(&self.distro) {
            return Ok(after_install("install"));
        }
        Ok(
            if apt_installed(ctx, &self.distro)?.contains(&self.package) {
                Status::Ok
            } else {
                Status::Change {
                    from: None,
                    to: "install".into(),
                }
            },
        )
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        apt_update(ctx, &self.distro)?;
        root_sh(
            &self.distro,
            r#"DEBIAN_FRONTEND=noninteractive apt-get install -y -q -- "$1""#,
            &[&self.package],
            None,
        )?;
        apt_installed(ctx, &self.distro)?.insert(self.package.clone());
        Ok(())
    }
}

/// Docker Engine from the distro's own packages. The `docker.io` package
/// enables its systemd service itself.
pub struct DockerEngine {
    pub distro: String,
}

impl Resource for DockerEngine {
    fn label(&self) -> String {
        format!("wsl distro {} docker", self.distro)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        if !is_registered(&self.distro) {
            return Ok(after_install("install"));
        }
        let installed = apt_installed(ctx, &self.distro)?;
        let has = |p: &str| installed.contains(p);
        // Compose is `docker-compose-v2` in Ubuntu, `docker-compose` in Debian.
        let compose = has("docker-compose-v2") || has("docker-compose");
        Ok(if has("docker.io") && has("docker-buildx") && compose {
            Status::Ok
        } else {
            Status::Change {
                from: None,
                to: "install".into(),
            }
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        apt_update(ctx, &self.distro)?;
        root_sh(
            &self.distro,
            r#"compose=docker-compose-v2
apt-cache show "$compose" >/dev/null 2>&1 || compose=docker-compose
DEBIAN_FRONTEND=noninteractive apt-get install -y -q docker.io docker-buildx "$compose""#,
            &[],
            None,
        )?;
        // Read the package list again, so other resources see what came with it.
        ctx.wsl.apt.remove(&self.distro.to_lowercase());
        Ok(())
    }
}

/// The user in the `docker` group, so `docker` works without sudo.
pub struct DockerGroup {
    pub distro: String,
    pub user: Option<String>,
}

impl Resource for DockerGroup {
    fn label(&self) -> String {
        format!("wsl distro {} docker group", self.distro)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        if let Some(status) = pending(&self.distro, self.user.as_deref(), "add user")? {
            return Ok(status);
        }
        let user = user_name(&self.distro, self.user.as_deref())?;
        let groups = root_sh(&self.distro, r#"id -nG "$1""#, &[&user], None)?;
        Ok(
            if user == "root" || groups.split_whitespace().any(|g| g == "docker") {
                Status::Ok
            } else {
                Status::Change {
                    from: None,
                    to: format!("add {user}"),
                }
            },
        )
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        let user = user_name(&self.distro, self.user.as_deref())?;
        root_sh(
            &self.distro,
            r#"getent group docker >/dev/null || groupadd --system docker || exit 1
usermod -aG docker "$1""#,
            &[&user],
            None,
        )?;
        // A new group takes effect in new sessions.
        ctx.wsl.needs_restart.insert(self.distro.to_lowercase());
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::RestartWsl]
    }
}

/// A git repository, cloned if its folder is missing and left alone after.
pub struct Repo {
    pub distro: String,
    pub user: Option<String>,
    /// `~/...` or an absolute path.
    pub path: String,
    pub url: String,
}

/// Shell code that sets `p` to path `$2`, with `~` as the home folder `h`.
const REPO_PATH: &str = r#"p="$2"; case "$p" in "~") p="$h" ;; "~/"*) p="$h/${p#"~/"}" ;; esac"#;

impl Resource for Repo {
    fn label(&self) -> String {
        format!("wsl distro {} repo {}", self.distro, self.path)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let to = format!("clone {}", self.url);
        if let Some(status) = pending(&self.distro, self.user.as_deref(), &to)? {
            return Ok(status);
        }
        let user = user_name(&self.distro, self.user.as_deref())?;
        let found = root_sh(
            &self.distro,
            &format!(
                r#"{HOME}; {REPO_PATH}
if [ -e "$p/.git" ]; then echo repo
elif [ -n "$(ls -A "$p" 2>/dev/null)" ]; then echo other
fi"#
            ),
            &[&user, &self.path],
            None,
        )?;
        match found.trim() {
            "repo" => Ok(Status::Ok),
            "other" => bail!("{} exists and is not a git repository", self.path),
            _ => Ok(Status::Change { from: None, to }),
        }
    }

    fn shows_output(&self) -> bool {
        true
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        let user = user_name(&self.distro, self.user.as_deref())?;
        // Runs as the user, with output shown, so git can ask for a password.
        // A host seen for the first time is trusted rather than asked about.
        let script = format!(
            r#"{HOME}; {REPO_PATH}
mkdir -p "$(dirname "$p")" || exit 1
GIT_SSH_COMMAND="ssh -o StrictHostKeyChecking=accept-new" git clone -- "$3" "$p""#
        );
        let status = command(
            &self.distro,
            Some(&user),
            true,
            &["sh", "-c", &script, "sh", &user, &self.path, &self.url],
        )
        .status()
        .context("could not run wsl.exe")?;
        if !status.success() {
            bail!("git clone {} failed ({status})", self.url);
        }
        Ok(())
    }
}

/// A script run in the distro. A copy of the last version that ran is kept
/// in the distro; the script runs again when the file differs from it.
pub struct ScriptRun {
    pub distro: String,
    pub name: String,
    pub source: ScriptSource,
    pub user: Option<String>,
}

impl ScriptRun {
    /// The script, with Windows line endings turned into Linux ones.
    fn content(&self) -> Result<String> {
        let text = match &self.source {
            ScriptSource::File(path) => std::fs::read_to_string(path)
                .with_context(|| format!("could not read script {path}"))?,
            ScriptSource::Inline(text) => text.clone(),
        };
        Ok(text.replace("\r\n", "\n"))
    }

    /// The copy of the version that last ran, if any.
    fn last_run(&self) -> Result<Option<String>> {
        // A leading `x` tells an empty copy from a missing one.
        let out = root_sh(
            &self.distro,
            &format!(r#"f="{SCRIPTS}/$1.sh"; [ -f "$f" ] && printf x && cat "$f"; true"#),
            &[&self.name],
            None,
        )?;
        Ok(out.strip_prefix('x').map(str::to_string))
    }
}

impl Resource for ScriptRun {
    fn label(&self) -> String {
        format!("wsl distro {} script {}", self.distro, self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let content = self.content()?;
        if !is_registered(&self.distro) {
            return Ok(after_install("run"));
        }
        Ok(match self.last_run()? {
            Some(last) if last == content => Status::Ok,
            Some(_) => Status::Change {
                from: Some("older version".into()),
                to: "run".into(),
            },
            None => Status::Change {
                from: None,
                to: "run".into(),
            },
        })
    }

    fn shows_output(&self) -> bool {
        true
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        prepare(ctx, &self.distro)?;
        let content = self.content()?;
        let pending = format!("{SCRIPTS}/{}.pending.sh", self.name);
        root_sh(
            &self.distro,
            r#"mkdir -p "$(dirname "$1")" && cat > "$1" && chmod 644 "$1""#,
            &[&pending],
            Some(content.as_bytes()),
        )?;

        // Show the script's output as it runs.
        let status = command(
            &self.distro,
            self.user.as_deref(),
            true,
            &["bash", &pending],
        )
        .status()
        .context("could not run wsl.exe")?;
        if !status.success() {
            bail!("script {} failed ({status})", self.name);
        }

        root_sh(
            &self.distro,
            r#"mv -f "$1" "$2""#,
            &[&pending, &format!("{SCRIPTS}/{}.sh", self.name)],
            None,
        )?;
        Ok(())
    }
}
