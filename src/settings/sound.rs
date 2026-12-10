//! `settings.sound`: System > Sound, and the Sound control panel it links to
//! (Sounds and Communications tabs).

mod devices;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_registry::{CURRENT_USER, Key};

use super::{Resources, dword, flag};
use crate::resource::{Context, Resource, Status};
use devices::{Flow, Use};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Sound {
    /// Output: "Choose where to play sound" (a device's "Use as default for
    /// audio"). Use the device's full name: the two lines Settings shows,
    /// the second in parentheses, e.g. `Speakers (EDIFIER M60)` for a
    /// device listed as "Speakers" over "EDIFIER M60". The device must be
    /// connected; if it isn't found, the error lists the connected names.
    pub output_device: Option<String>,
    /// Output device: "Use as default for communications", used by calling
    /// apps. Full name, as for `outputDevice`.
    pub communications_output_device: Option<String>,
    /// Input: "Choose a device for speaking or recording" (a device's "Use
    /// as default for audio"). Full name, as for `outputDevice`, e.g.
    /// `Microphone (USB Audio)`.
    pub input_device: Option<String>,
    /// Input device: "Use as default for communications", used by calling
    /// apps. Full name, as for `outputDevice`.
    pub communications_input_device: Option<String>,
    /// Sound control panel > Sounds: "Sound Scheme". Windows default:
    /// `windowsDefault`.
    pub sound_scheme: Option<SoundScheme>,
    /// Sound control panel > Sounds: "Play Windows Startup sound".
    /// Machine-wide (HKLM): needs vindu to run as administrator.
    pub play_startup_sound: Option<bool>,
    /// Sound control panel > Communications: "When Windows detects
    /// communications activity". Windows default: `reduceBy80`.
    pub communications_activity: Option<CommunicationsActivity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SoundScheme {
    WindowsDefault,
    NoSounds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CommunicationsActivity {
    /// "Mute all other sounds".
    MuteOthers,
    /// "Reduce the volume of other sounds by 80%".
    ReduceBy80,
    /// "Reduce the volume of other sounds by 50%".
    ReduceBy50,
    /// "Do nothing".
    DoNothing,
}

pub fn resources(sound: &Sound, out: &mut Resources) -> Result<()> {
    for (name, flow, usage, option) in [
        (
            &sound.output_device,
            Flow::Output,
            Use::Audio,
            "outputDevice",
        ),
        (
            &sound.communications_output_device,
            Flow::Output,
            Use::Communications,
            "communicationsOutputDevice",
        ),
        (&sound.input_device, Flow::Input, Use::Audio, "inputDevice"),
        (
            &sound.communications_input_device,
            Flow::Input,
            Use::Communications,
            "communicationsInputDevice",
        ),
    ] {
        if let Some(name) = name {
            if name.trim().is_empty() {
                bail!("settings.sound.{option} must not be empty");
            }
            out.push(Box::new(DefaultDevice {
                flow,
                usage,
                name: name.clone(),
            }));
        }
    }
    if let Some(scheme) = sound.sound_scheme {
        out.push(Box::new(Scheme(scheme)));
    }
    if let Some(on) = sound.play_startup_sound {
        // Older builds read the first value, Windows 11 the second; the
        // Sound control panel writes both.
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\LogonUI\BootAnimation",
            "DisableStartupSound",
            flag(!on),
            &[],
        )?;
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\EditionOverrides",
            "UserSetting_DisableStartupSound",
            flag(!on),
            &[],
        )?;
    }
    if let Some(activity) = sound.communications_activity {
        let value = match activity {
            CommunicationsActivity::MuteOthers => 0,
            CommunicationsActivity::ReduceBy80 => 1,
            CommunicationsActivity::ReduceBy50 => 2,
            CommunicationsActivity::DoNothing => 3,
        };
        dword(
            out,
            r"HKCU\Software\Microsoft\Multimedia\Audio",
            "UserDuckingPreference",
            value,
            &[],
        )?;
    }
    Ok(())
}

/// The default output or input device for audio or communications, chosen
/// by name.
struct DefaultDevice {
    flow: Flow,
    usage: Use,
    name: String,
}

impl DefaultDevice {
    /// The id of the connected device with this name.
    fn find(&self) -> Result<String> {
        let devices = devices::list(self.flow)?;
        if let Some(device) = devices
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(&self.name))
        {
            return Ok(device.id.clone());
        }
        let names: Vec<_> = devices.iter().map(|d| format!("\"{}\"", d.name)).collect();
        bail!(
            "no connected {} device named \"{}\"; connected: {}",
            self.flow.noun(),
            self.name,
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        )
    }
}

impl Resource for DefaultDevice {
    fn label(&self) -> String {
        match self.usage {
            Use::Audio => format!("default {} device", self.flow.noun()),
            Use::Communications => format!("default communications {} device", self.flow.noun()),
        }
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let wanted = self.find()?;
        let current = devices::default_id(self.flow, self.usage)?;
        if current.as_deref() == Some(&wanted) {
            return Ok(Status::Ok);
        }
        let from = current.and_then(|id| {
            devices::list(self.flow)
                .ok()?
                .into_iter()
                .find(|d| d.id == id)
                .map(|d| d.name)
        });
        Ok(Status::Change {
            from,
            to: self.name.clone(),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        devices::set_default(&self.find()?, self.usage)
    }
}

const SCHEMES: &str = r"AppEvents\Schemes";

/// The sound scheme: its name, and the sound every event plays (`.Current`),
/// copied from the scheme the way the Sound control panel does.
struct Scheme(SoundScheme);

impl Scheme {
    fn name(&self) -> &'static str {
        match self.0 {
            SoundScheme::WindowsDefault => ".Default",
            SoundScheme::NoSounds => ".None",
        }
    }

    /// Every event key (`Apps\<app>\<event>`) and the sound it should play.
    fn wanted(&self) -> Result<Vec<(String, String)>> {
        let apps_path = format!(r"{SCHEMES}\Apps");
        let apps = CURRENT_USER
            .open(&apps_path)
            .context("could not read the sound events")?;
        let mut out = Vec::new();
        for app in apps.keys()? {
            let Ok(app_key) = apps.open(&app) else {
                continue;
            };
            for event in app_key.keys()? {
                let Ok(event_key) = app_key.open(&event) else {
                    continue;
                };
                let sound = match self.0 {
                    SoundScheme::NoSounds => String::new(),
                    SoundScheme::WindowsDefault => event_key
                        .open(".Default")
                        .and_then(|k| k.get_string(""))
                        .map(|s| expand(&s))
                        .unwrap_or_default(),
                };
                out.push((format!(r"{apps_path}\{app}\{event}"), sound));
            }
        }
        Ok(out)
    }

    /// The scheme in use, and the events whose sound differs from `wanted`.
    fn differences(&self) -> Result<(String, Vec<(String, String)>)> {
        let current = CURRENT_USER
            .open(SCHEMES)
            .and_then(|k| k.get_string(""))
            .unwrap_or_default();
        let differ = self
            .wanted()?
            .into_iter()
            .filter(|(event, sound)| {
                let now = CURRENT_USER
                    .open(format!(r"{event}\.Current"))
                    .and_then(|k| k.get_string(""))
                    .unwrap_or_default();
                !expand(&now).eq_ignore_ascii_case(sound)
            })
            .collect();
        Ok((current, differ))
    }
}

/// Expands `%VAR%` references, as Windows does when playing the sound.
fn expand(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let Some(len) = rest[start + 1..].find('%') else {
            break;
        };
        let name = &rest[start + 1..start + 1 + len];
        out.push_str(&rest[..start]);
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&rest[start..start + len + 2]),
        }
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    out
}

fn scheme_name(raw: &str) -> Option<&'static str> {
    match raw {
        ".Default" => Some("windowsDefault"),
        ".None" => Some("noSounds"),
        _ => None,
    }
}

impl Resource for Scheme {
    fn label(&self) -> String {
        "sound scheme".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (current, differ) = self.differences()?;
        if current == self.name() && differ.is_empty() {
            return Ok(Status::Ok);
        }
        let to = scheme_name(self.name()).unwrap_or_default().to_string();
        let from = match scheme_name(&current) {
            Some(name) if differ.is_empty() => Some(name.to_string()),
            Some(name) => Some(format!("{name} with {} changed sounds", differ.len())),
            None if current.is_empty() => None,
            None => Some(format!("\"{current}\"")),
        };
        Ok(Status::Change { from, to })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (_, differ) = self.differences()?;
        for (event, sound) in differ {
            let key: Key = CURRENT_USER
                .create(format!(r"{event}\.Current"))
                .with_context(|| format!("could not open {event}"))?;
            key.set_string("", &sound)?;
        }
        CURRENT_USER
            .create(SCHEMES)?
            .set_string("", self.name())
            .context("could not set the sound scheme")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Sound> {
        let cfg = Config::parse(&format!("settings:\n  sound:\n{yaml}"))?;
        Ok(cfg.settings.sound.unwrap())
    }

    #[test]
    fn parses_all_options() {
        let s = parse(
            "    outputDevice: Speakers (Realtek(R) Audio)\n    inputDevice: Microphone\n    \
             communicationsOutputDevice: Headset\n    communicationsInputDevice: Headset\n    \
             soundScheme: noSounds\n    playStartupSound: false\n    \
             communicationsActivity: doNothing\n",
        )
        .unwrap();
        assert_eq!(
            s.output_device.as_deref(),
            Some("Speakers (Realtek(R) Audio)")
        );
        assert_eq!(s.sound_scheme, Some(SoundScheme::NoSounds));
        let mut out = Resources::new();
        resources(&s, &mut out).unwrap();
        assert_eq!(out.len(), 8);
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(parse("    soundScheme: quiet\n").is_err());
        assert!(parse("    communicationsActivity: reduceBy30\n").is_err());
        let s = parse("    outputDevice: \" \"\n").unwrap();
        assert!(resources(&s, &mut Resources::new()).is_err());
    }

    #[test]
    fn expands_variables() {
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(
            expand(r"%SystemRoot%\media\a.wav"),
            format!(r"{root}\media\a.wav")
        );
        assert_eq!(expand("50% off"), "50% off");
        assert_eq!(expand("%NoSuchVariable%"), "%NoSuchVariable%");
    }

    #[test]
    fn reads_devices_and_scheme() {
        for flow in [Flow::Output, Flow::Input] {
            let devices = devices::list(flow).unwrap();
            for usage in [Use::Audio, Use::Communications] {
                if let Some(id) = devices::default_id(flow, usage).unwrap() {
                    assert!(devices.iter().any(|d| d.id == id));
                }
            }
        }
        Scheme(SoundScheme::WindowsDefault).differences().unwrap();
    }
}
