//! The `install` section: how Windows Setup installs Windows from media
//! made with `vindu media`. `plan` and `apply` ignore it.

use schemars::JsonSchema;
use serde::Deserialize;

/// Installing Windows from media made with `vindu media`: the answer file
/// that lets Windows Setup run without questions. `plan` and `apply` ignore
/// this section.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Install {
    /// The account Setup creates. It is an administrator, and vindu signs
    /// in to it by itself until setup is finished.
    pub user: User,
    /// Which disk Windows goes on. Default: `choose`.
    pub disk: Option<Disk>,
    /// The Windows edition to install. Default: `pro`.
    pub edition: Option<Edition>,
    /// Display language, as a language tag. It must be on the install
    /// media. Default: the media's language.
    #[schemars(example = "en-US")]
    pub language: Option<String>,
    /// Regional format (dates, numbers, currency), as a language tag.
    /// Default: that of the PC making the media.
    #[schemars(example = "nb-NO")]
    pub locale: Option<String>,
    /// Keyboard layout: a language tag for that language's usual layout, or
    /// `<language id>:<layout id>` such as `0409:00020409` for US
    /// International. Default: that of the PC making the media.
    #[schemars(example = "nb-NO")]
    pub keyboard: Option<String>,
    /// Time zone, by its Windows name (as `tzutil /l` lists it). Default:
    /// that of the PC making the media.
    #[schemars(example = "W. Europe Standard Time")]
    pub time_zone: Option<String>,
    /// Whether Setup checks that the PC meets the Windows 11 requirements
    /// (TPM 2.0, Secure Boot, a supported processor, 4 GB of memory).
    /// `false` installs on PCs that don't. Default: `true`.
    pub check_hardware: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct User {
    /// The account name.
    #[schemars(example = &"alex")]
    pub name: String,
    /// The password. Leave it out and `vindu media` asks for it, so it
    /// isn't in the config file; `""` makes an account without a password.
    /// It is stored in the answer file on the media, which is not
    /// encryption: wipe the media once Windows is installed.
    pub password: Option<String>,
}

/// Which disk Windows is installed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Disk {
    /// Setup asks, on its disk page.
    Choose,
    /// Erase the first disk (disk 0) completely and install Windows on it,
    /// without asking. Everything on that disk is lost.
    Wipe,
}

/// A Windows edition. The media must have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Edition {
    Home,
    Pro,
    ProWorkstations,
    Education,
    ProEducation,
    Enterprise,
}

impl Edition {
    /// The edition ID Windows uses (`EDITIONID` in the image).
    pub fn id(self) -> &'static str {
        match self {
            Edition::Home => "Core",
            Edition::Pro => "Professional",
            Edition::ProWorkstations => "ProfessionalWorkstation",
            Edition::Education => "Education",
            Edition::ProEducation => "ProfessionalEducation",
            Edition::Enterprise => "Enterprise",
        }
    }

    /// Microsoft's generic key for the edition: it installs, but doesn't
    /// activate.
    pub fn generic_key(self) -> &'static str {
        match self {
            Edition::Home => "YTMG3-N6DKC-DKB77-7M9GH-8HVX7",
            Edition::Pro => "VK7JG-NPHTM-C97JM-9MPGT-3V66T",
            Edition::ProWorkstations => "DXG7C-N36C4-C4HTG-X4T3X-2YV77",
            Edition::Education => "YNMGQ-8RYV3-4PGQ3-C8XTP-7CFBY",
            Edition::ProEducation => "8PTT6-RNW4C-6V7J2-C2D3X-MHBPB",
            Edition::Enterprise => "XGVPP-NMH47-7TTHJ-W3FW7-8HV2C",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Edition::Home => "home",
            Edition::Pro => "pro",
            Edition::ProWorkstations => "proWorkstations",
            Edition::Education => "education",
            Edition::ProEducation => "proEducation",
            Edition::Enterprise => "enterprise",
        }
    }
}

impl Install {
    /// Checks what can be checked without the media.
    pub fn validate(&self) -> anyhow::Result<()> {
        use anyhow::bail;
        let user = &self.user.name;
        if user.is_empty()
            || user.len() > 20
            || user
                .chars()
                .any(|c| "\"/\\[]:;|=,+*?<>@".contains(c) || c.is_control())
            || user.ends_with('.')
        {
            bail!(
                "install.user.name `{user}`: use at most 20 characters, without \" / \\ [ ] : ; | = , + * ? < > @"
            );
        }
        if [
            "administrator",
            "guest",
            "defaultaccount",
            "wdagutilityaccount",
        ]
        .contains(&user.to_lowercase().as_str())
        {
            bail!("install.user.name `{user}` is an account Windows already has");
        }
        Ok(())
    }
}

/// Checks the shape of a product key: `XXXXX-XXXXX-XXXXX-XXXXX-XXXXX`.
pub fn check_product_key(key: &str) -> anyhow::Result<()> {
    let parts: Vec<&str> = key.split('-').collect();
    if parts.len() != 5
        || parts
            .iter()
            .any(|p| p.len() != 5 || !p.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        anyhow::bail!(
            "--product-key: expected five groups of five characters, XXXXX-XXXXX-XXXXX-XXXXX-XXXXX"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> anyhow::Result<Install> {
        let install: Install = serde_norway::from_str(text)?;
        install.validate()?;
        Ok(install)
    }

    #[test]
    fn parses_an_install_section() {
        let install = parse("user: {name: alex}\ndisk: wipe\nedition: proWorkstations\n").unwrap();
        assert_eq!(install.user.name, "alex");
        assert_eq!(install.user.password, None);
        assert_eq!(install.disk, Some(Disk::Wipe));
        assert_eq!(install.edition.unwrap().id(), "ProfessionalWorkstation");
    }

    #[test]
    fn rejects_bad_names_and_keys() {
        assert!(parse("user: {name: 'a/b'}\n").is_err());
        assert!(parse("user: {name: Administrator}\n").is_err());
        assert!(check_product_key("ABCDE-12345").is_err());
        assert!(check_product_key("VK7JG-NPHTM-C97JM-9MPGT-3V66T").is_ok());
        assert!(parse("user: {name: alex}\nbogus: 1\n").is_err());
    }
}
