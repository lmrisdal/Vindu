//! A resource is one small thing vindu manages: a registry value, a package, ...
//!
//! Every resource can `check` whether the machine already matches the config,
//! and `apply` the change if it doesn't. Running vindu twice therefore does
//! nothing the second time.

use anyhow::Result;

use crate::packages::winget::Inventory;

/// What `check` found.
pub enum Status {
    /// Already matches the config.
    Ok,
    /// Needs a change. `from` is `None` when the thing doesn't exist yet.
    Change { from: Option<String>, to: String },
    /// Needs to be removed; `what` says how (e.g. `uninstall`).
    Remove { what: String },
}

/// A package this resource installs or uninstalls, recorded in the state
/// file so vindu can remove what it installed once it leaves the config.
pub enum Tracked {
    /// Recorded when `apply` installs it.
    Installs(String),
    /// Forgotten once it is not installed.
    Removes(String),
    /// Like `Removes`, for a package uninstalled because it left the config.
    /// `plan` suggests `vindu forget` to keep it.
    Dropped(String),
}

/// Something to do once, after all changes, so that they take effect.
#[derive(Debug, Clone)]
pub enum Effect {
    /// Push the mouse settings to the running session.
    ApplyMouse {
        speed: u32,
        threshold1: u32,
        threshold2: u32,
    },
    /// Explorer only reads some settings on start.
    RestartExplorer,
    /// WSL only reads `.wslconfig` when it starts.
    RestartWsl,
    /// Broadcast `WM_SETTINGCHANGE` with this area name (e.g.
    /// `ImmersiveColorSet`, `intl`, `Policy`, `TraySettings`) so running apps
    /// reload it.
    SettingChange(&'static str),
    /// Call `SystemParametersInfoW(action, ui_param, pv_param, SPIF_SENDCHANGE)`
    /// to push a value to the running session. `pv_param` is passed as the
    /// pointer argument itself, for actions that take the value there (such
    /// as `SPI_SETMOUSESPEED`); use `Run` for actions that need a struct.
    SystemParameter {
        action: u32,
        ui_param: u32,
        pv_param: usize,
    },
    /// Set the desktop wallpaper of the running session to this file.
    SetWallpaper(String),
    /// Tell the user something, e.g. that a change needs a sign-out.
    Note(&'static str),
    /// Run an area-specific function once. Compared by `name`, so give each
    /// function a unique one.
    Run {
        name: &'static str,
        run: fn() -> Result<()>,
    },
}

impl PartialEq for Effect {
    fn eq(&self, other: &Self) -> bool {
        use Effect::*;
        match (self, other) {
            (
                ApplyMouse {
                    speed: a,
                    threshold1: b,
                    threshold2: c,
                },
                ApplyMouse {
                    speed: x,
                    threshold1: y,
                    threshold2: z,
                },
            ) => (a, b, c) == (x, y, z),
            (RestartExplorer, RestartExplorer) => true,
            (RestartWsl, RestartWsl) => true,
            (SettingChange(a), SettingChange(b)) => a == b,
            (
                SystemParameter {
                    action: a,
                    ui_param: b,
                    pv_param: c,
                },
                SystemParameter {
                    action: x,
                    ui_param: y,
                    pv_param: z,
                },
            ) => (a, b, c) == (x, y, z),
            (SetWallpaper(a), SetWallpaper(b)) => a == b,
            (Note(a), Note(b)) => a == b,
            (Run { name: a, .. }, Run { name: b, .. }) => a == b,
            _ => false,
        }
    }
}

impl Eq for Effect {}

/// Shared, lazily loaded state that several resources need.
#[derive(Default)]
pub struct Context {
    winget: Option<Inventory>,
    appx: Option<crate::packages::appx::Inventory>,
    /// State shared by the WSL resources.
    pub wsl: crate::wsl::State,
    /// `apply --restart-wsl`: distros may be restarted during the run.
    pub restart_wsl: bool,
}

impl Context {
    /// Installed winget packages, loaded on first use.
    pub fn winget(&mut self) -> Result<&Inventory> {
        if self.winget.is_none() {
            self.winget = Some(Inventory::load()?);
        }
        Ok(self.winget.as_ref().unwrap())
    }

    /// Installed and provisioned app packages, loaded on first use.
    pub fn appx(&mut self) -> Result<&crate::packages::appx::Inventory> {
        if self.appx.is_none() {
            self.appx = Some(crate::packages::appx::Inventory::load()?);
        }
        Ok(self.appx.as_ref().unwrap())
    }

    /// Lists app packages again on next use, after some were removed.
    pub fn reset_appx(&mut self) {
        self.appx = None;
    }

    #[cfg(test)]
    pub fn set_appx(&mut self, inventory: crate::packages::appx::Inventory) {
        self.appx = Some(inventory);
    }
}

pub trait Resource {
    /// Short human-readable name, e.g. `package Git.Git`.
    fn label(&self) -> String;
    fn check(&self, ctx: &mut Context) -> Result<Status>;
    fn apply(&self, ctx: &mut Context) -> Result<()>;
    /// Effects to run after this resource changed.
    fn effects(&self) -> Vec<Effect> {
        Vec::new()
    }
    /// Whether `apply` needs administrator rights, e.g. to write to `HKLM`.
    /// Only for changes vindu makes itself; tools that ask for elevation on
    /// their own (winget installers, `wsl --install`) don't count.
    fn needs_admin(&self) -> bool {
        false
    }
    /// Whether `apply` shows a command's output in the terminal, so no
    /// spinner is drawn over it.
    fn shows_output(&self) -> bool {
        false
    }
    /// The package this resource installs or uninstalls, if any.
    fn tracked(&self) -> Option<Tracked> {
        None
    }
    /// Whether this resource can run in Windows Setup's specialize pass,
    /// before any account exists (see `media::specialize`). Per-user
    /// registry values then go to the default user, which every new account
    /// starts from.
    fn specialize(&self) -> bool {
        false
    }
}
