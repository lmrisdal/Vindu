//! `settings.privacy`: Privacy & security > General, Speech, Inking & typing
//! personalization, Diagnostics & feedback, Location, Activity history.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag, string};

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
    /// Location: "Location services", for every user of this PC.
    /// Machine-wide (HKLM): needs vindu to run as administrator.
    pub enable_location_services: Option<bool>,
    /// Activity history: "Store my activity history on this device". Set
    /// through the machine-wide group policy (HKLM, "Allow publishing of User
    /// Activities"), so it needs vindu to run as administrator and applies to
    /// every user; the Settings toggle then shows as managed.
    pub store_activity_history: Option<bool>,
}

pub fn resources(privacy: &Privacy, out: &mut Resources) -> Result<()> {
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
    enableOnlineSpeechRecognition: false
    enableInkingAndTypingPersonalization: false
    improveInkingAndTyping: false
    enableTailoredExperiences: false
    sendOptionalDiagnosticData: false
    enableLocationServices: false
    storeActivityHistory: false
",
        )
        .unwrap();
        let privacy = config.settings.privacy.unwrap();
        assert_eq!(privacy.enable_advertising_id, Some(false));
        assert_eq!(privacy.store_activity_history, Some(false));
        let mut out = Vec::new();
        super::resources(&privacy, &mut out).unwrap();
        assert_eq!(out.len(), 17);
    }

    #[test]
    fn rejects_unknown_option() {
        assert!(Config::parse("settings:\n  privacy:\n    advertisingId: false\n").is_err());
    }
}
