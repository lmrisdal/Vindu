//! `autounattend.xml`: the answer file Windows Setup reads from the root of
//! the install media, so it runs without asking anything.
//!
//! Setup goes through passes, and each setting belongs to one:
//! - `windowsPE`: Setup's own language, the disk, the edition and key, and
//!   the hardware check.
//! - `specialize`: computer name and time zone, and `vindu setup
//!   --specialize`, which applies what doesn't need an account.
//! - `oobeSystem`: the account, signing in by itself, and the commands that
//!   run at the first sign-in, which start `vindu setup`.

use std::fmt::Write as _;

use super::install::{Disk, Edition};

/// Everything the answer file needs, with defaults already filled in.
pub struct Answers {
    /// `amd64` or `arm64`.
    pub arch: &'static str,
    pub language: String,
    pub locale: String,
    pub keyboard: String,
    pub time_zone: String,
    /// `None`: Windows picks a random name.
    pub computer_name: Option<String>,
    pub disk: Disk,
    pub edition: Edition,
    /// The image in `install.wim` to install: its index, or `None` to pick
    /// it by edition name when the media isn't known (`--dry-run`).
    pub image_index: Option<u32>,
    pub product_key: String,
    pub user: String,
    pub password: String,
    pub check_hardware: bool,
    /// The command line run in the specialize pass, before any account
    /// exists.
    pub specialize: String,
    /// The command line run at the first sign-in.
    pub first_logon: String,
}

/// How many times Windows signs in by itself. `vindu setup` turns automatic
/// sign-in off when it is done, long before this runs out.
const LOGON_COUNT: u32 = 99;

pub fn write(a: &Answers) -> String {
    let arch = a.arch;
    let component = |name: &str| {
        format!(
            r#"<component name="{name}" processorArchitecture="{arch}" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">"#
        )
    };
    let mut x = String::new();
    x.push_str(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Written by vindu media. Windows Setup reads it from the root of the install media. -->
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
"#,
    );

    // windowsPE
    x.push_str("  <settings pass=\"windowsPE\">\n");
    let _ = write!(
        x,
        "    {}
      <SetupUILanguage><UILanguage>{lang}</UILanguage></SetupUILanguage>
      <InputLocale>{kb}</InputLocale>
      <SystemLocale>{locale}</SystemLocale>
      <UILanguage>{lang}</UILanguage>
      <UserLocale>{locale}</UserLocale>
    </component>
",
        component("Microsoft-Windows-International-Core-WinPE"),
        lang = esc(&a.language),
        kb = esc(&a.keyboard),
        locale = esc(&a.locale),
    );
    let _ = writeln!(x, "    {}", component("Microsoft-Windows-Setup"));
    if !a.check_hardware {
        x.push_str("      <RunSynchronous>\n");
        for (order, check) in [
            "BypassTPMCheck",
            "BypassSecureBootCheck",
            "BypassRAMCheck",
            "BypassCPUCheck",
            "BypassStorageCheck",
        ]
        .iter()
        .enumerate()
        {
            let _ = write!(
                x,
                r#"        <RunSynchronousCommand wcm:action="add">
          <Order>{}</Order>
          <Path>reg.exe add "HKLM\SYSTEM\Setup\LabConfig" /v {check} /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
"#,
                order + 1
            );
        }
        x.push_str("      </RunSynchronous>\n");
    }
    if a.disk == Disk::Wipe {
        // EFI system, MSR, then Windows on the rest. UEFI only.
        x.push_str(
            r#"      <DiskConfiguration>
        <Disk wcm:action="add">
          <DiskID>0</DiskID>
          <WillWipeDisk>true</WillWipeDisk>
          <CreatePartitions>
            <CreatePartition wcm:action="add"><Order>1</Order><Type>EFI</Type><Size>300</Size></CreatePartition>
            <CreatePartition wcm:action="add"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>
            <CreatePartition wcm:action="add"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>
          </CreatePartitions>
          <ModifyPartitions>
            <ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format><Label>System</Label></ModifyPartition>
            <ModifyPartition wcm:action="add"><Order>2</Order><PartitionID>2</PartitionID></ModifyPartition>
            <ModifyPartition wcm:action="add"><Order>3</Order><PartitionID>3</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter></ModifyPartition>
          </ModifyPartitions>
        </Disk>
      </DiskConfiguration>
"#,
        );
    }
    let (key, value) = match a.image_index {
        Some(index) => ("/IMAGE/INDEX", index.to_string()),
        None => ("/IMAGE/NAME", image_name(a.edition).to_string()),
    };
    let _ = writeln!(
        x,
        "      <ImageInstall>
        <OSImage>
          <InstallFrom>
            <MetaData wcm:action=\"add\"><Key>{key}</Key><Value>{}</Value></MetaData>
          </InstallFrom>",
        esc(&value)
    );
    if a.disk == Disk::Wipe {
        x.push_str(
            "          <InstallTo><DiskID>0</DiskID><PartitionID>3</PartitionID></InstallTo>\n",
        );
    }
    let _ = write!(
        x,
        "        </OSImage>
      </ImageInstall>
      <UserData>
        <ProductKey><Key>{}</Key><WillShowUI>OnError</WillShowUI></ProductKey>
        <AcceptEula>true</AcceptEula>
      </UserData>
    </component>
  </settings>
",
        esc(&a.product_key)
    );

    // specialize
    let _ = write!(
        x,
        "  <settings pass=\"specialize\">
    {}
      <ComputerName>{}</ComputerName>
      <TimeZone>{}</TimeZone>
    </component>
    {}
      <RunSynchronous>
        <RunSynchronousCommand wcm:action=\"add\">
          <Order>1</Order>
          <Path>reg.exe add \"HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\OOBE\" /v BypassNRO /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
        <RunSynchronousCommand wcm:action=\"add\">
          <Order>2</Order>
          <Path>{}</Path>
          <Description>Apply what vindu can before any account exists</Description>
        </RunSynchronousCommand>
      </RunSynchronous>
    </component>
  </settings>
",
        component("Microsoft-Windows-Shell-Setup"),
        esc(a.computer_name.as_deref().unwrap_or("*")),
        esc(&a.time_zone),
        component("Microsoft-Windows-Deployment"),
        esc(&a.specialize),
    );

    // oobeSystem
    let password = hide_password(&a.password);
    let _ = write!(
        x,
        "  <settings pass=\"oobeSystem\">
    {intl}
      <InputLocale>{kb}</InputLocale>
      <SystemLocale>{locale}</SystemLocale>
      <UILanguage>{lang}</UILanguage>
      <UserLocale>{locale}</UserLocale>
    </component>
    {shell}
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideLocalAccountScreen>true</HideLocalAccountScreen>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action=\"add\">
            <Name>{user}</Name>
            <DisplayName>{user}</DisplayName>
            <Group>Administrators</Group>
            <Password><Value>{password}</Value><PlainText>false</PlainText></Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
      <AutoLogon>
        <Enabled>true</Enabled>
        <Username>{user}</Username>
        <Password><Value>{password}</Value><PlainText>false</PlainText></Password>
        <LogonCount>{LOGON_COUNT}</LogonCount>
      </AutoLogon>
      <FirstLogonCommands>
        <SynchronousCommand wcm:action=\"add\">
          <Order>1</Order>
          <CommandLine>{first}</CommandLine>
          <Description>Start vindu setup</Description>
        </SynchronousCommand>
      </FirstLogonCommands>
    </component>
  </settings>
</unattend>
",
        intl = component("Microsoft-Windows-International-Core"),
        shell = component("Microsoft-Windows-Shell-Setup"),
        kb = esc(&a.keyboard),
        locale = esc(&a.locale),
        lang = esc(&a.language),
        user = esc(&a.user),
        first = esc(&a.first_logon),
    );
    x
}

/// The image name on English media, for when the index isn't known.
fn image_name(edition: Edition) -> &'static str {
    match edition {
        Edition::Home => "Windows 11 Home",
        Edition::Pro => "Windows 11 Pro",
        Edition::ProWorkstations => "Windows 11 Pro for Workstations",
        Edition::Education => "Windows 11 Education",
        Edition::ProEducation => "Windows 11 Pro Education",
        Edition::Enterprise => "Windows 11 Enterprise",
    }
}

/// A password as answer files store it when `PlainText` is false: the
/// password followed by `Password`, in UTF-16LE, in base64. This only keeps
/// it from being read at a glance.
fn hide_password(password: &str) -> String {
    let bytes: Vec<u8> = format!("{password}Password")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    base64(&bytes)
}

pub fn base64(data: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(CHARS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Escapes text for XML content.
pub fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers() -> Answers {
        Answers {
            arch: "amd64",
            language: "en-US".into(),
            locale: "nb-NO".into(),
            keyboard: "0414:00000414".into(),
            time_zone: "W. Europe Standard Time".into(),
            computer_name: Some("my-desktop".into()),
            disk: Disk::Wipe,
            edition: Edition::Pro,
            image_index: Some(6),
            product_key: Edition::Pro.generic_key().into(),
            user: "alex".into(),
            password: "secret".into(),
            check_hardware: false,
            specialize: r"C:\vindu\vindu.exe setup --specialize".into(),
            first_logon: r"C:\vindu\vindu.exe setup --install".into(),
        }
    }

    #[test]
    fn encodes_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn hides_passwords_like_windows_does() {
        // "Password" alone, as an empty password is stored.
        assert_eq!(hide_password(""), "UABhAHMAcwB3AG8AcgBkAA==");
    }

    #[test]
    fn writes_an_answer_file() {
        let xml = write(&answers());
        assert!(xml.contains("<WillWipeDisk>true</WillWipeDisk>"));
        assert!(xml.contains("<Key>/IMAGE/INDEX</Key><Value>6</Value>"));
        assert!(xml.contains("BypassTPMCheck"));
        assert!(xml.contains("<ComputerName>my-desktop</ComputerName>"));
        assert!(xml.contains("<Name>alex</Name>"));
        assert!(!xml.contains("secret"));
        assert!(xml.contains(r"<CommandLine>C:\vindu\vindu.exe setup --install</CommandLine>"));
        assert!(xml.contains(r"<Path>C:\vindu\vindu.exe setup --specialize</Path>"));
        // Every opened element is closed.
        assert_eq!(xml.matches("<component ").count(), 6);
        assert_eq!(xml.matches("</component>").count(), 6);
        assert_eq!(xml.matches("<settings ").count(), 3);
    }

    #[test]
    fn leaves_the_disk_to_setup_when_asked() {
        let xml = write(&Answers {
            disk: Disk::Choose,
            check_hardware: true,
            image_index: None,
            computer_name: None,
            ..answers()
        });
        assert!(!xml.contains("DiskConfiguration"));
        assert!(!xml.contains("InstallTo"));
        assert!(!xml.contains("LabConfig"));
        assert!(xml.contains("<Value>Windows 11 Pro</Value>"));
        assert!(xml.contains("<ComputerName>*</ComputerName>"));
    }
}
