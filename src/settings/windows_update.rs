//! `settings.windowsUpdate`: Settings > Windows Update.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WindowsUpdate {
    /// "Get the latest updates as soon as they're available": new features
    /// and non-security updates before they reach everyone. Machine-wide
    /// (HKLM): needs vindu to run as administrator.
    pub get_latest_updates_asap: Option<bool>,
}

pub fn resources(update: &WindowsUpdate, out: &mut Resources) -> Result<()> {
    if let Some(on) = update.get_latest_updates_asap {
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings",
            "IsContinuousInnovationOptedIn",
            flag(on),
            &[],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn parses_windows_update() {
        let config =
            Config::parse("settings:\n  windowsUpdate:\n    getLatestUpdatesAsap: false\n")
                .unwrap();
        let update = config.settings.windows_update.unwrap();
        assert_eq!(update.get_latest_updates_asap, Some(false));
        let mut out = Vec::new();
        super::resources(&update, &mut out).unwrap();
        assert_eq!(out.len(), 1);
    }
}
