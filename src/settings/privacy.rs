//! `settings.privacy`: Privacy & security > General, Speech, Inking & typing
//! personalization, Diagnostics & feedback, Location, Activity history.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, absent, dword, flag, policy, qword, string};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Privacy {
    /// General: "Let apps show me personalized ads by using my advertising ID".
    pub enable_advertising_id: Option<bool>,
    /// General: "Let websites show me locally relevant content by accessing my
    /// language list".
    pub share_language_list_with_websites: Option<bool>,
    /// General: "Let Windows improve Start and search results by tracking app
    /// launches".
    pub track_app_launches: Option<bool>,
    /// General: "Show me suggested content in the Settings app".
    pub show_suggested_content_in_settings: Option<bool>,
    /// General: "Show me notifications in the Settings app".
    pub show_notifications_in_settings: Option<bool>,
    /// Speech: "Online speech recognition".
    pub enable_online_speech_recognition: Option<bool>,
    /// Inking & typing personalization: "Custom inking and typing dictionary"
    /// (learns from your typing and handwriting, uses your contacts).
    pub enable_inking_and_typing_personalization: Option<bool>,
    /// Diagnostics & feedback: "Improve inking and typing" (sends inking and
    /// typing data to Microsoft).
    pub improve_inking_and_typing: Option<bool>,
    /// Diagnostics & feedback: "Tailored experiences" (personalized tips, ads
    /// and recommendations based on diagnostic data).
    pub enable_tailored_experiences: Option<bool>,
    /// Diagnostics & feedback: "Send optional diagnostic data". Machine-wide
    /// (HKLM): needs vindu to run as administrator. An organization policy
    /// can still cap the level.
    pub send_optional_diagnostic_data: Option<bool>,
    /// Diagnostics & feedback: "Feedback frequency", how often Windows asks
    /// for your feedback.
    pub feedback_frequency: Option<FeedbackFrequency>,
    /// Location: "Location services", for every user of this PC.
    /// Machine-wide (HKLM): needs vindu to run as administrator.
    pub enable_location_services: Option<bool>,
    /// Find my device: "Find my device", which saves this PC's location
    /// so you can find it. `false` sets a machine-wide policy (HKLM), so it
    /// needs vindu to run as administrator; `true` removes the policy.
    pub enable_find_my_device: Option<bool>,
    /// Activity history: "Store my activity history on this device". Set
    /// through the machine-wide group policy (HKLM, "Allow publishing of User
    /// Activities"), so it needs vindu to run as administrator and applies to
    /// every user; the Settings toggle then shows as managed.
    pub store_activity_history: Option<bool>,
    /// Microsoft 365 and account offers on the Home page of Settings.
    /// `false` sets a policy that hides them. Machine-wide: needs admin.
    pub show_microsoft365_ads_in_settings: Option<bool>,
    /// Device encryption turning on by itself, which happens on some PCs
    /// when you sign in with a Microsoft account. `false` prevents it; it
    /// doesn't decrypt a drive that is already encrypted. Machine-wide:
    /// needs admin.
    pub automatic_device_encryption: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FeedbackFrequency {
    /// Windows decides (the default).
    Automatic,
    Always,
    OnceADay,
    OnceAWeek,
    Never,
}

pub fn resources(privacy: &Privacy, out: &mut Resources) -> Result<()> {
    if let Some(on) = privacy.show_microsoft365_ads_in_settings {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent",
            "DisableConsumerAccountStateContent",
            1,
            &[],
        )?;
    }
    if let Some(on) = privacy.automatic_device_encryption {
        policy(
            out,
            on,
            r"HKLM\SYSTEM\CurrentControlSet\Control\BitLocker",
            "PreventDeviceEncryption",
            1,
            &[],
        )?;
    }

    if let Some(on) = privacy.enable_advertising_id {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
            "Enabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.share_language_list_with_websites {
        dword(
            out,
            r"HKCU\Control Panel\International\User Profile",
            "HttpAcceptLanguageOptOut",
            flag(!on),
            &[],
        )?;
    }
    if let Some(on) = privacy.track_app_launches {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "Start_TrackProgs",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.show_suggested_content_in_settings {
        const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
        for name in [
            "SubscribedContent-338393Enabled",
            "SubscribedContent-353694Enabled",
            "SubscribedContent-353696Enabled",
        ] {
            dword(out, KEY, name, flag(on), &[])?;
        }
    }
    if let Some(on) = privacy.show_notifications_in_settings {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\SystemSettings\AccountNotifications",
            "EnableAccountNotifications",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.enable_online_speech_recognition {
        dword(
            out,
            r"HKCU\Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
            "HasAccepted",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.enable_inking_and_typing_personalization {
        const KEY: &str = r"HKCU\Software\Microsoft\InputPersonalization";
        dword(out, KEY, "RestrictImplicitInkCollection", flag(!on), &[])?;
        dword(out, KEY, "RestrictImplicitTextCollection", flag(!on), &[])?;
        dword(
            out,
            r"HKCU\Software\Microsoft\InputPersonalization\TrainedDataStore",
            "HarvestContacts",
            flag(on),
            &[],
        )?;
        dword(
            out,
            r"HKCU\Software\Microsoft\Personalization\Settings",
            "AcceptedPrivacyPolicy",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.improve_inking_and_typing {
        dword(
            out,
            r"HKCU\Software\Microsoft\Input\TIPC",
            "Enabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.enable_tailored_experiences {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Privacy",
            "TailoredExperiencesWithDiagnosticDataEnabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.send_optional_diagnostic_data {
        // 1 = required only, 3 = required and optional.
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection",
            "AllowTelemetry",
            if on { 3 } else { 1 },
            &[],
        )?;
    }
    if let Some(frequency) = privacy.feedback_frequency {
        // How many times Windows may ask within a period (in 100 ns units,
        // despite the name); neither value set means automatic.
        const KEY: &str = r"HKCU\Software\Microsoft\Siuf\Rules";
        const DAY: u64 = 864_000_000_000;
        let (count, period) = match frequency {
            FeedbackFrequency::Automatic => (None, None),
            FeedbackFrequency::Always => (None, Some(100_000_000)),
            FeedbackFrequency::OnceADay => (Some(1), Some(DAY)),
            FeedbackFrequency::OnceAWeek => (Some(1), Some(7 * DAY)),
            FeedbackFrequency::Never => (Some(0), None),
        };
        match count {
            Some(count) => dword(out, KEY, "NumberOfSIUFInPeriod", count, &[])?,
            None => absent(out, KEY, "NumberOfSIUFInPeriod", &[])?,
        }
        match period {
            Some(period) => qword(out, KEY, "PeriodInNanoSeconds", period, &[])?,
            None => absent(out, KEY, "PeriodInNanoSeconds", &[])?,
        }
    }
    if let Some(on) = privacy.enable_location_services {
        string(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
            "Value",
            if on { "Allow" } else { "Deny" },
            &[],
        )?;
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Sensor\Overrides\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}",
            "SensorPermissionState",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = privacy.enable_find_my_device {
        const KEY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\FindMyDevice";
        if on {
            absent(out, KEY, "AllowFindMyDevice", &[])?;
        } else {
            dword(out, KEY, "AllowFindMyDevice", 0, &[])?;
        }
    }
    if let Some(on) = privacy.store_activity_history {
        dword(
            out,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System",
            "PublishUserActivities",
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
    fn parses_privacy() {
        let config = Config::parse(
            "
settings:
  privacy:
    enableAdvertisingId: false
    shareLanguageListWithWebsites: false
    trackAppLaunches: false
    showSuggestedContentInSettings: false
    showNotificationsInSettings: false
    enableOnlineSpeechRecognition: false
    enableInkingAndTypingPersonalization: false
    improveInkingAndTyping: false
    enableTailoredExperiences: false
    sendOptionalDiagnosticData: false
    feedbackFrequency: never
    enableLocationServices: false
    enableFindMyDevice: false
    storeActivityHistory: false
",
        )
        .unwrap();
        let privacy = config.settings.privacy.unwrap();
        assert_eq!(privacy.enable_advertising_id, Some(false));
        assert_eq!(privacy.store_activity_history, Some(false));
        let mut out = Vec::new();
        super::resources(&privacy, &mut out).unwrap();
        assert_eq!(out.len(), 21);
    }

    #[test]
    fn rejects_unknown_option() {
        assert!(Config::parse("settings:\n  privacy:\n    advertisingId: false\n").is_err());
    }
}
