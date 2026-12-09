//! Modules turn the config into concrete resources.
//!
//! Packages and raw registry values map directly; `settings` areas live in
//! `src/settings/`, one file per area, and `wsl` in `src/wsl.rs`.

use anyhow::Result;

use crate::registry::RegistryValue;
use crate::resource::Resource;
use crate::settings;
use crate::winget::WingetPackage;
use crate::wsl;

pub fn resources(config: &crate::config::Config) -> Result<Vec<Box<dyn Resource>>> {
    let mut out: Vec<Box<dyn Resource>> = Vec::new();

    for (id, package) in &config.packages {
        out.push(Box::new(WingetPackage {
            id: id.clone(),
            source: package.source.clone(),
        }));
    }
    settings::resources(&config.settings, &mut out)?;
    for (path, values) in &config.registry {
        for (name, value) in values {
            out.push(Box::new(RegistryValue::new(path, name, value.clone())?));
        }
    }
    // Last: installing WSL may need a restart before distros can be set up.
    if let Some(wsl) = &config.wsl {
        wsl::resources(wsl, &mut out)?;
    }
    Ok(out)
}
