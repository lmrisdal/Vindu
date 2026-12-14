//! `settings.network`: Settings > Network & internet.

mod adapter;
mod profiles;
mod proxy;
mod sharing;

use std::collections::BTreeMap;
use std::net::IpAddr;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{RESTART, Resources, bits, flag, policy};
use adapter::{DnsServers, Metered};
use profiles::{Category, NetworkProfile};
use proxy::{BypassLocal, Flag, ProxyExceptions, ProxyFlag, ProxyText, Text};
use sharing::{Group, Profile, Sharing as SharingGroup};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Network {
    /// Proxy: automatic setup through a script, or a proxy server.
    pub proxy: Option<Proxy>,
    /// Advanced sharing settings: network discovery and file and printer
    /// sharing, for private and for public networks. Needs admin.
    pub sharing: Option<Sharing>,
    /// Settings for network adapters, keyed by the adapter's name as in
    /// Settings > Network & internet > Advanced network settings (e.g.
    /// `Ethernet`, `Wi-Fi`).
    pub adapters: Option<BTreeMap<String, AdapterOptions>>,
    /// Settings for networks Windows remembers, keyed by the name it shows
    /// for them: the Wi-Fi name, or e.g. `Network 2` for a wired network.
    pub networks: Option<BTreeMap<String, NetworkOptions>>,
    /// IPv6 on every network adapter. Machine-wide: needs admin. Takes
    /// effect after a restart.
    pub ipv6: Option<Ipv6>,
    /// IPv6 tunnel adapters (Teredo, 6to4 and ISATAP). Can't be `true` with
    /// `ipv6: disabled`. Machine-wide: needs admin. Takes effect after a
    /// restart.
    pub enable_ipv6_tunnels: Option<bool>,
    /// The warning about the connections a Remote Desktop (.rdp) file asks
    /// for, added in 2025. `false` goes back to the earlier, shorter
    /// warning. Needs admin.
    pub warn_on_rdp_files: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Ipv6 {
    /// IPv6 on, and preferred over IPv4 (the Windows default).
    Enabled,
    /// IPv6 on, but IPv4 used first where both work.
    PreferIpv4,
    /// IPv6 off, except on the loopback adapter.
    Disabled,
}

/// Settings > Network & internet > Proxy.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Proxy {
    /// "Automatically detect settings". Windows default: `true`.
    pub auto_detect: Option<bool>,
    /// "Use setup script". Windows default: `false`.
    pub use_setup_script: Option<bool>,
    /// The setup script's "Script address", e.g.
    /// `http://wpad.example.com/proxy.pac`.
    pub setup_script_address: Option<String>,
    /// "Use a proxy server". Windows default: `false`.
    pub use_proxy_server: Option<bool>,
    /// The proxy server as `host:port`, e.g. `proxy.example.com:8080`.
    pub server: Option<String>,
    /// "Use the proxy server except for addresses that start with the
    /// following entries", one entry per item, e.g. `*.example.com`.
    pub exceptions: Option<Vec<String>>,
    /// "Don't use the proxy server for local (intranet) addresses".
    /// Windows default: `false`.
    pub bypass_for_local: Option<bool>,
}

/// Advanced sharing settings, one section per network profile.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Sharing {
    /// Private networks.
    pub private: Option<SharingOptions>,
    /// Public networks.
    pub public: Option<SharingOptions>,
}

/// One network profile's section in Advanced sharing settings.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SharingOptions {
    /// "Network discovery": this PC can see and be seen by other devices.
    /// Needs admin. Windows default: `true` on private networks, `false`
    /// on public ones.
    pub network_discovery: Option<bool>,
    /// "File and printer sharing". Needs admin. Windows default: `false`.
    pub file_and_printer_sharing: Option<bool>,
}

/// One adapter's own settings (its page under Ethernet).
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdapterOptions {
    /// "Metered connection" for a wired adapter, on any network it connects
    /// to. Needs admin. Windows default: `false`.
    pub metered: Option<bool>,
    /// "DNS server assignment": `automatic` (DHCP), or a list of IPv4 and
    /// IPv6 servers in order of preference. A family with no servers in the
    /// list goes back to automatic. Needs admin.
    pub dns_servers: Option<DnsAssignment>,
}

/// One network's own settings (its page under Wi-Fi or Ethernet).
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NetworkOptions {
    /// "Network profile type": `public` (hidden from other devices) or
    /// `private` (discoverable, for trusted networks). Needs admin.
    pub profile: Option<NetworkProfileType>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NetworkProfileType {
    Public,
    Private,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum DnsAssignment {
    Automatic(Automatic),
    Manual(Vec<IpAddr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Automatic {
    Automatic,
}

pub fn resources(network: &Network, out: &mut Resources) -> Result<()> {
    if let Some(proxy) = &network.proxy {
        proxy_resources(proxy, out)?;
    }
    ip_resources(network, out)?;
    let sharing = network.sharing.as_ref();
    for (options, profile) in [
        (sharing.and_then(|s| s.private.as_ref()), Profile::Private),
        (sharing.and_then(|s| s.public.as_ref()), Profile::Public),
    ] {
        let Some(options) = options else {
            continue;
        };
        for (on, group) in [
            (options.network_discovery, Group::NetworkDiscovery),
            (
                options.file_and_printer_sharing,
                Group::FileAndPrinterSharing,
            ),
        ] {
            if let Some(on) = on {
                out.push(Box::new(SharingGroup { group, profile, on }));
            }
        }
    }
    for (name, options) in network.networks.iter().flatten() {
        if let Some(profile) = options.profile {
            out.push(Box::new(NetworkProfile {
                network: name.clone(),
                category: match profile {
                    NetworkProfileType::Public => Category::Public,
                    NetworkProfileType::Private => Category::Private,
                },
            }));
        }
    }
    for (adapter, options) in network.adapters.iter().flatten() {
        if let Some(on) = options.metered {
            out.push(Box::new(Metered {
                adapter: adapter.clone(),
                on,
            }));
        }
        let Some(assignment) = &options.dns_servers else {
            continue;
        };
        let servers = match assignment {
            DnsAssignment::Automatic(Automatic::Automatic) => Vec::new(),
            DnsAssignment::Manual(servers) if servers.is_empty() => bail!(
                "settings.network.adapters.{adapter}.dnsServers: list at least one server, or use automatic"
            ),
            DnsAssignment::Manual(servers) => servers.clone(),
        };
        out.push(Box::new(DnsServers {
            adapter: adapter.clone(),
            servers,
        }));
    }
    Ok(())
}

/// IPv6 and Remote Desktop files.
fn ip_resources(network: &Network, out: &mut Resources) -> Result<()> {
    const TCPIP6: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters";
    let restart = [RESTART];
    if network.ipv6 == Some(Ipv6::Disabled) && network.enable_ipv6_tunnels == Some(true) {
        bail!(
            "settings.network.enableIpv6Tunnels can't be true with settings.network.ipv6: disabled"
        );
    }
    if let Some(ipv6) = network.ipv6 {
        // DisabledComponents: 0x20 prefers IPv4, 0xFF turns IPv6 off; bit
        // 0x01 (tunnels) belongs to enableIpv6Tunnels unless IPv6 is off.
        let (mask, value) = match ipv6 {
            Ipv6::Enabled => (0xFE, 0x00),
            Ipv6::PreferIpv4 => (0xFE, 0x20),
            Ipv6::Disabled => (0xFF, 0xFF),
        };
        bits(out, TCPIP6, "DisabledComponents", mask, value, &restart)?;
    }
    if let Some(on) = network.enable_ipv6_tunnels {
        bits(out, TCPIP6, "DisabledComponents", 0x01, flag(!on), &restart)?;
    }
    if let Some(on) = network.warn_on_rdp_files {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services\Client",
            "RedirectionWarningDialogVersion",
            1,
            &[],
        )?;
        // The one-time explanation shown before the first warning.
        policy(
            out,
            on,
            r"HKCU\Software\Microsoft\Terminal Server Client",
            "RdpLaunchConsentAccepted",
            1,
            &[],
        )?;
    }
    Ok(())
}

fn proxy_resources(proxy: &Proxy, out: &mut Resources) -> Result<()> {
    for (on, flag) in [
        (proxy.auto_detect, Flag::AutoDetect),
        (proxy.use_setup_script, Flag::SetupScript),
        (proxy.use_proxy_server, Flag::ProxyServer),
    ] {
        if let Some(on) = on {
            out.push(Box::new(ProxyFlag { flag, on }));
        }
    }
    for (value, text) in [
        (&proxy.setup_script_address, Text::ScriptAddress),
        (&proxy.server, Text::Server),
    ] {
        if let Some(value) = value {
            out.push(Box::new(ProxyText {
                text,
                value: value.trim().to_string(),
            }));
        }
    }
    if let Some(entries) = &proxy.exceptions {
        for entry in entries {
            if entry.trim().is_empty() || entry.contains(';') {
                bail!(
                    "settings.network.proxy.exceptions: \"{entry}\" must be one non-empty entry, without \";\""
                );
            }
            if entry.trim().eq_ignore_ascii_case("<local>") {
                bail!("settings.network.proxy.exceptions: use bypassForLocal for <local>");
            }
        }
        let entries = entries.iter().map(|e| e.trim().to_string()).collect();
        out.push(Box::new(ProxyExceptions(entries)));
    }
    if let Some(on) = proxy.bypass_for_local {
        out.push(Box::new(BypassLocal(on)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Network> {
        let cfg = Config::parse(&format!("settings:\n  network:\n{yaml}"))?;
        Ok(cfg.settings.network.unwrap())
    }

    #[test]
    fn parses_proxy_options() {
        let n = parse(
            "    proxy:\n      autoDetect: false\n      useSetupScript: true\n      \
             setupScriptAddress: http://wpad/proxy.pac\n      useProxyServer: true\n      \
             server: proxy:8080\n      exceptions: [\"*.corp\", \"10.*\"]\n      \
             bypassForLocal: true\n",
        )
        .unwrap();
        let proxy = n.proxy.as_ref().unwrap();
        assert_eq!(proxy.server.as_deref(), Some("proxy:8080"));
        assert_eq!(proxy.exceptions.as_ref().map(Vec::len), Some(2));
        let mut out = Resources::new();
        resources(&n, &mut out).unwrap();
        assert_eq!(out.len(), 7);
    }

    #[test]
    fn parses_adapters() {
        let n = parse(
            "    adapters:\n      Ethernet:\n        metered: true\n        \
             dnsServers: [1.1.1.1, \"2606:4700:4700::1111\"]\n      \
             Wi-Fi: { dnsServers: automatic }\n",
        )
        .unwrap();
        let adapters = n.adapters.as_ref().unwrap();
        assert_eq!(adapters["Ethernet"].metered, Some(true));
        assert!(
            matches!(&adapters["Ethernet"].dns_servers, Some(DnsAssignment::Manual(s)) if s.len() == 2)
        );
        assert_eq!(
            adapters["Wi-Fi"].dns_servers,
            Some(DnsAssignment::Automatic(Automatic::Automatic))
        );
        let mut out = Resources::new();
        resources(&n, &mut out).unwrap();
        assert_eq!(out.len(), 3);

        assert!(parse("    adapters: { Ethernet: { dnsServers: [not-an-ip] } }\n").is_err());
        let n = parse("    adapters: { Ethernet: { dnsServers: [] } }\n").unwrap();
        assert!(resources(&n, &mut Resources::new()).is_err());
    }

    #[test]
    fn parses_sharing_options() {
        let n = parse(
            "    sharing:\n      private: { networkDiscovery: true, fileAndPrinterSharing: true }\n      \
             public:\n        networkDiscovery: false\n        fileAndPrinterSharing: false\n",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&n, &mut out).unwrap();
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn parses_networks() {
        let n = parse(
            "    networks:\n      Home: { profile: private }\n      Cafe:\n        profile: public\n",
        )
        .unwrap();
        let networks = n.networks.as_ref().unwrap();
        assert_eq!(networks["Home"].profile, Some(NetworkProfileType::Private));
        let mut out = Resources::new();
        resources(&n, &mut out).unwrap();
        assert_eq!(out.len(), 2);
        assert!(parse("    networks: { Home: { profile: domain } }\n").is_err());
        assert!(parse("    networks: { Home: { colour: red } }\n").is_err());
    }

    #[test]
    fn parses_ip_options() {
        let n = parse(
            "    ipv6: preferIpv4\n    enableIpv6Tunnels: false\n    warnOnRdpFiles: false\n",
        )
        .unwrap();
        assert_eq!(n.ipv6, Some(Ipv6::PreferIpv4));
        let mut out = Resources::new();
        resources(&n, &mut out).unwrap();
        assert_eq!(out.len(), 4);
        assert!(parse("    ipv6: off\n").is_err());
        let n = parse("    ipv6: disabled\n    enableIpv6Tunnels: true\n").unwrap();
        let err = resources(&n, &mut Resources::new()).unwrap_err();
        assert!(err.to_string().contains("enableIpv6Tunnels"));
    }

    #[test]
    fn rejects_invalid_exceptions() {
        for bad in ["[\"a;b\"]", "[\"\"]", "[\"<local>\"]"] {
            let n = parse(&format!("    proxy: {{ exceptions: {bad} }}\n")).unwrap();
            assert!(resources(&n, &mut Resources::new()).is_err(), "{bad}");
        }
    }
}
