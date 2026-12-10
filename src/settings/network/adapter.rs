//! One network adapter's own settings, from its page in Settings (e.g.
//! Network & internet > Ethernet): DNS servers, through the IP Helper API,
//! and metered connection.

use std::net::IpAddr;

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToGuid, DNS_INTERFACE_SETTINGS,
    DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER,
    FreeInterfaceDnsSettings, GetInterfaceDnsSettings, SetInterfaceDnsSettings,
};
use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows_sys::core::GUID;

use crate::config::RegistryData;
use crate::registry::{RegistryAbsent, RegistryValue};
use crate::resource::{Context, Effect, Resource, Status};

/// The DNS servers wanted for one adapter: empty for automatic (DHCP).
pub struct DnsServers {
    pub adapter: String,
    pub servers: Vec<IpAddr>,
}

impl DnsServers {
    fn wanted(&self, v6: bool) -> Vec<IpAddr> {
        self.servers
            .iter()
            .filter(|ip| ip.is_ipv6() == v6)
            .copied()
            .collect()
    }
}

impl Resource for DnsServers {
    fn label(&self) -> String {
        format!("DNS servers of {}", self.adapter)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let guid = adapter_guid(&self.adapter)?;
        let mut current = read(&guid, false)?;
        current.extend(read(&guid, true)?);
        let wanted: Vec<IpAddr> = self
            .wanted(false)
            .into_iter()
            .chain(self.wanted(true))
            .collect();
        if current == wanted {
            return Ok(Status::Ok);
        }
        Ok(Status::Change {
            from: Some(show(&current)),
            to: show(&wanted),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let guid = adapter_guid(&self.adapter)?;
        for v6 in [false, true] {
            let wanted = self.wanted(v6);
            if read(&guid, v6)? != wanted {
                write(&guid, v6, &wanted)?;
            }
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

/// "Metered connection" for a wired adapter, which Windows keeps per
/// adapter for any network (`*`) in the data usage service's profiles.
pub struct Metered {
    pub adapter: String,
    pub on: bool,
}

/// `UserCost` for a metered connection; no value means not metered.
const METERED_COST: u32 = 2;

impl Metered {
    fn inner(&self) -> Result<Box<dyn Resource>> {
        let key = format!(
            r"HKLM\SOFTWARE\Microsoft\DusmSvc\Profiles\{}\*",
            braced(&adapter_guid(&self.adapter)?)
        );
        Ok(if self.on {
            Box::new(RegistryValue::new(
                &key,
                "UserCost",
                RegistryData::Dword(METERED_COST),
            )?)
        } else {
            Box::new(RegistryAbsent::value(&key, "UserCost")?)
        })
    }
}

impl Resource for Metered {
    fn label(&self) -> String {
        format!("metered connection on {}", self.adapter)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        Ok(match self.inner()?.check(ctx)? {
            Status::Ok => Status::Ok,
            _ => Status::Change {
                from: Some((!self.on).to_string()),
                to: self.on.to_string(),
            },
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        self.inner()?.apply(ctx)
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Run {
            name: "restart the data usage service",
            run: restart_dusm,
        }]
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

/// The data usage service reads the costs when it starts.
fn restart_dusm() -> Result<()> {
    crate::services::restart("DusmSvc")
}

/// A GUID as `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
fn braced(guid: &GUID) -> String {
    let d = guid.data4;
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        guid.data1, guid.data2, guid.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

/// Servers as written in the config: `automatic`, or a list.
fn show(servers: &[IpAddr]) -> String {
    if servers.is_empty() {
        return "automatic".to_string();
    }
    let list: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
    serde_json::to_string(&list).unwrap_or_default()
}

/// The interface GUID of the adapter with this name, e.g. `Ethernet`.
fn adapter_guid(name: &str) -> Result<GUID> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: NET_LUID_LH is plain data; zero is a valid starting value.
    let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    if unsafe { ConvertInterfaceAliasToLuid(wide.as_ptr(), &mut luid) } != 0 {
        bail!(
            "no network adapter named \"{name}\" (use the name shown in Settings > Network & \
             internet > Advanced network settings, e.g. \"Ethernet\" or \"Wi-Fi\")"
        );
    }
    let mut guid = GUID::from_u128(0);
    // SAFETY: `luid` was filled in above.
    let error = unsafe { ConvertInterfaceLuidToGuid(&luid, &mut guid) };
    if error != 0 {
        bail!(
            "could not look up network adapter \"{name}\": {}",
            std::io::Error::from_raw_os_error(error as i32)
        );
    }
    Ok(guid)
}

fn flags(v6: bool) -> u64 {
    let ipv6 = if v6 { DNS_SETTING_IPV6 } else { 0 };
    u64::from(DNS_SETTING_NAMESERVER | ipv6)
}

/// The statically configured servers of one family; empty when they come
/// from DHCP.
fn read(guid: &GUID, v6: bool) -> Result<Vec<IpAddr>> {
    let mut settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: flags(v6),
        ..Default::default()
    };
    // SAFETY: `settings` has its version set; Windows allocates its strings,
    // which are freed with FreeInterfaceDnsSettings after copying.
    unsafe {
        let error = GetInterfaceDnsSettings(*guid, &mut settings);
        if error == ERROR_FILE_NOT_FOUND {
            // The adapter has no DNS configuration of its own.
            return Ok(Vec::new());
        }
        if error != 0 {
            bail!(
                "could not read the DNS servers: {}",
                std::io::Error::from_raw_os_error(error as i32)
            );
        }
        let text = wide_to_string(settings.NameServer);
        FreeInterfaceDnsSettings(&mut settings);
        parse(&text)
    }
}

fn write(guid: &GUID, v6: bool, servers: &[IpAddr]) -> Result<()> {
    let list: Vec<String> = servers.iter().map(IpAddr::to_string).collect();
    let mut wide: Vec<u16> = list.join(",").encode_utf16().chain([0]).collect();
    let settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: flags(v6),
        NameServer: wide.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: `settings` is initialized and `wide` outlives the call.
    let error = unsafe { SetInterfaceDnsSettings(*guid, &settings) };
    if error != 0 {
        bail!(
            "could not set the DNS servers: {}",
            std::io::Error::from_raw_os_error(error as i32)
        );
    }
    Ok(())
}

/// A server list as Windows keeps it: separated by commas or spaces.
fn parse(text: &str) -> Result<Vec<IpAddr>> {
    text.split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse()
                .map_err(|_| anyhow::anyhow!("unexpected DNS server \"{s}\""))
        })
        .collect()
}

/// # Safety
/// `ptr` is null or a NUL-terminated UTF-16 string.
unsafe fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0;
    // SAFETY: the string is NUL-terminated.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_server_lists() {
        let servers = parse("1.1.1.1,1.0.0.1 2606:4700:4700::1111").unwrap();
        assert_eq!(servers.len(), 3);
        assert!(parse("").unwrap().is_empty());
        assert!(parse("not-an-ip").is_err());
        assert_eq!(show(&[]), "automatic");
        assert_eq!(show(&servers[..1]), r#"["1.1.1.1"]"#);
        assert_eq!(
            braced(&GUID::from_u128(0xd73fee28_535f_4ca0_b12b_3d80d092043b)),
            "{D73FEE28-535F-4CA0-B12B-3D80D092043B}"
        );
    }

    #[test]
    fn reads_the_loopback_adapter() {
        let guid = adapter_guid("Loopback Pseudo-Interface 1").unwrap();
        read(&guid, false).unwrap();
        read(&guid, true).unwrap();
        assert!(adapter_guid("No Such Adapter").is_err());
    }
}
