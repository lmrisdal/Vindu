//! `programs.tailscale`: Tailscale, and the preferences its tray menu sets.
//!
//! Preferences are read with `tailscale debug prefs` (and `tailscale status
//! --json` for the exit node's name) and changed with `tailscale set`; the
//! running Tailscale picks them up at once. The login server is Tailscale's
//! `LoginURL` policy in the registry. Signing in is left to the user.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use super::Package;
use super::module::Labeled;
use crate::config::RegistryData;
use crate::packages::{Spec, Wanted};
use crate::registry::{RegistryAbsent, RegistryValue};
use crate::resource::{Context, Resource, Status};

const POLICY_KEY: &str = r"HKLM\SOFTWARE\Policies\Tailscale";

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tailscale {
    /// `true` installs Tailscale and manages the settings below. `false`
    /// uninstalls it.
    pub enable: bool,
    /// The package to install Tailscale from, or `none` to only manage its
    /// settings. Default: `winget:Tailscale.Tailscale`.
    pub package: Option<Package>,
    /// The coordination server to sign in to, e.g.
    /// `https://headscale.example.com` for a Headscale server. Set as
    /// Tailscale's `LoginURL` policy, which needs admin and can't be changed
    /// in the app; it is used the next time you sign in. Empty removes the
    /// policy, going back to Tailscale's own server.
    pub login_server: Option<String>,
    /// "Use Tailscale subnets": reach the subnets other machines in the
    /// tailnet advertise.
    pub use_tailscale_subnets: Option<bool>,
    /// "Use Tailscale DNS settings": use the tailnet's DNS settings,
    /// MagicDNS included.
    pub use_tailscale_dns: Option<bool>,
    /// "Exit node": send internet traffic through this machine, by its name
    /// or Tailscale IP, e.g. `homeserver`; empty for none. Needs you to be
    /// signed in.
    pub exit_node: Option<String>,
    /// "Allow local network access" while using an exit node.
    pub allow_local_network_access: Option<bool>,
    /// "Run exit node": offer this machine as an exit node for the tailnet.
    pub run_exit_node: Option<bool>,
    /// "Allow incoming connections" from other machines in the tailnet.
    pub allow_incoming_connections: Option<bool>,
    /// "Run unattended": stay connected after you sign out of Windows.
    pub run_unattended: Option<bool>,
    /// Install Tailscale updates automatically.
    pub auto_update: Option<bool>,
    /// This machine's name in the tailnet; empty for the Windows computer
    /// name.
    pub hostname: Option<String>,
}

pub fn resources(
    tailscale: &Tailscale,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let default = Spec::Winget("Tailscale.Tailscale".into());
    super::wanted(
        "tailscale",
        default,
        tailscale.enable,
        &tailscale.package,
        packages,
    );
    if !tailscale.enable {
        return Ok(());
    }
    if let Some(server) = &tailscale.login_server {
        let inner: Box<dyn Resource> = if server.is_empty() {
            Box::new(RegistryAbsent::value(POLICY_KEY, "LoginURL")?)
        } else {
            Box::new(RegistryValue::new(
                POLICY_KEY,
                "LoginURL",
                RegistryData::String(server.clone()),
            )?)
        };
        out.push(Box::new(Labeled {
            label: "programs.tailscale.loginServer".into(),
            inner,
        }));
    }
    let flags = [
        (
            "useTailscaleSubnets",
            tailscale.use_tailscale_subnets,
            "/RouteAll",
            "accept-routes",
            false,
        ),
        (
            "useTailscaleDns",
            tailscale.use_tailscale_dns,
            "/CorpDNS",
            "accept-dns",
            false,
        ),
        (
            "allowLocalNetworkAccess",
            tailscale.allow_local_network_access,
            "/ExitNodeAllowLANAccess",
            "exit-node-allow-lan-access",
            false,
        ),
        (
            "allowIncomingConnections",
            tailscale.allow_incoming_connections,
            "/ShieldsUp",
            "shields-up",
            true,
        ),
        (
            "runUnattended",
            tailscale.run_unattended,
            "/ForceDaemon",
            "unattended",
            false,
        ),
        (
            "autoUpdate",
            tailscale.auto_update,
            "/AutoUpdate/Apply",
            "auto-update",
            false,
        ),
    ];
    let mut push = |option: &str, want: Want| {
        out.push(Box::new(Pref {
            label: format!("programs.tailscale.{option}"),
            want,
        }));
    };
    for (option, value, pointer, flag, inverted) in flags {
        if let Some(value) = value {
            push(
                option,
                Want::Flag {
                    pointer,
                    flag,
                    value,
                    inverted,
                },
            );
        }
    }
    if let Some(run) = tailscale.run_exit_node {
        push("runExitNode", Want::RunExitNode(run));
    }
    if let Some(name) = &tailscale.exit_node {
        push("exitNode", Want::ExitNode(name.trim().to_string()));
    }
    if let Some(name) = &tailscale.hostname {
        if name.contains(char::is_whitespace) {
            bail!("programs.tailscale.hostname: {name:?}: expected a name without spaces");
        }
        push("hostname", Want::Hostname(name.clone()));
    }
    Ok(())
}

/// `tailscale.exe`, where its installer puts it.
fn exe() -> Result<PathBuf> {
    let dir = std::env::var_os("ProgramFiles").context("ProgramFiles is not set")?;
    Ok(PathBuf::from(dir).join(r"Tailscale\tailscale.exe"))
}

/// Runs `tailscale` with `args` and returns what it printed.
fn tailscale(args: &[&str]) -> Result<String> {
    let exe = exe()?;
    let output = Command::new(&exe)
        .args(args)
        .output()
        .with_context(|| format!("could not run {}", exe.display()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("tailscale {} failed: {}", args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn json(args: &[&str]) -> Result<Value> {
    serde_json::from_str(&tailscale(args)?)
        .with_context(|| format!("could not read the output of tailscale {}", args.join(" ")))
}

/// What a preference should be.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Want {
    /// A boolean preference at `pointer`, set with `--<flag>`. `inverted`
    /// when the option is its opposite (`allowIncomingConnections` is
    /// `ShieldsUp` off).
    Flag {
        pointer: &'static str,
        flag: &'static str,
        value: bool,
        inverted: bool,
    },
    /// Advertising `0.0.0.0/0` and `::/0`.
    RunExitNode(bool),
    /// The exit node, by name or IP; empty for none.
    ExitNode(String),
    Hostname(String),
}

/// A peer in `tailscale status --json`.
struct Peer {
    id: String,
    host_name: String,
    dns_name: String,
    ips: Vec<String>,
}

impl Peer {
    fn all(status: &Value) -> Vec<Peer> {
        let Some(peers) = status.get("Peer").and_then(Value::as_object) else {
            return Vec::new();
        };
        let text =
            |p: &Value, key: &str| p.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        peers
            .values()
            .map(|p| Peer {
                id: text(p, "ID"),
                host_name: text(p, "HostName"),
                dns_name: text(p, "DNSName"),
                ips: p
                    .get("TailscaleIPs")
                    .and_then(Value::as_array)
                    .map(|ips| {
                        ips.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// Whether `name` (a host name, the first part of the DNS name, or a
    /// Tailscale IP) names this peer.
    fn is(&self, name: &str) -> bool {
        let short = self.dns_name.split('.').next().unwrap_or("");
        self.host_name.eq_ignore_ascii_case(name)
            || short.eq_ignore_ascii_case(name)
            || self.ips.iter().any(|ip| ip == name)
    }
}

fn shown(value: &str) -> String {
    if value.is_empty() {
        "\"\"".into()
    } else {
        value.into()
    }
}

impl Want {
    /// What the preference is now, as shown in the plan, and whether it
    /// matches.
    fn current(&self, prefs: &Value) -> Result<(String, bool)> {
        Ok(match self {
            Want::Flag {
                pointer,
                value,
                inverted,
                ..
            } => {
                let pref = prefs
                    .pointer(pointer)
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let current = pref != *inverted;
                (current.to_string(), current == *value)
            }
            Want::RunExitNode(value) => {
                let routes: Vec<&str> = prefs
                    .get("AdvertiseRoutes")
                    .and_then(Value::as_array)
                    .map(|r| r.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let current = routes.contains(&"0.0.0.0/0") && routes.contains(&"::/0");
                (current.to_string(), current == *value)
            }
            Want::Hostname(name) => {
                let current = prefs.get("Hostname").and_then(Value::as_str).unwrap_or("");
                (shown(current), current == name)
            }
            Want::ExitNode(name) => {
                let text = |key: &str| prefs.get(key).and_then(Value::as_str).unwrap_or("");
                let (id, ip) = (text("ExitNodeID"), text("ExitNodeIP"));
                if id.is_empty() && ip.is_empty() {
                    return Ok((shown(""), name.is_empty()));
                }
                if name.is_empty() {
                    return Ok((if ip.is_empty() { id } else { ip }.to_string(), false));
                }
                let peers = Peer::all(&json(&["status", "--json"])?);
                let found = peers
                    .iter()
                    .find(|p| (!id.is_empty() && p.id == id) || (!ip.is_empty() && p.is(ip)));
                match found {
                    Some(peer) => (peer.host_name.clone(), peer.is(name)),
                    None if ip.is_empty() => (id.to_string(), false),
                    None => (ip.to_string(), ip == name),
                }
            }
        })
    }

    /// What it should be, as shown in the plan.
    fn shown(&self) -> String {
        match self {
            Want::Flag { value, .. } | Want::RunExitNode(value) => value.to_string(),
            Want::ExitNode(name) | Want::Hostname(name) => shown(name),
        }
    }

    /// The `tailscale set` argument that makes the change.
    fn arg(&self) -> String {
        match self {
            Want::Flag {
                flag,
                value,
                inverted,
                ..
            } => format!("--{flag}={}", value != inverted),
            Want::RunExitNode(value) => format!("--advertise-exit-node={value}"),
            Want::ExitNode(name) => format!("--exit-node={name}"),
            Want::Hostname(name) => format!("--hostname={name}"),
        }
    }
}

/// One Tailscale preference.
struct Pref {
    label: String,
    want: Want,
}

impl Resource for Pref {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        if !exe()?.exists() {
            return Ok(Status::Change {
                from: None,
                to: self.want.shown(),
            });
        }
        let (current, ok) = self.want.current(&json(&["debug", "prefs"])?)?;
        Ok(if ok {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current),
                to: self.want.shown(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        tailscale(&["set", &self.want.arg()]).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config() {
        let t: Tailscale = serde_norway::from_str(
            "enable: true\nloginServer: https://hs.example.com\nexitNode: homeserver\nallowIncomingConnections: false\n",
        )
        .unwrap();
        assert_eq!(t.exit_node.as_deref(), Some("homeserver"));
        assert_eq!(t.allow_incoming_connections, Some(false));
        assert!(serde_norway::from_str::<Tailscale>("enable: true\nshieldsUp: true\n").is_err());
    }

    #[test]
    fn reads_prefs() {
        let prefs: Value = serde_json::from_str(
            r#"{"RouteAll": true, "ShieldsUp": false, "Hostname": "", "AutoUpdate": {"Apply": false},
                "AdvertiseRoutes": ["0.0.0.0/0", "::/0"], "ExitNodeID": "", "ExitNodeIP": ""}"#,
        )
        .unwrap();
        let flag = |pointer, flag, value, inverted| Want::Flag {
            pointer,
            flag,
            value,
            inverted,
        };
        let check = |want: Want| want.current(&prefs).unwrap();
        assert_eq!(
            check(flag("/RouteAll", "accept-routes", true, false)),
            ("true".into(), true)
        );
        let incoming = flag("/ShieldsUp", "shields-up", false, true);
        assert_eq!(check(incoming.clone()), ("true".into(), false));
        assert_eq!(incoming.arg(), "--shields-up=true");
        assert_eq!(
            check(flag("/ForceDaemon", "unattended", false, false)),
            ("false".into(), true)
        );
        assert!(!check(flag("/AutoUpdate/Apply", "auto-update", true, false)).1);
        assert!(check(Want::RunExitNode(true)).1);
        assert_eq!(
            check(Want::Hostname("desktop".into())),
            ("\"\"".into(), false)
        );
        assert!(check(Want::ExitNode(String::new())).1);
    }

    #[test]
    fn finds_peers_by_name_or_ip() {
        let status: Value = serde_json::from_str(
            r#"{"Peer": {"nodekey:a": {"ID": "7", "HostName": "HomeServer",
                "DNSName": "homeserver.ts.example.com.", "TailscaleIPs": ["100.64.0.7"]}}}"#,
        )
        .unwrap();
        let peers = Peer::all(&status);
        assert_eq!(peers[0].id, "7");
        assert!(peers[0].is("homeserver"));
        assert!(peers[0].is("100.64.0.7"));
        assert!(!peers[0].is("other"));
    }
}
