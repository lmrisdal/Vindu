//! `settings.windowsUpdate`: Settings > Windows Update.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag, policy};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WindowsUpdate {
    /// "Get the latest updates as soon as they're available": new features
    /// and non-security updates before they reach everyone. Machine-wide
    /// (HKLM): needs vindu to run as administrator.
    pub get_latest_updates_asap: Option<bool>,
    /// Windows Update checking for, downloading and installing updates on
    /// its own. `false` sets a policy that leaves updating to you: Check for
    /// updates in Settings still works. Windows Home may ignore it.
    /// Machine-wide: needs admin.
    pub enable_automatic_updates: Option<bool>,
    /// Restarting automatically to finish updates while someone is signed
    /// in. `false` sets a policy that waits for you to restart.
    /// Machine-wide: needs admin.
    pub restart_for_updates_while_signed_in: Option<bool>,
    /// Driver updates through Windows Update. `false` sets a policy that
    /// leaves them out. Machine-wide: needs admin.
    pub include_drivers_in_updates: Option<bool>,
    /// Delivery Optimization (Advanced options): sharing Windows and Store
    /// updates with other PCs. `false` sets a policy that downloads updates
    /// from Microsoft only. Machine-wide: needs admin.
    pub enable_delivery_optimization: Option<bool>,
}

const POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
const AU_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU";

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
    if let Some(on) = update.enable_automatic_updates {
        policy(out, on, AU_POLICY, "NoAutoUpdate", 1, &[])?;
    }
    if let Some(on) = update.restart_for_updates_while_signed_in {
        policy(out, on, AU_POLICY, "NoAutoRebootWithLoggedOnUsers", 1, &[])?;
    }
    if let Some(on) = update.include_drivers_in_updates {
        policy(out, on, POLICY, "ExcludeWUDriversInQualityUpdate", 1, &[])?;
    }
    if let Some(on) = update.enable_delivery_optimization {
        // Download mode 0: HTTP only, no peers.
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization",
            "DODownloadMode",
            0,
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
        let config = Config::parse(
            "settings:\n  windowsUpdate:\n    getLatestUpdatesAsap: false\n    \
             enableAutomaticUpdates: false\n    restartForUpdatesWhileSignedIn: true\n    \
             includeDriversInUpdates: false\n    enableDeliveryOptimization: false\n",
        )
        .unwrap();
        let update = config.settings.windows_update.unwrap();
        assert_eq!(update.get_latest_updates_asap, Some(false));
        let mut out = Vec::new();
        super::resources(&update, &mut out).unwrap();
        assert_eq!(out.len(), 5);
    }
}
