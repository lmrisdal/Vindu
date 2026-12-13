//! `services`: the startup type of Windows services, through the service
//! control manager.

use std::ptr::null;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfig2W, QueryServiceConfigW,
    QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_AUTO_START, SERVICE_BOOT_START,
    SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONTROL_STOP,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_NO_CHANGE,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_SYSTEM_START, StartServiceW,
};

use crate::resource::{Context, Resource, Status};

/// How a service starts, as the Services console shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StartupType {
    /// Starts with Windows.
    Automatic,
    /// Starts shortly after Windows has started ("Automatic (Delayed Start)").
    AutomaticDelayed,
    /// Starts when something needs it.
    Manual,
    /// Never starts. A running service is also stopped.
    Disabled,
}

impl StartupType {
    fn name(self) -> &'static str {
        match self {
            StartupType::Automatic => "automatic",
            StartupType::AutomaticDelayed => "automaticDelayed",
            StartupType::Manual => "manual",
            StartupType::Disabled => "disabled",
        }
    }
}

pub struct Service {
    pub name: String,
    pub startup: StartupType,
}

impl Resource for Service {
    fn label(&self) -> String {
        format!("service {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let service = Handle::service(&self.name, SERVICE_QUERY_CONFIG)?;
        let current = service.startup()?;
        Ok(if current == self.startup.name() {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current.to_string()),
                to: self.startup.name().to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let access = SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG | SERVICE_QUERY_STATUS;
        let stop = self.startup == StartupType::Disabled;
        let service = Handle::service(
            &self.name,
            if stop { access | SERVICE_STOP } else { access },
        )?;
        let start = match self.startup {
            StartupType::Automatic | StartupType::AutomaticDelayed => SERVICE_AUTO_START,
            StartupType::Manual => SERVICE_DEMAND_START,
            StartupType::Disabled => SERVICE_DISABLED,
        };
        // SAFETY: a valid handle; null pointers leave the other fields alone.
        let ok = unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_NO_CHANGE,
                start,
                SERVICE_NO_CHANGE,
                null(),
                null(),
                std::ptr::null_mut(),
                null(),
                null(),
                null(),
                null(),
            )
        };
        if ok == 0 {
            bail!("could not change the startup type: {}", last_error());
        }
        if start == SERVICE_AUTO_START {
            let info = SERVICE_DELAYED_AUTO_START_INFO {
                fDelayedAutostart: i32::from(self.startup == StartupType::AutomaticDelayed),
            };
            // SAFETY: `info` is the struct this info level takes.
            let ok = unsafe {
                ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    (&raw const info).cast(),
                )
            };
            if ok == 0 {
                bail!("could not change the delayed start: {}", last_error());
            }
        }
        if stop && service.running()? {
            let mut status = SERVICE_STATUS::default();
            // SAFETY: a valid handle opened with SERVICE_STOP.
            if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
                bail!(
                    "disabled, but could not stop the running service: {}",
                    last_error()
                );
            }
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        true
    }

    fn specialize(&self) -> bool {
        true
    }
}

/// Stops a running service and starts it again, so it rereads its settings.
pub fn restart(name: &str) -> Result<()> {
    let service = Handle::service(name, SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS)?;
    if service.running()? {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: a valid handle opened with SERVICE_STOP.
        if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
            bail!("could not stop service {name}: {}", last_error());
        }
        let mut waited = 0;
        while service.running()? {
            if waited >= 15_000 {
                bail!("service {name} did not stop");
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            waited += 200;
        }
    }
    // SAFETY: a valid handle opened with SERVICE_START; no arguments.
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        bail!("could not start service {name}: {}", last_error());
    }
    Ok(())
}

/// A service control manager handle, closed on drop.
struct Handle(SC_HANDLE);

impl Handle {
    fn service(name: &str, access: u32) -> Result<Handle> {
        // SAFETY: null machine and database names mean the local defaults.
        let manager = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            bail!("could not open the service manager: {}", last_error());
        }
        let manager = Handle(manager);
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let service = unsafe { OpenServiceW(manager.0, wide.as_ptr(), access) };
        if service.is_null() {
            bail!("could not open service {name}: {}", last_error());
        }
        Ok(Handle(service))
    }

    /// The startup type as a `StartupType` name, or `boot`/`system` for
    /// drivers.
    fn startup(&self) -> Result<&'static str> {
        let mut needed = 0;
        // SAFETY: asking for the size only.
        unsafe { QueryServiceConfigW(self.0, std::ptr::null_mut(), 0, &mut needed) };
        // u64s so the buffer is aligned for the struct at its start.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8).max(8)];
        let size = (buffer.len() * 8) as u32;
        let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        // SAFETY: `buffer` is at least `needed` bytes and aligned.
        if unsafe { QueryServiceConfigW(self.0, config, size, &mut needed) } == 0 {
            bail!("could not read the service configuration: {}", last_error());
        }
        // SAFETY: filled in by the call above.
        let start = unsafe { (*config).dwStartType };
        Ok(match start {
            SERVICE_AUTO_START if self.delayed()? => "automaticDelayed",
            SERVICE_AUTO_START => "automatic",
            SERVICE_DEMAND_START => "manual",
            SERVICE_DISABLED => "disabled",
            SERVICE_BOOT_START => "boot",
            SERVICE_SYSTEM_START => "system",
            _ => "unknown",
        })
    }

    fn delayed(&self) -> Result<bool> {
        let mut info = SERVICE_DELAYED_AUTO_START_INFO::default();
        let mut needed = 0;
        // SAFETY: `info` is the struct this info level fills.
        let ok = unsafe {
            QueryServiceConfig2W(
                self.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                (&raw mut info).cast(),
                size_of::<SERVICE_DELAYED_AUTO_START_INFO>() as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            bail!("could not read the delayed start: {}", last_error());
        }
        Ok(info.fDelayedAutostart != 0)
    }

    fn running(&self) -> Result<bool> {
        let mut status = SERVICE_STATUS::default();
        // SAFETY: a valid handle opened with SERVICE_QUERY_STATUS.
        if unsafe { QueryServiceStatus(self.0, &mut status) } == 0 {
            bail!("could not read the service status: {}", last_error());
        }
        Ok(status.dwCurrentState != SERVICE_STOPPED)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle from OpenSCManagerW or OpenServiceW, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn last_error() -> std::io::Error {
    // SAFETY: no preconditions.
    std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_services() {
        let config =
            Config::parse("services:\n  DiagTrack: disabled\n  MapsBroker: automaticDelayed\n")
                .unwrap();
        assert_eq!(config.services["DiagTrack"], StartupType::Disabled);
        assert_eq!(config.services["MapsBroker"], StartupType::AutomaticDelayed);
        assert!(Config::parse("services:\n  DiagTrack: off\n").is_err());
    }

    #[test]
    fn reads_a_service() {
        // Reading only; every Windows install has the Windows Event Log.
        let service = Service {
            name: "EventLog".into(),
            startup: StartupType::Automatic,
        };
        assert!(matches!(
            service.check(&mut Context::default()).unwrap(),
            Status::Ok
        ));
        let missing = Service {
            name: "NoSuchServiceVindu".into(),
            startup: StartupType::Manual,
        };
        assert!(missing.check(&mut Context::default()).is_err());
    }
}
