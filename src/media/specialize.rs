//! `vindu setup --specialize`: the part of the config that runs during
//! Windows Setup's specialize pass, before any account exists.
//!
//! The answer file runs it as SYSTEM on the Windows being installed. HKLM is
//! the real one by then, so tweaks, policies and services are ordinary
//! changes, and features and app packages go through DISM as usual. Per-user
//! settings go into the default user's registry file (`NTUSER.DAT`), loaded
//! under `HKLM\vindu_USER`: every new account, including the one Setup is
//! about to create, starts as a copy of it. `registry` redirects HKCU there
//! while it is loaded (see [`map`]).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RegLoadKeyW, RegUnLoadKeyW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::registry::Hive;
use crate::resource::{Context, Resource, Status};

/// Where the default user's registry file is loaded, under HKLM.
const DEFAULT_USER: &str = "vindu_USER";
/// The app packages provisioned for every new user.
const PROVISIONED: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications";

/// Whether the default user's registry file is loaded and HKCU redirected
/// to it.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The full names of the provisioned app packages, read once at the start.
static APPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// The full names of the provisioned app packages.
pub fn provisioned() -> Vec<String> {
    APPS.lock().unwrap().clone()
}

/// Where a registry path is during the specialize pass: HKCU in the default
/// user's registry file, HKLM and `HKU\.DEFAULT` where they are. `None` for
/// other users' keys, which don't exist yet.
pub fn map(hive: Hive, path: &str) -> Option<(Hive, String)> {
    let first = path.split('\\').next().unwrap_or_default();
    match hive {
        Hive::CurrentUser if path.is_empty() => {
            Some((Hive::LocalMachine, DEFAULT_USER.to_string()))
        }
        Hive::CurrentUser => Some((Hive::LocalMachine, format!(r"{DEFAULT_USER}\{path}"))),
        Hive::LocalMachine => Some((Hive::LocalMachine, path.to_string())),
        Hive::Users if first.eq_ignore_ascii_case(".DEFAULT") => {
            Some((Hive::Users, path.to_string()))
        }
        Hive::Users => None,
    }
}

/// What the run changed.
#[derive(Default)]
pub struct Outcome {
    pub changed: usize,
    pub ok: usize,
    pub failed: usize,
}

/// Runs every resource that can run before any account exists.
pub fn run(resources: &[Box<dyn Resource>], say: &mut dyn FnMut(&str)) -> Result<Outcome> {
    enable_privilege("SeBackupPrivilege")?;
    enable_privilege("SeRestorePrivilege")?;
    *APPS.lock().unwrap() = windows_registry::LOCAL_MACHINE
        .open(PROVISIONED)
        .and_then(|k| k.keys().map(|keys| keys.collect()))
        .unwrap_or_default();

    let file = default_user_file();
    let loaded = Loaded::load(&file)?;
    ACTIVE.store(true, Ordering::SeqCst);
    let mut outcome = Outcome::default();
    let mut ctx = Context::default();
    for resource in resources.iter().filter(|r| r.specialize()) {
        run_one(resource.as_ref(), &mut ctx, &mut outcome, say);
    }
    ACTIVE.store(false, Ordering::SeqCst);
    drop(loaded);
    Ok(outcome)
}

fn run_one(
    resource: &dyn Resource,
    ctx: &mut Context,
    outcome: &mut Outcome,
    say: &mut dyn FnMut(&str),
) {
    let label = resource.label();
    let line = match resource.check(ctx) {
        Ok(Status::Ok) => {
            outcome.ok += 1;
            return;
        }
        Ok(Status::Change {
            from: Some(from),
            to,
        }) => format!("~ {label}: {from} -> {to}"),
        Ok(Status::Change { from: None, to }) => format!("+ {label}: {to}"),
        Ok(Status::Remove { what }) => format!("- {label}: {what}"),
        Err(err) => {
            outcome.failed += 1;
            say(&format!("! {label}: {err:#}"));
            return;
        }
    };
    say(&line);
    match resource.apply(ctx) {
        Ok(()) => outcome.changed += 1,
        Err(err) => {
            outcome.failed += 1;
            say(&format!("  failed: {err:#}"));
        }
    }
}

/// `NTUSER.DAT` of the default user, which new accounts are copied from.
fn default_user_file() -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!(r"{drive}\Users\Default\NTUSER.DAT"))
}

/// The default user's registry file, loaded under HKLM until dropped.
struct Loaded;

impl Loaded {
    fn load(file: &Path) -> Result<Loaded> {
        let name = wide(DEFAULT_USER);
        let path = wide_path(file);
        // SAFETY: NUL-terminated strings that outlive the call.
        let err = unsafe { RegLoadKeyW(HKEY_LOCAL_MACHINE, name.as_ptr(), path.as_ptr()) };
        if err != ERROR_SUCCESS {
            bail!(
                "could not load {}: {}",
                file.display(),
                std::io::Error::from_raw_os_error(err as i32)
            );
        }
        Ok(Loaded)
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        let name = wide(DEFAULT_USER);
        // A key still open somewhere keeps the file loaded for a moment.
        for _ in 0..10 {
            // SAFETY: a NUL-terminated name loaded by `load`.
            if unsafe { RegUnLoadKeyW(HKEY_LOCAL_MACHINE, name.as_ptr()) } == ERROR_SUCCESS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
}

/// Turns on a privilege this process holds but has off, such as
/// `SeBackupPrivilege`, which loading registry files needs.
pub fn enable_privilege(name: &str) -> Result<()> {
    let wname = wide(name);
    // SAFETY: plain Win32 calls with valid pointers; the token is closed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) == 0
        {
            bail!("could not open this process's token");
        }
        let mut luid = LUID::default();
        let found = LookupPrivilegeValueW(std::ptr::null(), wname.as_ptr(), &mut luid) != 0;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let adjusted = found
            && AdjustTokenPrivileges(
                token,
                0,
                &privileges,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            // Succeeds without assigning when the privilege isn't held.
            && windows_sys::Win32::Foundation::GetLastError() == ERROR_SUCCESS;
        CloseHandle(token);
        if !adjusted {
            bail!("could not turn on {name}; run as administrator");
        }
    }
    Ok(())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_paths_before_any_account_exists() {
        assert_eq!(
            map(Hive::CurrentUser, r"Control Panel\Mouse"),
            Some((Hive::LocalMachine, r"vindu_USER\Control Panel\Mouse".into()))
        );
        assert_eq!(
            map(Hive::LocalMachine, r"SOFTWARE\Policies\Microsoft"),
            Some((Hive::LocalMachine, r"SOFTWARE\Policies\Microsoft".into()))
        );
        assert_eq!(
            map(Hive::Users, r".DEFAULT\Control Panel\Keyboard"),
            Some((Hive::Users, r".DEFAULT\Control Panel\Keyboard".into()))
        );
        assert_eq!(map(Hive::Users, r"S-1-5-19\Software"), None);
    }
}
