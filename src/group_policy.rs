//! Policies written through the local Group Policy object, the way the Group
//! Policy editor does it, for the few that Windows keeps vindu from writing
//! to the registry directly (the widgets policy, guarded by the UCPD driver).
//!
//! The value is saved to the machine's `Registry.pol`, and Windows' Group
//! Policy service then writes it to the registry. That service also takes it
//! out of the registry again once it is no longer in `Registry.pol`.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::GroupPolicy::{
    CLSID_GPESnapIn, CLSID_GroupPolicyObject, GPO_OPEN_FLAGS, GPO_OPEN_LOAD_REGISTRY,
    GPO_OPEN_READ_ONLY, GPO_SECTION_MACHINE, IGroupPolicyObject, REGISTRY_EXTENSION_GUID, RP_FORCE,
    RefreshPolicyEx,
};
use windows::Win32::System::Registry::HKEY;

use crate::resource::{Context, Effect, Resource, Status};

/// How long to wait for the Group Policy service to write a saved change.
const WAIT: Duration = Duration::from_secs(30);

/// A DWORD policy value under `HKLM`, set (`Some`) or not set (`None`).
pub struct MachinePolicy {
    path: String,
    name: String,
    value: Option<u32>,
    effects: Vec<Effect>,
}

impl MachinePolicy {
    /// `key` is a full `HKLM\...` path.
    pub fn new(key: &str, name: &str, value: Option<u32>, effects: &[Effect]) -> Result<Self> {
        let path = key
            .strip_prefix(r"HKLM\")
            .with_context(|| format!("{key}: a Group Policy value must be under HKLM"))?;
        Ok(Self {
            path: path.to_string(),
            name: name.to_string(),
            value,
            effects: effects.to_vec(),
        })
    }

    /// The value Windows uses now.
    fn live(&self) -> Option<u32> {
        let key = windows_registry::LOCAL_MACHINE.open(&self.path).ok()?;
        key.get_u32(&self.name).ok()
    }

    fn show(value: Option<u32>) -> String {
        value.map_or_else(|| "(not set)".to_string(), |v| v.to_string())
    }
}

impl Resource for MachinePolicy {
    fn label(&self) -> String {
        format!("group policy HKLM\\{} {}", self.path, self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let live = self.live();
        if live != self.value {
            return Ok(Status::Change {
                from: Some(Self::show(live)),
                to: Self::show(self.value),
            });
        }
        // Right in the registry, but Group Policy would put back what
        // Registry.pol says on its next refresh. Without admin it can't be
        // read, so the registry has to do.
        let (path, name) = (self.path.clone(), self.name.clone());
        match in_gpo(GPO_OPEN_READ_ONLY, move |root| Ok(read(root, &path, &name))) {
            Ok(saved) if saved != self.value => Ok(Status::Change {
                from: Some(format!("{} (in local Group Policy)", Self::show(saved))),
                to: Self::show(self.value),
            }),
            _ => Ok(Status::Ok),
        }
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (path, name, value) = (self.path.clone(), self.name.clone(), self.value);
        in_gpo(GPO_OPEN_FLAGS(0), move |root| {
            match value {
                Some(v) => root
                    .create(&path)
                    .and_then(|key| key.set_u32(&name, v))
                    .context("could not set the value in local Group Policy")?,
                None => {
                    if let Ok(key) = root.options().write().open(&path) {
                        // Already absent is fine.
                        let _ = key.remove_value(&name);
                    }
                }
            }
            Ok(())
        })
        .with_context(|| format!("could not change local Group Policy for {}", self.label()))?;

        // SAFETY: plain call; asks the Group Policy service to apply it now.
        unsafe { RefreshPolicyEx(true, RP_FORCE) }
            .context("could not ask Windows to apply Group Policy")?;
        let start = Instant::now();
        while self.live() != self.value {
            if start.elapsed() > WAIT {
                bail!(
                    "saved in local Group Policy, but Windows didn't apply it within {} seconds",
                    WAIT.as_secs()
                );
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

fn read(root: &windows_registry::Key, path: &str, name: &str) -> Option<u32> {
    root.open(path).ok()?.get_u32(name).ok()
}

/// Opens the local machine's Group Policy object and runs `f` on the root of
/// its machine registry section. Unless `flags` has `GPO_OPEN_READ_ONLY`,
/// saves it afterwards. Runs on a thread of its own, as the Group Policy
/// object wants a single-threaded apartment.
fn in_gpo<T: Send + 'static>(
    flags: GPO_OPEN_FLAGS,
    f: impl FnOnce(&windows_registry::Key) -> Result<T> + Send + 'static,
) -> Result<T> {
    std::thread::spawn(move || {
        // SAFETY: initializes COM on this new thread, balanced below.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .context("could not start COM")?;
        let result = (|| {
            // SAFETY: standard COM creation and calls on this thread's
            // apartment; the registry handle is closed before saving.
            unsafe {
                let gpo: IGroupPolicyObject =
                    CoCreateInstance(&CLSID_GroupPolicyObject, None, CLSCTX_INPROC_SERVER)
                        .context("could not open local Group Policy")?;
                gpo.OpenLocalMachineGPO(GPO_OPEN_FLAGS(GPO_OPEN_LOAD_REGISTRY.0 | flags.0))
                    .context("could not open local Group Policy")?;
                let mut hkey = HKEY::default();
                gpo.GetRegistryKey(GPO_SECTION_MACHINE, &mut hkey)
                    .context("could not open local Group Policy's registry")?;
                let root = windows_registry::Key::from_raw(hkey.0);
                let value = f(&root)?;
                drop(root);
                if flags.0 & GPO_OPEN_READ_ONLY.0 == 0 {
                    let mut extension = REGISTRY_EXTENSION_GUID;
                    let mut snapin = CLSID_GPESnapIn;
                    gpo.Save(true, true, &mut extension, &mut snapin)
                        .context("could not save local Group Policy")?;
                }
                Ok(value)
            }
        })();
        // SAFETY: balances CoInitializeEx above.
        unsafe { CoUninitialize() };
        result
    })
    .join()
    .map_err(|_| anyhow::anyhow!("the Group Policy thread panicked"))?
}
