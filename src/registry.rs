//! Registry value resource.

use anyhow::{Context as _, Result, bail};

use windows_sys::Win32::Storage::FileSystem::DELETE;

use crate::config::RegistryData;
use crate::media::specialize;
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
    /// `HKEY_USERS`, e.g. `HKU\.DEFAULT` for the sign-in screen.
    Users,
}

impl Hive {
    pub fn short(self) -> &'static str {
        match self {
            Hive::CurrentUser => "HKCU",
            Hive::LocalMachine => "HKLM",
            Hive::Users => "HKU",
        }
    }

    fn key(self) -> &'static windows_registry::Key {
        match self {
            Hive::CurrentUser => windows_registry::CURRENT_USER,
            Hive::LocalMachine => windows_registry::LOCAL_MACHINE,
            Hive::Users => windows_registry::USERS,
        }
    }

    /// Where `path` really is: in this hive, or during Windows Setup's
    /// specialize pass, where `specialize::map` says (HKCU is then the
    /// default user's registry file).
    fn locate(self, path: &str) -> Result<(&'static windows_registry::Key, String)> {
        if specialize::active() {
            let (hive, path) = specialize::map(self, path).with_context(|| {
                format!(
                    "{}\\{path} can't be changed before any account exists",
                    self.short()
                )
            })?;
            return Ok((hive.key(), path));
        }
        Ok((self.key(), path.to_string()))
    }

    fn open(self, path: &str) -> Result<windows_registry::Key> {
        let (root, path) = self.locate(path)?;
        Ok(root.open(&path)?)
    }

    fn create(self, path: &str) -> Result<windows_registry::Key> {
        let (root, path) = self.locate(path)?;
        root.create(&path)
            .with_context(|| format!("could not open {}\\{path}", self.short()))
    }

    /// Whether a resource writing to `path` can run in the specialize pass.
    fn specialize(self, path: &str) -> bool {
        specialize::map(self, path).is_some()
    }

    /// Whether writing to `path` in this hive needs administrator rights.
    /// The user can only read their own policy keys in HKCU.
    pub fn needs_admin(self, path: &str) -> bool {
        const USER_POLICIES: [&str; 2] = [
            r"software\policies",
            r"software\microsoft\windows\currentversion\policies",
        ];
        let path = path.to_ascii_lowercase();
        self != Hive::CurrentUser
            || USER_POLICIES.iter().any(|p| {
                path.strip_prefix(p)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
            })
    }
}

/// Split `HKCU\Software\Foo` into the hive and the rest of the path.
pub fn parse_path(path: &str) -> Result<(Hive, String)> {
    let path = path.trim_start_matches("Registry::").replace('/', "\\");
    let (root, rest) = path.split_once('\\').unwrap_or((path.as_str(), ""));
    let hive = match root.trim_end_matches(':').to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => Hive::CurrentUser,
        "HKLM" | "HKEY_LOCAL_MACHINE" => Hive::LocalMachine,
        "HKU" | "HKEY_USERS" => Hive::Users,
        other => bail!("unsupported registry hive '{other}' in '{path}' (use HKCU, HKLM or HKU)"),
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
        let key = self.hive.open(&self.path).ok()?;
        // Read with the type we want; fall back to the other so a wrong type
        // shows up as a change instead of as "missing".
        let as_dword = || key.get_u32(&self.name).ok().map(RegistryData::Dword);
        let as_string = || key.get_string(&self.name).ok().map(RegistryData::String);
        match self.value {
            RegistryData::Dword(_) => as_dword().or_else(as_string),
            RegistryData::String(_) => as_string().or_else(as_dword),
            // A REG_DWORD with the same number counts as a match.
            RegistryData::Qword(_) => key
                .get_u64(&self.name)
                .ok()
                .map(RegistryData::Qword)
                .or_else(as_string),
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
        let key = self.hive.create(&self.path)?;
        match &self.value {
            RegistryData::Dword(n) => key.set_u32(&self.name, *n)?,
            RegistryData::String(s) => key.set_string(&self.name, s)?,
            RegistryData::Qword(n) => key.set_u64(&self.name, *n)?,
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        self.hive.needs_admin(&self.path)
    }

    fn specialize(&self) -> bool {
        self.hive.specialize(&self.path)
    }
}

/// A registry value, or a whole key, that should not exist. Used to turn
/// off a policy so Windows goes back to its own default.
pub struct RegistryAbsent {
    pub hive: Hive,
    pub path: String,
    /// The value to delete, or `None` to delete the key with everything in it.
    pub name: Option<String>,
    pub effects: Vec<Effect>,
}

impl RegistryAbsent {
    pub fn value(path: &str, name: &str) -> Result<Self> {
        let (hive, path) = parse_path(path)?;
        Ok(Self {
            hive,
            path,
            name: Some(name.to_string()),
            effects: Vec::new(),
        })
    }

    pub fn key(path: &str) -> Result<Self> {
        let (hive, path) = parse_path(path)?;
        Ok(Self {
            hive,
            path,
            name: None,
            effects: Vec::new(),
        })
    }

    /// What is there now, as the plan shows it, or `None` if nothing is.
    fn current(&self) -> Option<String> {
        let key = self.hive.open(&self.path).ok()?;
        let Some(name) = &self.name else {
            return Some("present".to_string());
        };
        let text = match key.get_type(name).ok()? {
            windows_registry::Type::U32 | windows_registry::Type::U64 => {
                key.get_u64(name).ok()?.to_string()
            }
            windows_registry::Type::String | windows_registry::Type::ExpandString => {
                format!("\"{}\"", key.get_string(name).ok()?)
            }
            _ => "set".to_string(),
        };
        Some(text)
    }
}

impl Resource for RegistryAbsent {
    fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("registry {}\\{} {}", self.hive.short(), self.path, name),
            None => format!("registry {}\\{}", self.hive.short(), self.path),
        }
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        Ok(match self.current() {
            None => Status::Ok,
            Some(current) => Status::Change {
                from: Some(current),
                to: "(not set)".to_string(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let context = || format!("could not delete {}", self.label());
        match &self.name {
            Some(name) => {
                let (root, path) = self.hive.locate(&self.path)?;
                let key = root.options().write().open(&path).with_context(context)?;
                key.remove_value(name).with_context(context)?;
            }
            None => {
                let (root, path) = self.hive.locate(&self.path)?;
                let (parent, leaf) = path.rsplit_once('\\').unwrap_or(("", &path));
                let parent = root
                    .options()
                    .read()
                    .write()
                    .access(DELETE)
                    .open(parent)
                    .with_context(context)?;
                // Deletes `leaf` itself along with everything in it.
                parent.remove_tree(leaf).with_context(context)?;
            }
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        self.hive.needs_admin(&self.path)
    }

    fn specialize(&self) -> bool {
        self.hive.specialize(&self.path)
    }
}

/// Some bits of a REG_DWORD, for values that pack several options (such as
/// `DisabledComponents`). Bits outside `mask` are left as they are.
pub struct RegistryBits {
    pub hive: Hive,
    pub path: String,
    pub name: String,
    pub mask: u32,
    pub bits: u32,
    pub effects: Vec<Effect>,
    /// The number is stored as text (REG_SZ), as some older values are.
    pub text: bool,
}

impl RegistryBits {
    pub fn new(path: &str, name: &str, mask: u32, bits: u32) -> Result<Self> {
        let (hive, path) = parse_path(path)?;
        Ok(Self {
            hive,
            path,
            name: name.to_string(),
            mask,
            bits: bits & mask,
            effects: Vec::new(),
            text: false,
        })
    }

    /// Like `new`, for a number stored as text, such as
    /// `InitialKeyboardIndicators`.
    pub fn text(path: &str, name: &str, mask: u32, bits: u32) -> Result<Self> {
        Ok(Self {
            text: true,
            ..Self::new(path, name, mask, bits)?
        })
    }

    fn read(&self) -> Option<u32> {
        let key = self.hive.open(&self.path).ok()?;
        if self.text {
            return key.get_string(&self.name).ok()?.trim().parse().ok();
        }
        key.get_u32(&self.name).ok()
    }
}

impl Resource for RegistryBits {
    fn label(&self) -> String {
        format!(
            "registry {}\\{} {}",
            self.hive.short(),
            self.path,
            self.name
        )
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = self.read();
        let value = current.unwrap_or(0);
        Ok(if value & self.mask == self.bits {
            Status::Ok
        } else {
            Status::Change {
                from: current.map(|c| format!("{c:#x}")),
                to: format!("{:#x}", (value & !self.mask) | self.bits),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let key = self.hive.create(&self.path)?;
        let value = (self.read().unwrap_or(0) & !self.mask) | self.bits;
        if self.text {
            key.set_string(&self.name, value.to_string())?;
        } else {
            key.set_u32(&self.name, value)?;
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        self.hive.needs_admin(&self.path)
    }

    fn specialize(&self) -> bool {
        self.hive.specialize(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_policy_keys_need_admin() {
        let user = Hive::CurrentUser;
        assert!(user.needs_admin(r"Software\Policies\Microsoft\Windows\Explorer"));
        assert!(user.needs_admin(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer"));
        assert!(user.needs_admin(r"Software\Policies"));
        assert!(!user.needs_admin(r"Software\PoliciesAndMore"));
        assert!(!user.needs_admin(r"Software\Microsoft\Windows\CurrentVersion\Explorer"));
        assert!(Hive::LocalMachine.needs_admin(r"SOFTWARE\Microsoft"));
    }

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
        assert_eq!(
            parse_path(r"HKU\.DEFAULT\Control Panel").unwrap(),
            (Hive::Users, r".DEFAULT\Control Panel".to_string())
        );
        assert!(parse_path(r"HKCR\foo").is_err());
        assert!(parse_path("HKCU").is_err());
    }
}
