//! `wsl.config`: settings for all distros, in `%USERPROFILE%\.wslconfig`.

use std::fmt;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::formats::ini;
use crate::resource::{Context, Effect, Resource, Status};

/// `.wslconfig` settings, named as in the WSL Settings app.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WslConfig {
    /// "Memory size": the most memory the WSL VM may use, e.g. `8GB` or
    /// `512MB`.
    pub memory: Option<Size>,
    /// "Processor count": how many logical processors the WSL VM may use.
    pub processors: Option<u32>,
    /// "Swap size", e.g. `4GB`; `0` turns swap off.
    pub swap: Option<Size>,
    /// "Default VHD size": the most disk space a new distro may grow to,
    /// e.g. `1TB`.
    pub default_vhd_size: Option<Size>,
    /// "Sparse VHD": new distros get a virtual disk that shrinks when files
    /// are deleted.
    pub enable_sparse_vhd: Option<bool>,
    /// "Auto memory reclaim": give cached memory back to Windows when idle.
    pub auto_memory_reclaim: Option<AutoMemoryReclaim>,
    /// "VM idle timeout": milliseconds the VM stays running after the last
    /// distro closes.
    pub idle_timeout: Option<u32>,
    /// "Networking mode".
    pub networking_mode: Option<NetworkingMode>,
    /// "DNS tunneling": answer DNS requests from Linux through Windows.
    pub enable_dns_tunneling: Option<bool>,
    /// "Firewall": apply Windows Firewall rules to WSL traffic.
    pub enable_firewall: Option<bool>,
    /// "Auto proxy": use the Windows HTTP proxy in Linux.
    pub enable_auto_proxy: Option<bool>,
    /// "Localhost forwarding": reach Linux servers on `localhost` from
    /// Windows (NAT mode).
    pub enable_localhost_forwarding: Option<bool>,
    /// "GUI applications": run Linux GUI apps (WSLg).
    pub enable_gui_applications: Option<bool>,
    /// "Nested virtualization": run VMs inside WSL.
    pub enable_nested_virtualization: Option<bool>,
}

/// A size such as `8GB`, or a number of bytes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Size {
    Bytes(u64),
    Text(String),
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Size::Bytes(n) => write!(f, "{n}"),
            Size::Text(s) => f.write_str(s),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NetworkingMode {
    /// Linux gets its own address behind NAT (the default).
    Nat,
    /// Linux shares the Windows network interfaces.
    Mirrored,
    /// Networking goes through a virtio proxy.
    VirtioProxy,
    /// No networking.
    None,
}

impl NetworkingMode {
    fn value(self) -> &'static str {
        match self {
            NetworkingMode::Nat => "nat",
            NetworkingMode::Mirrored => "mirrored",
            NetworkingMode::VirtioProxy => "virtioproxy",
            NetworkingMode::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutoMemoryReclaim {
    /// Keep cached memory.
    Disabled,
    /// Release cached memory slowly after the VM has been idle.
    Gradual,
    /// Drop cached memory at once after the VM has been idle.
    DropCache,
}

impl AutoMemoryReclaim {
    fn value(self) -> &'static str {
        match self {
            AutoMemoryReclaim::Disabled => "disabled",
            AutoMemoryReclaim::Gradual => "gradual",
            AutoMemoryReclaim::DropCache => "dropcache",
        }
    }
}

pub fn resources(c: &WslConfig, out: &mut Vec<Box<dyn Resource>>) {
    let mut add = |section: &'static str, key: &'static str, value: Option<String>| {
        if let Some(value) = value {
            out.push(Box::new(WslConfigValue {
                section,
                key,
                value,
            }));
        }
    };
    let text = |s: &Option<Size>| s.as_ref().map(Size::to_string);
    let num = |n: Option<u32>| n.map(|n| n.to_string());
    let bool = |b: Option<bool>| b.map(|b| b.to_string());

    add("wsl2", "memory", text(&c.memory));
    add("wsl2", "processors", num(c.processors));
    add("wsl2", "swap", text(&c.swap));
    add("wsl2", "defaultVhdSize", text(&c.default_vhd_size));
    add("experimental", "sparseVhd", bool(c.enable_sparse_vhd));
    add(
        "experimental",
        "autoMemoryReclaim",
        c.auto_memory_reclaim.map(|m| m.value().into()),
    );
    add("wsl2", "vmIdleTimeout", num(c.idle_timeout));
    add(
        "wsl2",
        "networkingMode",
        c.networking_mode.map(|m| m.value().into()),
    );
    add("wsl2", "dnsTunneling", bool(c.enable_dns_tunneling));
    add("wsl2", "firewall", bool(c.enable_firewall));
    add("wsl2", "autoProxy", bool(c.enable_auto_proxy));
    add(
        "wsl2",
        "localhostForwarding",
        bool(c.enable_localhost_forwarding),
    );
    add("wsl2", "guiApplications", bool(c.enable_gui_applications));
    add(
        "wsl2",
        "nestedVirtualization",
        bool(c.enable_nested_virtualization),
    );
}

/// One key in `%USERPROFILE%\.wslconfig`.
pub struct WslConfigValue {
    pub section: &'static str,
    pub key: &'static str,
    pub value: String,
}

impl WslConfigValue {
    fn path() -> Result<PathBuf> {
        let home = std::env::var_os("USERPROFILE").context("USERPROFILE is not set")?;
        Ok(PathBuf::from(home).join(".wslconfig"))
    }

    fn read() -> Result<String> {
        let path = Self::path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e).with_context(|| format!("could not read {}", path.display())),
        }
    }
}

impl Resource for WslConfigValue {
    fn label(&self) -> String {
        format!("wsl config [{}] {}", self.section, self.key)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = ini::get(&Self::read()?, self.section, self.key);
        Ok(match current {
            Some(c) if c.eq_ignore_ascii_case(&self.value) => Status::Ok,
            current => Status::Change {
                from: current,
                to: self.value.clone(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let path = Self::path()?;
        let text = ini::set(&Self::read()?, self.section, self.key, &self.value);
        std::fs::write(&path, text).with_context(|| format!("could not write {}", path.display()))
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::RestartWsl]
    }
}
