//! `settings.notifications`: System > Notifications.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag, policy};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Notifications {
    /// "Notifications": get notifications from apps and other senders.
    pub enable: Option<bool>,
    /// "Show notifications on the lock screen".
    pub show_on_lock_screen: Option<bool>,
    /// "Allow notifications to play sounds".
    pub play_sounds: Option<bool>,
    /// Additional settings: "Show the Windows welcome experience after updates
    /// and when signed in to show what's new and suggested".
    pub show_welcome_experience: Option<bool>,
    /// Additional settings: "Suggest ways to get the most out of Windows and
    /// finish setting up this device".
    pub suggest_finishing_setup: Option<bool>,
    /// Additional settings: "Get tips and suggestions when using Windows".
    pub show_tips: Option<bool>,
    /// The notification center and calendar flyout from the taskbar clock.
    /// `false` sets a policy that removes them. Needs admin.
    pub enable_notification_center: Option<bool>,
}

const SIGN_OUT: Effect = Effect::Note("Notification changes fully take effect after you sign out.");

pub fn resources(notifications: &Notifications, out: &mut Resources) -> Result<()> {
    if let Some(on) = notifications.enable_notification_center {
        policy(
            out,
            on,
            r"HKCU\Software\Policies\Microsoft\Windows\Explorer",
            "DisableNotificationCenter",
            1,
            &[Effect::RestartExplorer],
        )?;
    }

    const SETTINGS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
    const CDM: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
    if let Some(on) = notifications.enable {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\PushNotifications",
            "ToastEnabled",
            flag(on),
            &[SIGN_OUT],
        )?;
    }
    if let Some(on) = notifications.show_on_lock_screen {
        dword(
            out,
            SETTINGS,
            "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK",
            flag(on),
            &[SIGN_OUT],
        )?;
    }
    if let Some(on) = notifications.play_sounds {
        dword(
            out,
            SETTINGS,
            "NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND",
            flag(on),
            &[SIGN_OUT],
        )?;
    }
    if let Some(on) = notifications.show_welcome_experience {
        dword(out, CDM, "SubscribedContent-310093Enabled", flag(on), &[])?;
    }
    if let Some(on) = notifications.suggest_finishing_setup {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
            "ScoobeSystemSettingEnabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = notifications.show_tips {
        dword(out, CDM, "SubscribedContent-338389Enabled", flag(on), &[])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn parses_notifications() {
        let config = Config::parse(
            "
settings:
  notifications:
    enable: true
    showOnLockScreen: false
    playSounds: false
    showWelcomeExperience: false
    suggestFinishingSetup: false
    showTips: false
",
        )
        .unwrap();
        let notifications = config.settings.notifications.unwrap();
        assert_eq!(notifications.enable, Some(true));
        assert_eq!(notifications.show_tips, Some(false));
        let mut out = Vec::new();
        super::resources(&notifications, &mut out).unwrap();
        assert_eq!(out.len(), 6);
    }

    #[test]
    fn rejects_unknown_option() {
        assert!(Config::parse("settings:\n  notifications:\n    doNotDisturb: true\n").is_err());
    }
}
