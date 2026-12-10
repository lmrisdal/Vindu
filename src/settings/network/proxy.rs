//! Settings > Network & internet > Proxy, through WinINet's per-connection
//! options for the LAN connection. WinINet keeps these in a binary blob
//! (`DefaultConnectionSettings`), so they are not set in the registry.

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::Networking::WinInet::{
    INTERNET_OPTION_PER_CONNECTION_OPTION, INTERNET_OPTION_REFRESH,
    INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_PER_CONN, INTERNET_PER_CONN_AUTOCONFIG_URL,
    INTERNET_PER_CONN_FLAGS, INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_OPTIONW,
    INTERNET_PER_CONN_PROXY_BYPASS, INTERNET_PER_CONN_PROXY_SERVER, InternetQueryOptionW,
    InternetSetOptionW, PROXY_TYPE_AUTO_DETECT, PROXY_TYPE_AUTO_PROXY_URL, PROXY_TYPE_DIRECT,
    PROXY_TYPE_PROXY,
};

use crate::resource::{Context, Effect, Resource, Status};

/// The bypass entry for "Don't use the proxy server for local (intranet)
/// addresses".
const LOCAL: &str = "<local>";

#[derive(Clone, Copy)]
pub enum Flag {
    AutoDetect,
    SetupScript,
    ProxyServer,
}

impl Flag {
    fn bit(self) -> u32 {
        match self {
            Flag::AutoDetect => PROXY_TYPE_AUTO_DETECT,
            Flag::SetupScript => PROXY_TYPE_AUTO_PROXY_URL,
            Flag::ProxyServer => PROXY_TYPE_PROXY,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Flag::AutoDetect => "automatically detect settings",
            Flag::SetupScript => "use setup script",
            Flag::ProxyServer => "use a proxy server",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Text {
    /// "Proxy IP address:Port".
    Server,
    /// "Script address".
    ScriptAddress,
}

impl Text {
    fn option(self) -> INTERNET_PER_CONN {
        match self {
            Text::Server => INTERNET_PER_CONN_PROXY_SERVER,
            Text::ScriptAddress => INTERNET_PER_CONN_AUTOCONFIG_URL,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Text::Server => "proxy server",
            Text::ScriptAddress => "setup script address",
        }
    }
}

/// One of the on/off switches on the Proxy page.
pub struct ProxyFlag {
    pub flag: Flag,
    pub on: bool,
}

impl Resource for ProxyFlag {
    fn label(&self) -> String {
        format!("proxy: {}", self.flag.name())
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = read_flags()? & self.flag.bit() != 0;
        Ok(changed(current.to_string(), self.on.to_string()))
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let flags = read_flags()?;
        let flags = if self.on {
            flags | self.flag.bit()
        } else {
            flags & !self.flag.bit()
        };
        write_dword(INTERNET_PER_CONN_FLAGS, flags | PROXY_TYPE_DIRECT)
    }

    fn effects(&self) -> Vec<Effect> {
        refresh()
    }
}

/// The proxy server or the setup script address.
pub struct ProxyText {
    pub text: Text,
    pub value: String,
}

impl Resource for ProxyText {
    fn label(&self) -> String {
        format!("proxy: {}", self.text.name())
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = read_string(self.text.option())?;
        if current.is_empty() && !self.value.is_empty() {
            return Ok(Status::Change {
                from: None,
                to: self.value.clone(),
            });
        }
        Ok(changed(current, self.value.clone()))
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        write_string(self.text.option(), &self.value)
    }

    fn effects(&self) -> Vec<Effect> {
        refresh()
    }
}

/// The exceptions list ("Use the proxy server except for addresses that
/// start with the following entries"), leaving `<local>` alone.
pub struct ProxyExceptions(pub Vec<String>);

impl Resource for ProxyExceptions {
    fn label(&self) -> String {
        "proxy: exceptions".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current: Vec<String> = bypass()?.into_iter().filter(|e| !is_local(e)).collect();
        Ok(changed(show_list(&current), show_list(&self.0)))
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let mut entries = self.0.clone();
        if bypass()?.iter().any(|e| is_local(e)) {
            entries.push(LOCAL.to_string());
        }
        write_string(INTERNET_PER_CONN_PROXY_BYPASS, &entries.join(";"))
    }

    fn effects(&self) -> Vec<Effect> {
        refresh()
    }
}

/// "Don't use the proxy server for local (intranet) addresses": `<local>`
/// in the exceptions list.
pub struct BypassLocal(pub bool);

impl Resource for BypassLocal {
    fn label(&self) -> String {
        "proxy: bypass for local addresses".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = bypass()?.iter().any(|e| is_local(e));
        Ok(changed(current.to_string(), self.0.to_string()))
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let mut entries: Vec<String> = bypass()?.into_iter().filter(|e| !is_local(e)).collect();
        if self.0 {
            entries.push(LOCAL.to_string());
        }
        write_string(INTERNET_PER_CONN_PROXY_BYPASS, &entries.join(";"))
    }

    fn effects(&self) -> Vec<Effect> {
        refresh()
    }
}

fn changed(current: String, wanted: String) -> Status {
    if current == wanted {
        Status::Ok
    } else {
        Status::Change {
            from: Some(current),
            to: wanted,
        }
    }
}

fn is_local(entry: &str) -> bool {
    entry.eq_ignore_ascii_case(LOCAL)
}

/// A list as written in YAML on one line, so the plan can name it.
fn show_list(entries: &[String]) -> String {
    serde_json::to_string(entries).unwrap_or_default()
}

/// The exceptions list, split into entries.
fn bypass() -> Result<Vec<String>> {
    Ok(split(&read_string(INTERNET_PER_CONN_PROXY_BYPASS)?))
}

fn split(list: &str) -> Vec<String> {
    list.split([';', ' ', '\t', '\r', '\n'])
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .collect()
}

fn refresh() -> Vec<Effect> {
    vec![Effect::Run {
        name: "refresh the proxy settings",
        run: notify,
    }]
}

/// Tells running apps that use WinINet to reload the proxy settings.
fn notify() -> Result<()> {
    for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
        // SAFETY: these options take no buffer.
        unsafe { InternetSetOptionW(std::ptr::null(), option, std::ptr::null(), 0) };
    }
    Ok(())
}

fn query(option: INTERNET_PER_CONN) -> Result<INTERNET_PER_CONN_OPTIONW> {
    let mut entry = INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        ..Default::default()
    };
    let mut list = INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: std::ptr::null_mut(),
        dwOptionCount: 1,
        dwOptionError: 0,
        pOptions: &mut entry,
    };
    let mut size = list.dwSize;
    // SAFETY: `list` points at one option entry and its size is given.
    let ok = unsafe {
        InternetQueryOptionW(
            std::ptr::null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&raw mut list).cast(),
            &mut size,
        )
    };
    if ok == 0 {
        bail!(
            "could not read the proxy settings: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(entry)
}

fn read_flags() -> Result<u32> {
    // SAFETY: FLAGS is returned in `dwValue`.
    Ok(unsafe { query(INTERNET_PER_CONN_FLAGS)?.Value.dwValue })
}

fn read_string(option: INTERNET_PER_CONN) -> Result<String> {
    let entry = query(option)?;
    // SAFETY: string options are returned in `pszValue`, allocated with
    // GlobalAlloc (or null when unset), and freed here after copying.
    unsafe {
        let ptr = entry.Value.pszValue;
        if ptr.is_null() {
            return Ok(String::new());
        }
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        GlobalFree(ptr as HGLOBAL);
        Ok(text)
    }
}

fn write(mut entry: INTERNET_PER_CONN_OPTIONW) -> Result<()> {
    let list = INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: std::ptr::null_mut(),
        dwOptionCount: 1,
        dwOptionError: 0,
        pOptions: &mut entry,
    };
    // SAFETY: `list` points at one initialized option entry.
    let ok = unsafe {
        InternetSetOptionW(
            std::ptr::null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&raw const list).cast(),
            list.dwSize,
        )
    };
    if ok == 0 {
        bail!(
            "could not change the proxy settings: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

fn write_dword(option: INTERNET_PER_CONN, value: u32) -> Result<()> {
    let mut entry = INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        ..Default::default()
    };
    entry.Value.dwValue = value;
    write(entry)
}

fn write_string(option: INTERNET_PER_CONN, value: &str) -> Result<()> {
    let mut wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let mut entry = INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        ..Default::default()
    };
    entry.Value.pszValue = wide.as_mut_ptr();
    write(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_exceptions() {
        assert_eq!(
            split("*.corp;10.* ; <local>;;"),
            ["*.corp", "10.*", "<local>"]
        );
        assert!(split("").is_empty());
    }

    #[test]
    fn reads_the_proxy_settings() {
        read_flags().unwrap();
        read_string(INTERNET_PER_CONN_PROXY_SERVER).unwrap();
        bypass().unwrap();
    }
}
