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

use super::Resources;
use adapter::{DnsServers, Metered};
use profiles::{Category, NetworkProfile};
use proxy::{BypassLocal, Flag, ProxyExceptions, ProxyFlag, ProxyText, Text};
use sharing::{Group, Profile, Sharing};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Network {
    /// Proxy: "Automatically detect settings". Windows default: `true`.
    pub auto_detect_proxy: Option<bool>,
    /// Proxy: "Use setup script". Windows default: `false`.
    pub use_setup_script: Option<bool>,
    /// Proxy: the setup script's "Script address", e.g.
    /// `http://wpad.example.com/proxy.pac`.
    pub setup_script_address: Option<String>,
    /// Proxy: "Use a proxy server". Windows default: `false`.
    pub use_proxy_server: Option<bool>,
    /// Proxy: the proxy server as `host:port`, e.g. `proxy.example.com:8080`.
    pub proxy_server: Option<String>,
    /// Proxy: "Use the proxy server except for addresses that start with the
    /// following entries", one entry per item, e.g. `*.example.com`.
    pub proxy_exceptions: Option<Vec<String>>,
    /// Proxy: "Don't use the proxy server for local (intranet) addresses".
    /// Windows default: `false`.
    pub bypass_proxy_for_local: Option<bool>,
    /// Settings for network adapters, keyed by the adapter's name as in
    /// Settings > Network & internet > Advanced network settings (e.g.
    /// `Ethernet`, `Wi-Fi`).
    pub adapters: Option<BTreeMap<String, AdapterOptions>>,
    /// Advanced sharing settings > Private networks: "Network discovery"
    /// (this PC can see and be seen by other devices). Needs admin.
    /// Windows default: `true`.
    pub network_discovery_on_private: Option<bool>,
    /// Advanced sharing settings > Private networks: "File and printer
    /// sharing". Needs admin. Windows default: `false`.
    pub file_and_printer_sharing_on_private: Option<bool>,
    /// Advanced sharing settings > Public networks: "Network discovery".
    /// Needs admin. Windows default: `false`.
    pub network_discovery_on_public: Option<bool>,
    /// Advanced sharing settings > Public networks: "File and printer
    /// sharing". Needs admin. Windows default: `false`.
    pub file_and_printer_sharing_on_public: Option<bool>,
    /// Settings for networks Windows remembers, keyed by the name it shows
    /// for them: the Wi-Fi name, or e.g. `Network 2` for a wired network.
    pub networks: Option<BTreeMap<String, NetworkOptions>>,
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
    for (on, flag) in [
        (network.auto_detect_proxy, Flag::AutoDetect),
        (network.use_setup_script, Flag::SetupScript),
        (network.use_proxy_server, Flag::ProxyServer),
    ] {
        if let Some(on) = on {
            out.push(Box::new(ProxyFlag { flag, on }));
        }
    }
    for (value, text) in [
        (&network.setup_script_address, Text::ScriptAddress),
        (&network.proxy_server, Text::Server),
    ] {
        if let Some(value) = value {
            out.push(Box::new(ProxyText {
                text,
                value: value.trim().to_string(),
            }));
        }
    }
    if let Some(entries) = &network.proxy_exceptions {
        for entry in entries {
            if entry.trim().is_empty() || entry.contains(';') {
                bail!(
                    "settings.network.proxyExceptions: \"{entry}\" must be one non-empty entry, without \";\""
                );
            }
            if entry.trim().eq_ignore_ascii_case("<local>") {
                bail!("settings.network.proxyExceptions: use bypassProxyForLocal for <local>");
            }
        }
        let entries = entries.iter().map(|e| e.trim().to_string()).collect();
        out.push(Box::new(ProxyExceptions(entries)));
    }
    if let Some(on) = network.bypass_proxy_for_local {
        out.push(Box::new(BypassLocal(on)));
    }
    for (on, group, profile) in [
        (
            network.network_discovery_on_private,
            Group::NetworkDiscovery,
            Profile::Private,
        ),
        (
            network.file_and_printer_sharing_on_private,
            Group::FileAndPrinterSharing,
            Profile::Private,
        ),
        (
            network.network_discovery_on_public,
            Group::NetworkDiscovery,
            Profile::Public,
        ),
        (
            network.file_and_printer_sharing_on_public,
            Group::FileAndPrinterSharing,
            Profile::Public,
        ),
    ] {
        if let Some(on) = on {
            out.push(Box::new(Sharing { group, profile, on }));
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
            "    autoDetectProxy: false\n    useSetupScript: true\n    \
             setupScriptAddress: http://wpad/proxy.pac\n    useProxyServer: true\n    \
             proxyServer: proxy:8080\n    proxyExceptions: [\"*.corp\", \"10.*\"]\n    \
             bypassProxyForLocal: true\n",
        )
        .unwrap();
        assert_eq!(n.proxy_server.as_deref(), Some("proxy:8080"));
        assert_eq!(n.proxy_exceptions.as_ref().map(Vec::len), Some(2));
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
            "    networkDiscoveryOnPrivate: true\n    fileAndPrinterSharingOnPrivate: true\n    \
             networkDiscoveryOnPublic: false\n    fileAndPrinterSharingOnPublic: false\n",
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
    fn rejects_invalid_exceptions() {
        for bad in ["[\"a;b\"]", "[\"\"]", "[\"<local>\"]"] {
            let n = parse(&format!("    proxyExceptions: {bad}\n")).unwrap();
            assert!(resources(&n, &mut Resources::new()).is_err(), "{bad}");
        }
    }
}
