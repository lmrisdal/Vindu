//! Advanced sharing settings: network discovery and file and printer sharing
//! per network profile. Both are the Windows Firewall rule groups that the
//! settings page turns on and off, set through `INetFwPolicy2`.

use std::ffi::c_void;

use anyhow::Result;
use windows_sys::core::{GUID, HRESULT};

use crate::com::{Bstr, Com, Object, check};
use crate::resource::{Context, Resource, Status};

const CLSID_NET_FW_POLICY2: GUID = GUID::from_u128(0xe2b3c97f_6ae1_41ac_817a_f6f92166d7dd);
const IID_INET_FW_POLICY2: GUID = GUID::from_u128(0x98325047_c671_4174_8d81_defcd3f03186);
const NET_FW_PROFILE2_PRIVATE: i32 = 2;
const NET_FW_PROFILE2_PUBLIC: i32 = 4;

#[derive(Clone, Copy)]
pub enum Group {
    NetworkDiscovery,
    FileAndPrinterSharing,
}

impl Group {
    /// The rule group's name, as stored in its rules.
    fn id(self) -> &'static str {
        match self {
            Group::NetworkDiscovery => "@FirewallAPI.dll,-32752",
            Group::FileAndPrinterSharing => "@FirewallAPI.dll,-28502",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Group::NetworkDiscovery => "network discovery",
            Group::FileAndPrinterSharing => "file and printer sharing",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Profile {
    Private,
    Public,
}

impl Profile {
    fn bit(self) -> i32 {
        match self {
            Profile::Private => NET_FW_PROFILE2_PRIVATE,
            Profile::Public => NET_FW_PROFILE2_PUBLIC,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Profile::Private => "private",
            Profile::Public => "public",
        }
    }
}

/// One rule group on one network profile.
pub struct Sharing {
    pub group: Group,
    pub profile: Profile,
    pub on: bool,
}

impl Resource for Sharing {
    fn label(&self) -> String {
        format!("{} on {} networks", self.group.name(), self.profile.name())
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = enabled(self.group, self.profile)?;
        Ok(if current == self.on {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current.to_string()),
                to: self.on.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let _com = Com::init()?;
        let policy = Object::create(&CLSID_NET_FW_POLICY2, &IID_INET_FW_POLICY2)?;
        let group = Bstr::new(self.group.id());
        // SAFETY: INetFwPolicy2::EnableRuleGroup is vtable slot 20.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, i32, *const u16, i16) -> HRESULT =
                policy.method(20);
            check(
                f(policy.0, self.profile.bit(), group.0, variant_bool(self.on)),
                "change the firewall rules",
            )
        }
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

/// Whether every rule in the group is on for the profile.
fn enabled(group: Group, profile: Profile) -> Result<bool> {
    let _com = Com::init()?;
    let policy = Object::create(&CLSID_NET_FW_POLICY2, &IID_INET_FW_POLICY2)?;
    let group = Bstr::new(group.id());
    let mut on: i16 = 0;
    // SAFETY: INetFwPolicy2::IsRuleGroupEnabled is vtable slot 21.
    unsafe {
        let f: unsafe extern "system" fn(*mut c_void, i32, *const u16, *mut i16) -> HRESULT =
            policy.method(21);
        check(
            f(policy.0, profile.bit(), group.0, &mut on),
            "read the firewall rules",
        )?;
    }
    Ok(on != 0)
}

fn variant_bool(on: bool) -> i16 {
    if on { -1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_rule_groups() {
        for group in [Group::NetworkDiscovery, Group::FileAndPrinterSharing] {
            for profile in [Profile::Private, Profile::Public] {
                enabled(group, profile).unwrap();
            }
        }
    }
}
