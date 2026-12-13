//! `packages.appx`: app packages (Appx/MSIX), such as the apps that come
//! with Windows or with the PC. Checked and removed through the WinRT
//! `PackageManager`, for every user, along with the provisioned copy that
//! would install the app again for new users and after feature updates.

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::{PackageInstallState, PackageManager, RemovalOptions};
use windows::core::HSTRING;

use crate::media::specialize;
use crate::resource::{Context, Resource, Status};

windows_link::link!("dismapi.dll" "system" fn DismRemoveProvisionedAppxPackage(session : u32, packagename : windows_sys::core::PCWSTR) -> windows_sys::core::HRESULT);

/// One installed or provisioned package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub full_name: String,
    pub family_name: String,
    /// A framework or system package, which Windows won't remove.
    pub system: bool,
}

/// The app packages on this PC, by lowercased package name.
#[derive(Default)]
pub struct Inventory {
    /// Installed for any user, or for the current user when `all_users` is
    /// false.
    installed: HashMap<String, Vec<Installed>>,
    /// Provisioned for new users. Read from the registry when `all_users`
    /// is false, without telling system packages apart.
    provisioned: HashMap<String, Vec<Installed>>,
    /// Whether other users' and provisioned packages could be listed
    /// through the package manager, which needs administrator rights.
    pub all_users: bool,
}

impl Inventory {
    /// Lists every user's packages and the provisioned ones, or only the
    /// current user's without administrator rights.
    pub fn load() -> Result<Self> {
        let manager = PackageManager::new().context("could not start the package manager")?;
        let mut inventory = Inventory::default();
        // Listing other users' packages is refused without admin rights.
        match manager.FindPackages() {
            Ok(packages) => {
                inventory.all_users = true;
                for package in packages {
                    // Also lists packages no user has any more, left until
                    // Windows cleans them up; those aren't installed.
                    if package.IsResourcePackage().unwrap_or(false) {
                        continue;
                    }
                    let full_name = package.Id()?.FullName()?;
                    if has_user(&manager, &full_name) {
                        inventory.add_installed(&package)?;
                    }
                }
                for package in manager
                    .FindProvisionedPackages()
                    .context("could not list provisioned app packages")?
                {
                    if let Some((name, found)) = describe(&package)? {
                        inventory.provisioned.entry(name).or_default().push(found);
                    }
                }
            }
            Err(_) => {
                let packages = manager
                    .FindPackagesByUserSecurityId(&HSTRING::new())
                    .context("could not list app packages")?;
                for package in packages {
                    inventory.add_installed(&package)?;
                }
                // Listing provisioned packages is refused too, but every
                // user can read them in the registry.
                for found in provisioned_in_registry()? {
                    let name = found.full_name.split('_').next().unwrap_or_default();
                    inventory
                        .provisioned
                        .entry(name.to_lowercase())
                        .or_default()
                        .push(found);
                }
            }
        }
        Ok(inventory)
    }

    fn add_installed(&mut self, package: &Package) -> Result<()> {
        if let Some((name, found)) = describe(package)? {
            self.installed.entry(name).or_default().push(found);
        }
        Ok(())
    }

    /// The installed packages with this name (any case).
    pub fn installed(&self, name: &str) -> &[Installed] {
        self.installed
            .get(&name.to_lowercase())
            .map_or(&[], Vec::as_slice)
    }

    /// The provisioned packages with this name (any case).
    pub fn provisioned(&self, name: &str) -> &[Installed] {
        self.provisioned
            .get(&name.to_lowercase())
            .map_or(&[], Vec::as_slice)
    }
}

/// Removes these provisioned packages, by full name, through DISM.
fn remove_provisioned(full_names: &[String]) -> Result<()> {
    if full_names.is_empty() {
        return Ok(());
    }
    let session = crate::features::Session::open()?;
    for full in full_names {
        let wide: Vec<u16> = full.encode_utf16().chain([0]).collect();
        // SAFETY: an open session and a NUL-terminated name.
        let hr = unsafe { DismRemoveProvisionedAppxPackage(session.0, wide.as_ptr()) };
        crate::com::check(hr, &format!("remove the provisioned {full}"))?;
    }
    Ok(())
}

const ALL_USER_STORE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore";

/// The provisioned packages, read from the registry, which doesn't need
/// administrator rights. A key under `Applications` per package, by full
/// name, minus the families listed under `Deprovisioned`.
fn provisioned_in_registry() -> Result<Vec<Installed>> {
    let store = windows_registry::LOCAL_MACHINE
        .open(ALL_USER_STORE)
        .context("could not read the provisioned app packages")?;
    let deprovisioned: Vec<String> = match store.open("Deprovisioned") {
        Ok(key) => key.keys()?.map(|k| k.to_lowercase()).collect(),
        Err(_) => Vec::new(),
    };
    let full_names: Vec<String> = store
        .open("Applications")
        .context("could not read the provisioned app packages")?
        .keys()?
        .collect();
    Ok(provisioned_from(full_names, &deprovisioned))
}

/// The provisioned packages among these full names, skipping deprovisioned
/// families (lowercased) and names that aren't package full names.
fn provisioned_from(full_names: Vec<String>, deprovisioned: &[String]) -> Vec<Installed> {
    full_names
        .into_iter()
        .filter_map(|full_name| {
            // name_version_architecture_resource_publisher
            let parts: Vec<&str> = full_name.split('_').collect();
            let [name, _, _, _, publisher] = parts[..] else {
                return None;
            };
            let family_name = format!("{name}_{publisher}");
            if deprovisioned.contains(&family_name.to_lowercase()) {
                return None;
            }
            Some(Installed {
                family_name,
                full_name,
                system: false,
            })
        })
        .collect()
}

/// Whether some user has this package installed. Counted as installed
/// when the users can't be read, so nothing is missed.
fn has_user(manager: &PackageManager, full_name: &HSTRING) -> bool {
    let Ok(users) = manager.FindUsers(full_name) else {
        return true;
    };
    users
        .into_iter()
        .any(|user| user.InstallState().ok() == Some(PackageInstallState::Installed))
}

/// A package's lowercased name and details, or `None` for a resource
/// package (languages, scales), which goes with its main package.
fn describe(package: &Package) -> Result<Option<(String, Installed)>> {
    if package.IsResourcePackage().unwrap_or(false) {
        return Ok(None);
    }
    let id = package.Id()?;
    let system = package.IsFramework().unwrap_or(false)
        || package.SignatureKind().ok() == Some(PackageSignatureKind::System);
    Ok(Some((
        id.Name()?.to_string_lossy().to_lowercase(),
        Installed {
            full_name: id.FullName()?.to_string_lossy(),
            family_name: id.FamilyName()?.to_string_lossy(),
            system,
        },
    )))
}

/// An app package that should be installed (`true`: only checked, since
/// vindu can't install it again) or removed for every user (`false`).
pub struct App {
    /// The package name, e.g. `Microsoft.BingNews`.
    pub name: String,
    pub install: bool,
}

impl App {
    /// Fails for packages Windows won't remove.
    fn removable<'a>(&self, found: &'a [Installed]) -> Result<&'a [Installed]> {
        if found.iter().any(|p| p.system) {
            bail!(
                "{} is a system or framework package, which Windows won't remove",
                self.name
            );
        }
        Ok(found)
    }
}

impl App {
    /// The full names of this app's provisioned packages, during the
    /// specialize pass.
    fn provisioned_early(&self) -> Vec<String> {
        let prefix = format!("{}_", self.name.to_lowercase());
        specialize::provisioned()
            .into_iter()
            .filter(|full| full.to_lowercase().starts_with(&prefix))
            .collect()
    }
}

impl Resource for App {
    fn label(&self) -> String {
        format!("package appx:{}", self.name)
    }

    fn check(&self, ctx: &mut Context) -> Result<Status> {
        if specialize::active() {
            return Ok(if self.provisioned_early().is_empty() {
                Status::Ok
            } else {
                Status::Remove {
                    what: "remove the provisioned copy".into(),
                }
            });
        }
        let inventory = ctx.appx()?;
        let installed = inventory.installed(&self.name);
        let provisioned = inventory.provisioned(&self.name);
        if self.install {
            if installed.is_empty() {
                bail!(
                    "{} is not installed, and vindu can't install app packages; \
                     install it from the Store (`packages.msstore`)",
                    self.name
                );
            }
            return Ok(Status::Ok);
        }
        self.removable(installed)?;
        self.removable(provisioned)?;
        Ok(match (installed.is_empty(), provisioned.is_empty()) {
            (true, true) => Status::Ok,
            (false, _) => Status::Remove {
                what: "remove for every user".into(),
            },
            (true, false) => Status::Remove {
                what: "remove the provisioned copy".into(),
            },
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        if specialize::active() {
            return remove_provisioned(&self.provisioned_early());
        }
        let inventory = ctx.appx()?;
        let installed = self.removable(inventory.installed(&self.name))?.to_vec();
        let provisioned = self.removable(inventory.provisioned(&self.name))?.to_vec();
        let manager = PackageManager::new().context("could not start the package manager")?;
        for package in &installed {
            manager
                .RemovePackageWithOptionsAsync(
                    &HSTRING::from(&package.full_name),
                    RemovalOptions::RemoveForAllUsers,
                )?
                .join()
                .with_context(|| format!("could not remove {}", package.full_name))?;
        }
        // Through DISM, as `Remove-AppxProvisionedPackage` does: deprovisioning
        // alone reports success but leaves some provisioned copies in place.
        let full_names: Vec<String> = provisioned.iter().map(|p| p.full_name.clone()).collect();
        remove_provisioned(&full_names)?;
        // Also keeps feature updates from provisioning the app again.
        let mut families: Vec<&str> = installed
            .iter()
            .chain(&provisioned)
            .map(|p| p.family_name.as_str())
            .collect();
        families.sort_unstable();
        families.dedup();
        for family in families {
            manager
                .DeprovisionPackageForAllUsersAsync(&HSTRING::from(family))?
                .join()
                .with_context(|| format!("could not deprovision {family}"))?;
        }
        ctx.reset_appx();
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        !self.install
    }

    fn specialize(&self) -> bool {
        // Keeping an app is only checked, once there is a user.
        !self.install
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, system: bool) -> Installed {
        Installed {
            full_name: format!("{name}_1.0.0.0_x64__8wekyb3d8bbwe"),
            family_name: format!("{name}_8wekyb3d8bbwe"),
            system,
        }
    }

    fn inventory() -> Inventory {
        let mut inventory = Inventory {
            all_users: true,
            ..Default::default()
        };
        for (name, system) in [
            ("Microsoft.BingNews", false),
            ("Microsoft.WindowsCalculator", false),
            ("Microsoft.VCLibs.140.00", true),
        ] {
            inventory
                .installed
                .insert(name.to_lowercase(), vec![package(name, system)]);
        }
        inventory.provisioned.insert(
            "clipchamp.clipchamp".into(),
            vec![package("Clipchamp.Clipchamp", false)],
        );
        inventory
    }

    fn check(name: &str, install: bool) -> Result<Status> {
        let mut ctx = Context::default();
        ctx.set_appx(inventory());
        App {
            name: name.into(),
            install,
        }
        .check(&mut ctx)
    }

    #[test]
    fn matches_names_exactly_in_any_case() {
        let inventory = inventory();
        assert_eq!(inventory.installed("microsoft.bingnews").len(), 1);
        assert!(inventory.installed("BingNews").is_empty());
        assert!(inventory.installed("Microsoft.Bing").is_empty());
    }

    #[test]
    fn removes_installed_and_provisioned_packages() {
        assert!(matches!(
            check("Microsoft.BingNews", false).unwrap(),
            Status::Remove { what } if what == "remove for every user"
        ));
        assert!(matches!(
            check("Clipchamp.Clipchamp", false).unwrap(),
            Status::Remove { what } if what == "remove the provisioned copy"
        ));
        assert!(matches!(
            check("Microsoft.ZuneVideo", false).unwrap(),
            Status::Ok
        ));
    }

    #[test]
    fn keeping_only_checks() {
        assert!(matches!(
            check("Microsoft.WindowsCalculator", true).unwrap(),
            Status::Ok
        ));
        let err = check("Microsoft.ZuneVideo", true)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("install it from the Store"), "{err}");
    }

    #[test]
    fn refuses_system_packages() {
        let err = check("Microsoft.VCLibs.140.00", false)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("won't remove"), "{err}");
    }

    #[test]
    fn reads_provisioned_full_names() {
        let found = provisioned_from(
            vec![
                "Microsoft.Todos_2.120.7961.0_neutral_~_8wekyb3d8bbwe".into(),
                "Microsoft.BingNews_4.1.24002.0_neutral_~_8wekyb3d8bbwe".into(),
                "not a package".into(),
            ],
            &["microsoft.bingnews_8wekyb3d8bbwe".into()],
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].family_name, "Microsoft.Todos_8wekyb3d8bbwe");
    }

    #[test]
    fn lists_provisioned_packages_from_the_registry() {
        // Reading only.
        provisioned_in_registry().unwrap();
    }

    #[test]
    fn lists_this_users_packages() {
        // Reading only. Every Windows install has the Store's runtime
        // libraries, as a framework package.
        let inventory = Inventory::load().unwrap();
        let total: usize = inventory.installed.values().map(Vec::len).sum();
        assert!(total > 0);
    }
}
