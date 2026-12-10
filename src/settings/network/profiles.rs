//! A network's "Network profile type" (public or private), through the
//! Network List Manager. Networks are the ones Windows remembers, by the
//! name it shows for them: the Wi-Fi name, or e.g. `Network 2` for wired
//! networks.

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows_sys::core::{GUID, HRESULT};

use crate::com::{Bstr, Com, Object, check};
use crate::resource::{Context, Resource, Status};

const CLSID_NETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb00c01_570f_4a9b_8d69_199fdba5723b);
const IID_INETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb00000_570f_4a9b_8d69_199fdba5723b);
const NLM_ENUM_NETWORK_ALL: i32 = 3;
const NLM_NETWORK_CATEGORY_PUBLIC: i32 = 0;
const NLM_NETWORK_CATEGORY_PRIVATE: i32 = 1;
const NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED: i32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Public,
    Private,
}

impl Category {
    fn raw(self) -> i32 {
        match self {
            Category::Public => NLM_NETWORK_CATEGORY_PUBLIC,
            Category::Private => NLM_NETWORK_CATEGORY_PRIVATE,
        }
    }
}

fn show(raw: i32) -> String {
    match raw {
        NLM_NETWORK_CATEGORY_PUBLIC => "public",
        NLM_NETWORK_CATEGORY_PRIVATE => "private",
        NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => "domain",
        _ => return format!("category {raw}"),
    }
    .to_string()
}

/// The profile type of every remembered network with this name.
pub struct NetworkProfile {
    pub network: String,
    pub category: Category,
}

impl Resource for NetworkProfile {
    fn label(&self) -> String {
        format!("network profile type of {}", self.network)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let _com = Com::init()?;
        let networks = find(&self.network)?;
        for network in &networks {
            let current = category(network)?;
            if current == NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED {
                bail!(
                    "\"{}\" is a domain network; its domain sets its profile type",
                    self.network
                );
            }
            if current != self.category.raw() {
                return Ok(Status::Change {
                    from: Some(show(current)),
                    to: show(self.category.raw()),
                });
            }
        }
        Ok(Status::Ok)
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let _com = Com::init()?;
        for network in find(&self.network)? {
            if category(&network)? != self.category.raw() {
                // SAFETY: INetwork::SetCategory is vtable slot 19.
                unsafe {
                    let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
                        network.method(19);
                    check(
                        f(network.0, self.category.raw()),
                        "change the network profile type",
                    )?;
                }
            }
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

fn category(network: &Object) -> Result<i32> {
    let mut raw = 0;
    // SAFETY: INetwork::GetCategory is vtable slot 18.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT = network.method(18);
        check(f(network.0, &mut raw), "read the network profile type")?;
    }
    Ok(raw)
}

/// The remembered networks named `name` (ignoring case), or an error that
/// lists the names there are.
fn find(name: &str) -> Result<Vec<Object>> {
    let mut found = Vec::new();
    let mut names = Vec::new();
    for (network_name, network) in networks()? {
        if network_name.eq_ignore_ascii_case(name) {
            found.push(network);
        } else if !names.contains(&network_name) {
            names.push(network_name);
        }
    }
    if found.is_empty() {
        let names: Vec<_> = names.iter().map(|n| format!("\"{n}\"")).collect();
        bail!(
            "Windows doesn't know a network named \"{name}\"; known: {}",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        );
    }
    Ok(found)
}

/// Every network Windows remembers, with its name. COM must be initialized.
fn networks() -> Result<Vec<(String, Object)>> {
    let manager = Object::create(&CLSID_NETWORK_LIST_MANAGER, &IID_INETWORK_LIST_MANAGER)?;
    let mut list = std::ptr::null_mut();
    // SAFETY: INetworkListManager::GetNetworks is vtable slot 7.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT =
            manager.method(7);
        check(
            f(manager.0, NLM_ENUM_NETWORK_ALL, &mut list),
            "list the networks",
        )?;
    }
    let list = Object(list);
    let mut out = Vec::new();
    loop {
        let mut network = std::ptr::null_mut();
        let mut fetched = 0u32;
        // SAFETY: IEnumNetworks::Next is vtable slot 8; it returns S_FALSE
        // with nothing fetched at the end.
        unsafe {
            let f: unsafe extern "system" fn(
                *mut c_void,
                u32,
                *mut *mut c_void,
                *mut u32,
            ) -> HRESULT = list.method(8);
            check(
                f(list.0, 1, &mut network, &mut fetched),
                "list the networks",
            )?;
        }
        if fetched == 0 {
            break;
        }
        let network = Object(network);
        let mut name: *const u16 = std::ptr::null();
        // SAFETY: INetwork::GetName is vtable slot 7 and returns a BSTR,
        // which `Bstr` frees.
        let name = unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut *const u16) -> HRESULT =
                network.method(7);
            check(f(network.0, &mut name), "read a network name")?;
            Bstr::from_raw(name).to_string_lossy()
        };
        out.push((name, network));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_networks() {
        let _com = Com::init().unwrap();
        for (_, network) in networks().unwrap() {
            category(&network).unwrap();
        }
        assert!(find("No Such Network 1234").is_err());
    }
}
