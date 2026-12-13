//! Turns each section of the config into concrete resources.
//!
//! Services and raw registry values map directly; `packages` live in
//! `src/packages/`, `programs` in `src/programs/` (their packages go through
//! `packages`), `settings` areas in `src/settings/`, one file per area,
//! `tweaks` in `src/tweaks.rs`, `scheduledTasks` in `src/scheduled_tasks.rs`,
//! `files` in `src/files.rs` and `wsl` in `src/wsl/`.

use anyhow::Result;

use crate::files;
use crate::packages;
use crate::programs;
use crate::registry::{self, RegistryValue};
use crate::resource::Resource;
use crate::scheduled_tasks;
use crate::services::Service;
use crate::settings;
use crate::tweaks;
use crate::wsl;

pub fn resources(
    config: &crate::config::Config,
    state: &crate::state::State,
) -> Result<Vec<Box<dyn Resource>>> {
    let mut out: Vec<Box<dyn Resource>> = Vec::new();

    let mut wanted = packages::wanted(&config.packages)?;
    let mut program_settings = Vec::new();
    let loaded = crate::modules::load(&config.modules, &programs::built_in())?;
    programs::resources(
        &config.programs,
        &loaded,
        &mut wanted,
        &mut program_settings,
    )?;
    packages::resources(&config.packages, wanted, state.packages(), &mut out)?;
    out.extend(program_settings);
    // After packages, so a file can go into an app's folder once it exists.
    files::resources(&config.files, &mut out)?;
    settings::resources(&config.settings, &mut out)?;
    tweaks::resources(&config.tweaks, &mut out)?;
    for (name, startup) in &config.services {
        out.push(Box::new(Service {
            name: name.clone(),
            startup: *startup,
        }));
    }
    scheduled_tasks::resources(&config.scheduled_tasks, &mut out)?;
    for (path, value) in &config.registry {
        let (key, name) = registry::split_value_path(path)?;
        out.push(Box::new(RegistryValue::new(key, name, value.clone())?));
    }
    // Last: installing WSL may need a restart before distros can be set up.
    if let Some(wsl) = &config.wsl {
        wsl::resources(wsl, &mut out)?;
    }
    Ok(out)
}
