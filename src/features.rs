//! Windows optional features ("Turn Windows features on or off"), such as
//! Hyper-V and Windows Sandbox.
//!
//! The state is read from the registry, which needs no admin; changes go
//! through the DISM API, which does.

use std::ffi::c_void;

use anyhow::{Context as _, Result};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::core::{BOOL, HRESULT, PCWSTR};

use crate::com::check;
use crate::resource::{Context, Effect, Resource, Status};

/// Where Windows records whether each optional feature is turned on.
const SELECTION: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Notifications\OptionalFeatures";

/// `DISM_ONLINE_IMAGE`: the running Windows.
const ONLINE_IMAGE: &str = "DISM_{53BFAE52-B167-4E2F-A258-0A37B57FF845}";
/// `DismLogErrors`.
const LOG_ERRORS: i32 = 0;
/// `DismPackageNone`.
const PACKAGE_NONE: i32 = 0;

windows_link::link!("dismapi.dll" "system" fn DismInitialize(loglevel : i32, logfilepath : PCWSTR, scratchdirectory : PCWSTR) -> HRESULT);
windows_link::link!("dismapi.dll" "system" fn DismShutdown() -> HRESULT);
windows_link::link!("dismapi.dll" "system" fn DismOpenSession(imagepath : PCWSTR, windowsdirectory : PCWSTR, systemdrive : PCWSTR, session : *mut u32) -> HRESULT);
windows_link::link!("dismapi.dll" "system" fn DismCloseSession(session : u32) -> HRESULT);
windows_link::link!("dismapi.dll" "system" fn DismEnableFeature(session : u32, featurename : PCWSTR, identifier : PCWSTR, packageidentifier : i32, limitaccess : BOOL, sourcepaths : *const PCWSTR, sourcepathcount : u32, enableall : BOOL, cancelevent : HANDLE, progress : *const c_void, userdata : *const c_void) -> HRESULT);
windows_link::link!("dismapi.dll" "system" fn DismDisableFeature(session : u32, featurename : PCWSTR, packagename : PCWSTR, removepayload : BOOL, cancelevent : HANDLE, progress : *const c_void, userdata : *const c_void) -> HRESULT);

const RESTART: Effect = Effect::Note("Windows features take effect after Windows restarts.");

/// One optional feature, by its DISM name (e.g. `Microsoft-Hyper-V-All`).
pub struct Feature {
    pub name: &'static str,
    pub on: bool,
}

impl Feature {
    /// Whether the feature is turned on (or will be after a restart).
    fn current(&self) -> Result<bool> {
        let key = windows_registry::LOCAL_MACHINE
            .open(format!(r"{SELECTION}\{}", self.name))
            .with_context(|| {
                format!(
                    "Windows feature {} not found; it may not be available in this edition of Windows",
                    self.name
                )
            })?;
        Ok(key.get_u32("Selection").unwrap_or(0) != 0)
    }
}

impl Resource for Feature {
    fn label(&self) -> String {
        format!("feature {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = self.current()?;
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
        let session = Session::open()?;
        let name = wide(self.name);
        // SAFETY: an open session and NUL-terminated strings that outlive
        // the call; null for everything optional. `EnableAll` turns on the
        // features this one needs.
        let hr = unsafe {
            if self.on {
                DismEnableFeature(
                    session.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    PACKAGE_NONE,
                    0,
                    std::ptr::null(),
                    0,
                    1,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            } else {
                DismDisableFeature(
                    session.0,
                    name.as_ptr(),
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            }
        };
        // A restart being needed (ERROR_SUCCESS_REBOOT_REQUIRED) is a success.
        check(
            hr,
            &format!(
                "{} {}",
                if self.on { "enable" } else { "disable" },
                self.name
            ),
        )
    }

    fn effects(&self) -> Vec<Effect> {
        vec![RESTART]
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

/// A DISM session on the running Windows, closed (and DISM shut down) on
/// drop.
struct Session(u32);

impl Session {
    fn open() -> Result<Session> {
        let null = std::ptr::null();
        // SAFETY: no log file or scratch folder: the defaults.
        check(
            unsafe { DismInitialize(LOG_ERRORS, null, null) },
            "start DISM",
        )?;
        let image = wide(ONLINE_IMAGE);
        let mut session = 0;
        // SAFETY: `image` is NUL-terminated and `session` a valid out pointer.
        let hr = unsafe { DismOpenSession(image.as_ptr(), null, null, &mut session) };
        if let Err(e) = check(hr, "open a DISM session") {
            // SAFETY: balances the successful DismInitialize above.
            unsafe { DismShutdown() };
            return Err(e);
        }
        Ok(Session(session))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: a session from DismOpenSession, closed once, then the
        // DismInitialize it was opened under is balanced.
        unsafe {
            DismCloseSession(self.0);
            DismShutdown();
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_feature() {
        // Reading only. The result depends on the machine; an unknown
        // feature is an error.
        let feature = Feature {
            name: "NoSuchFeatureVindu",
            on: true,
        };
        assert!(feature.check(&mut Context::default()).is_err());
    }
}
