//! Registry value resource.

use anyhow::{Context as _, Result, bail};

use crate::config::RegistryData;
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

impl Hive {
    pub fn short(self) -> &'static str {
        match self {
            Hive::CurrentUser => "HKCU",
            Hive::LocalMachine => "HKLM",
        }
    }

    fn key(self) -> &'static windows_registry::Key {
        match self {
            Hive::CurrentUser => windows_registry::CURRENT_USER,
            Hive::LocalMachine => windows_registry::LOCAL_MACHINE,
        }
    }
}

/// Split `HKCU\Software\Foo` into the hive and the rest of the path.
pub fn parse_path(path: &str) -> Result<(Hive, String)> {
    let path = path.trim_start_matches("Registry::").replace('/', "\\");
    let (root, rest) = path.split_once('\\').unwrap_or((path.as_str(), ""));
    let hive = match root.trim_end_matches(':').to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => Hive::CurrentUser,
        "HKLM" | "HKEY_LOCAL_MACHINE" => Hive::LocalMachine,
        other => bail!("unsupported registry hive '{other}' in '{path}' (use HKCU or HKLM)"),
    };
    if rest.is_empty() {
        bail!("registry path '{path}' has no key after the hive");
    }
    Ok((hive, rest.trim_matches('\\').to_string()))
}

pub struct RegistryValue {
    pub hive: Hive,
    pub path: String,
    pub name: String,
    pub value: RegistryData,
    pub effects: Vec<Effect>,
}

impl RegistryValue {
    pub fn new(path: &str, name: &str, value: RegistryData) -> Result<Self> {
        let (hive, path) = parse_path(path)?;
        Ok(Self {
            hive,
            path,
            name: name.to_string(),
            value,
            effects: Vec::new(),
        })
    }

    pub fn with_effect(mut self, effect: Effect) -> Self {
        self.effects.push(effect);
        self
    }

    fn read(&self) -> Option<RegistryData> {
        let key = self.hive.key().open(&self.path).ok()?;
        // Read with the type we want; fall back to the other so a wrong type
        // shows up as a change instead of as "missing".
        let as_dword = || key.get_u32(&self.name).ok().map(RegistryData::Dword);
        let as_string = || key.get_string(&self.name).ok().map(RegistryData::String);
        match self.value {
            RegistryData::Dword(_) => as_dword().or_else(as_string),
            RegistryData::String(_) => as_string().or_else(as_dword),
        }
    }
}

impl Resource for RegistryValue {
    fn label(&self) -> String {
        format!(
            "registry {}\\{} {}",
            self.hive.short(),
            self.path,
            self.name
        )
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(match self.read() {
            Some(current) if current == self.value => Status::Ok,
            current => Status::Change {
                from: current.map(|c| c.to_string()),
                to: self.value.to_string(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let key = self
            .hive
            .key()
            .create(&self.path)
            .with_context(|| format!("could not open {}\\{}", self.hive.short(), self.path))?;
        match &self.value {
            RegistryData::Dword(n) => key.set_u32(&self.name, *n)?,
            RegistryData::String(s) => key.set_string(&self.name, s)?,
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        self.hive == Hive::LocalMachine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hives() {
        assert_eq!(
            parse_path(r"HKCU\Control Panel\Mouse").unwrap(),
            (Hive::CurrentUser, r"Control Panel\Mouse".to_string())
        );
        assert_eq!(
            parse_path(r"HKEY_LOCAL_MACHINE\SOFTWARE\X").unwrap().0,
            Hive::LocalMachine
        );
        assert_eq!(parse_path(r"HKCU:\Software\X").unwrap().1, r"Software\X");
        assert!(parse_path(r"HKCR\foo").is_err());
        assert!(parse_path("HKCU").is_err());
    }
}
