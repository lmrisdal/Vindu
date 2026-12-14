//! `scheduledTasks`: tasks in Task Scheduler that run a program as the
//! current user, at sign-in or daily, through the Task Scheduler COM API.
//!
//! `check` reads the registered task's XML and compares what the config
//! sets (command, arguments, folder, trigger, delay, privileges); other
//! settings of an existing task are left out of the comparison. `apply`
//! registers the whole task again from the config.

use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_LOGON_SERVICE_ACCOUNT, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HRESULT};

use crate::com::Com;
use crate::media::unattend::esc;
use crate::resource::{Context, Resource, Status};

/// A task in Task Scheduler. It runs as you, only while you are signed in,
/// on battery too, and is never stopped for running long.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Task {
    /// `true` creates the task, or changes it to match; `false` deletes it.
    pub enable: bool,
    /// The program to run, e.g. `%APPDATA%\AltSnap\AltSnap.exe`.
    /// Environment variables are expanded when the task runs. Needed when
    /// `enable` is `true`.
    pub command: Option<String>,
    /// Arguments for the program.
    pub arguments: Option<String>,
    /// "Start in": the folder the program starts in.
    pub working_directory: Option<String>,
    /// When the task runs. Needed when `enable` is `true`.
    pub trigger: Option<Trigger>,
    /// For `trigger: daily`: the time to run, as `HH:MM` (24-hour). Runs as
    /// soon as possible after a missed start.
    #[schemars(regex(pattern = r"^([01][0-9]|2[0-3]):[0-5][0-9]$"))]
    pub time: Option<String>,
    /// For `trigger: logon`: seconds to wait after signing in. Default: 0.
    pub delay_seconds: Option<u32>,
    /// "Run with highest privileges": the program runs as administrator,
    /// without a UAC prompt. Needs admin to set. Default: `false`.
    pub run_with_highest_privileges: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Trigger {
    /// "At log on": when you sign in.
    Logon,
    /// "Daily": every day at `time`.
    Daily,
}

/// One resource per task.
pub fn resources(tasks: &BTreeMap<String, Task>, out: &mut Vec<Box<dyn Resource>>) -> Result<()> {
    for (name, task) in tasks {
        let path = TaskPath::parse(name).with_context(|| format!("scheduledTasks.{name}"))?;
        let want = if task.enable {
            Some(Shape::from_config(task).with_context(|| format!("scheduledTasks.{name}"))?)
        } else {
            None
        };
        out.push(Box::new(ScheduledTask {
            name: name.clone(),
            path,
            want,
        }));
    }
    Ok(())
}

/// A task's folder and name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskPath {
    /// `\` or e.g. `\vindu`.
    folder: String,
    name: String,
}

impl TaskPath {
    /// `AltSnap`, `\AltSnap` or `\Folder\AltSnap`.
    fn parse(text: &str) -> Result<Self> {
        let trimmed = text.trim_start_matches('\\');
        let (folder, name) = match trimmed.rsplit_once('\\') {
            Some((folder, name)) => (format!("\\{folder}"), name),
            None => ("\\".to_string(), trimmed),
        };
        if name.is_empty() || (folder != "\\" && folder[1..].split('\\').any(str::is_empty)) {
            bail!("{text}: expected a task name, or \\Folder\\Name");
        }
        Ok(TaskPath {
            folder,
            name: name.to_string(),
        })
    }
}

/// What the config sets in a task, compared between the config and the
/// registered task.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    command: String,
    arguments: String,
    working_directory: String,
    /// `logon`, `daily HH:MM`, or how a task vindu didn't make is triggered.
    trigger: String,
    delay: u32,
    highest: bool,
}

impl Shape {
    fn from_config(task: &Task) -> Result<Self> {
        let Some(command) = task.command.clone().filter(|c| !c.is_empty()) else {
            bail!("needs command");
        };
        let trigger = match (task.trigger, &task.time) {
            (None, _) => bail!("needs trigger: logon or daily"),
            (Some(Trigger::Logon), None) => "logon".to_string(),
            (Some(Trigger::Logon), Some(_)) => bail!("time is only for trigger: daily"),
            (Some(Trigger::Daily), Some(time)) if valid_time(time) => format!("daily {time}"),
            (Some(Trigger::Daily), Some(time)) => bail!("time: {time}: expected HH:MM, e.g. 09:00"),
            (Some(Trigger::Daily), None) => bail!("trigger: daily needs time, e.g. 09:00"),
        };
        if task.delay_seconds.is_some() && task.trigger != Some(Trigger::Logon) {
            bail!("delaySeconds is only for trigger: logon");
        }
        Ok(Shape {
            command,
            arguments: task.arguments.clone().unwrap_or_default(),
            working_directory: task.working_directory.clone().unwrap_or_default(),
            trigger,
            delay: task.delay_seconds.unwrap_or(0),
            highest: task.run_with_highest_privileges.unwrap_or(false),
        })
    }

    /// The shape of a registered task, from its XML.
    fn from_xml(xml: &str) -> Self {
        let actions = section(xml, "Actions").unwrap_or_default();
        let triggers = section(xml, "Triggers").unwrap_or_default();
        let mut command = element(actions, "Command").unwrap_or_default();
        if actions.matches("<Exec>").count() + actions.matches("<Exec ").count() > 1
            || actions.contains("<ComHandler")
            || actions.contains("<SendEmail")
            || actions.contains("<ShowMessage")
        {
            command = format!("{command} (and other actions)");
        }
        let kinds = trigger_kinds(triggers);
        let trigger = match kinds.as_slice() {
            ["LogonTrigger"] => "logon".to_string(),
            ["CalendarTrigger"]
                if element(triggers, "DaysInterval").as_deref() == Some("1")
                    && !triggers.contains("<ScheduleByWeek")
                    && !triggers.contains("<ScheduleByMonth") =>
            {
                let start = element(triggers, "StartBoundary").unwrap_or_default();
                match start.get(11..16) {
                    Some(time) => format!("daily {time}"),
                    None => "a calendar schedule".to_string(),
                }
            }
            [] => "no trigger".to_string(),
            kinds => kinds.join(", "),
        };
        let delay = element(triggers, "Delay")
            .and_then(|d| seconds(&d))
            .unwrap_or(0);
        Shape {
            command,
            arguments: element(actions, "Arguments").unwrap_or_default(),
            working_directory: element(actions, "WorkingDirectory").unwrap_or_default(),
            trigger,
            delay,
            highest: element(xml, "RunLevel").as_deref() == Some("HighestAvailable"),
        }
    }

    /// The task definition to register, for `user`.
    fn xml(&self, user: &str) -> String {
        let user = esc(user);
        let trigger = match self.trigger.strip_prefix("daily ") {
            Some(time) => format!(
                "    <CalendarTrigger>\n      <StartBoundary>2000-01-01T{time}:00</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>\n    </CalendarTrigger>\n"
            ),
            None => {
                let delay = if self.delay > 0 {
                    format!("      <Delay>PT{}S</Delay>\n", self.delay)
                } else {
                    String::new()
                };
                format!(
                    "    <LogonTrigger>\n      <Enabled>true</Enabled>\n      <UserId>{user}</UserId>\n{delay}    </LogonTrigger>\n"
                )
            }
        };
        let level = if self.highest {
            "HighestAvailable"
        } else {
            "LeastPrivilege"
        };
        let mut exec = format!("      <Command>{}</Command>\n", esc(&self.command));
        if !self.arguments.is_empty() {
            exec.push_str(&format!(
                "      <Arguments>{}</Arguments>\n",
                esc(&self.arguments)
            ));
        }
        if !self.working_directory.is_empty() {
            exec.push_str(&format!(
                "      <WorkingDirectory>{}</WorkingDirectory>\n",
                esc(&self.working_directory)
            ));
        }
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>vindu</Author>
  </RegistrationInfo>
  <Triggers>
{trigger}  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
{exec}    </Exec>
  </Actions>
</Task>
"#
        )
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.command)?;
        if !self.arguments.is_empty() {
            write!(f, " {}", self.arguments)?;
        }
        if !self.working_directory.is_empty() {
            write!(f, " in {}", self.working_directory)?;
        }
        write!(f, ", {}", self.trigger)?;
        if self.delay > 0 {
            write!(f, " after {}s", self.delay)?;
        }
        if self.highest {
            f.write_str(", highest privileges")?;
        }
        Ok(())
    }
}

fn valid_time(time: &str) -> bool {
    let Some((h, m)) = time.split_once(':') else {
        return false;
    };
    h.len() == 2
        && m.len() == 2
        && h.parse::<u32>().is_ok_and(|h| h < 24)
        && m.parse::<u32>().is_ok_and(|m| m < 60)
}

/// The text between `<name ...>` and `</name>`, the first one.
fn section<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    let start = loop {
        let at = from + xml[from..].find(&open)?;
        let rest = &xml[at + open.len()..];
        if rest.starts_with('>') || rest.starts_with(char::is_whitespace) {
            break at + open.len() + rest.find('>')? + 1;
        }
        from = at + open.len();
    };
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    Some(&xml[start..end])
}

/// The text of the first `<name>` element, unescaped and trimmed.
fn element(xml: &str, name: &str) -> Option<String> {
    let text = section(xml, name)?;
    Some(
        text.trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// The element names of the triggers, e.g. `LogonTrigger`.
fn trigger_kinds(triggers: &str) -> Vec<&str> {
    let mut kinds = Vec::new();
    let mut rest = triggers;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let end = rest
            .find(|c: char| c == '>' || c == '/' || c.is_whitespace())
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if name.ends_with("Trigger") {
            kinds.push(name);
        }
    }
    kinds
}

/// Seconds in an XML duration such as `PT10S`, `PT1M30S` or `P1D`.
fn seconds(duration: &str) -> Option<u32> {
    let rest = duration.strip_prefix('P')?;
    let mut total = 0u32;
    let mut number = String::new();
    let mut in_time = false;
    for c in rest.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => number.push(c),
            unit => {
                let n: u32 = number.parse().ok()?;
                number.clear();
                total += n * match (unit, in_time) {
                    ('D', false) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    number.is_empty().then_some(total)
}

/// Task Scheduler, connected on this PC as the current user.
pub fn service() -> Result<ITaskService> {
    // SAFETY: COM calls with live arguments; empty VARIANTs mean this PC
    // and the current user.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_ALL)
            .context("could not start Task Scheduler")?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service)
    }
}

/// Whether an error means the task or folder doesn't exist.
fn not_found(err: &windows::core::Error) -> bool {
    const FILE_NOT_FOUND: HRESULT = HRESULT(0x8007_0002_u32 as i32);
    const PATH_NOT_FOUND: HRESULT = HRESULT(0x8007_0003_u32 as i32);
    matches!(err.code(), FILE_NOT_FOUND | PATH_NOT_FOUND)
}

/// Whether an error is Task Scheduler refusing access to a task.
fn access_denied(err: &anyhow::Error) -> bool {
    const ACCESS_DENIED: HRESULT = HRESULT(0x8007_0005_u32 as i32);
    err.chain().any(|e| {
        e.downcast_ref::<windows::core::Error>()
            .is_some_and(|e| e.code() == ACCESS_DENIED)
    })
}

/// The current user as `DOMAIN\name`.
fn current_user() -> Result<String> {
    Ok(format!(
        r"{}\{}",
        std::env::var("USERDOMAIN").unwrap_or_else(|_| ".".into()),
        std::env::var("USERNAME").context("USERNAME is not set")?
    ))
}

struct ScheduledTask {
    /// As written in the config.
    name: String,
    path: TaskPath,
    /// `None` to delete the task.
    want: Option<Shape>,
}

impl ScheduledTask {
    fn folder(&self, service: &ITaskService) -> Result<Option<ITaskFolder>> {
        // SAFETY: COM call with a live argument.
        match unsafe { service.GetFolder(&BSTR::from(self.path.folder.as_str())) } {
            Ok(folder) => Ok(Some(folder)),
            Err(err) if not_found(&err) => Ok(None),
            Err(err) => Err(err).with_context(|| format!("could not open {}", self.path.folder)),
        }
    }

    /// The registered task's XML, or `None` if there is no such task.
    fn current(&self) -> Result<Option<String>> {
        let _com = Com::init()?;
        let service = service()?;
        let Some(folder) = self.folder(&service)? else {
            return Ok(None);
        };
        // SAFETY: COM calls with live arguments.
        unsafe {
            match folder.GetTask(&BSTR::from(self.path.name.as_str())) {
                Ok(task) => Ok(Some(String::from_utf16_lossy(&task.Xml()?))),
                Err(err) if not_found(&err) => Ok(None),
                Err(err) => Err(err).context("could not read the task"),
            }
        }
    }
}

impl Resource for ScheduledTask {
    fn label(&self) -> String {
        format!("scheduled task {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = self.current()?.map(|xml| Shape::from_xml(&xml));
        Ok(match (current, &self.want) {
            (Some(current), Some(want)) if current == *want => Status::Ok,
            (current, Some(want)) => Status::Change {
                from: current.map(|c| c.to_string()),
                to: want.to_string(),
            },
            (Some(_), None) => Status::Remove {
                what: "delete".into(),
            },
            (None, None) => Status::Ok,
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let _com = Com::init()?;
        let service = service()?;
        let Some(want) = &self.want else {
            if let Some(folder) = self.folder(&service)? {
                // SAFETY: COM call with a live argument.
                match unsafe { folder.DeleteTask(&BSTR::from(self.path.name.as_str()), 0) } {
                    Ok(()) => {}
                    Err(err) if not_found(&err) => {}
                    Err(err) => return Err(err).context("could not delete the task"),
                }
            }
            return Ok(());
        };
        let xml = want.xml(&current_user()?);
        // SAFETY: COM calls with live arguments.
        unsafe {
            let folder = match self.folder(&service)? {
                Some(folder) => folder,
                None => service
                    .GetFolder(&BSTR::from("\\"))?
                    .CreateFolder(&BSTR::from(self.path.folder.as_str()), &VARIANT::default())
                    .with_context(|| format!("could not create {}", self.path.folder))?,
            };
            folder
                .RegisterTask(
                    &BSTR::from(self.path.name.as_str()),
                    &BSTR::from(xml),
                    TASK_CREATE_OR_UPDATE.0,
                    &VARIANT::default(),
                    &VARIANT::default(),
                    TASK_LOGON_INTERACTIVE_TOKEN,
                    &VARIANT::default(),
                )
                .context("could not register the task")?;
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        self.want.as_ref().is_some_and(|w| w.highest)
    }
}

/// A task vindu makes for a tweak: runs a program as SYSTEM each time
/// Windows starts, to redo a change Windows undoes at startup. Kept in the
/// `\vindu` folder. Compared by command, arguments, trigger and account.
pub struct StartupTask {
    pub name: &'static str,
    pub description: &'static str,
    pub command: String,
    pub arguments: String,
    /// `false` deletes the task.
    pub enable: bool,
    pub effects: Vec<crate::resource::Effect>,
}

impl StartupTask {
    const FOLDER: &'static str = r"\vindu";

    fn task(&self) -> ScheduledTask {
        ScheduledTask {
            name: self.name.to_string(),
            path: TaskPath {
                folder: Self::FOLDER.to_string(),
                name: self.name.to_string(),
            },
            want: None,
        }
    }

    /// Who may do what with the task: administrators and SYSTEM anything,
    /// signed-in users read it, so `plan` can check it without admin.
    const SECURITY: &'static str = "D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;FRFX;;;AU)";

    fn matches(&self, xml: &str) -> bool {
        let actions = section(xml, "Actions").unwrap_or_default();
        let triggers = section(xml, "Triggers").unwrap_or_default();
        element(actions, "Command").as_deref() == Some(self.command.as_str())
            && element(actions, "Arguments").unwrap_or_default() == self.arguments
            && trigger_kinds(triggers) == ["BootTrigger"]
            && element(xml, "UserId").as_deref() == Some("S-1-5-18")
            && element(xml, "SecurityDescriptor").as_deref() == Some(Self::SECURITY)
    }

    fn xml(&self) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>vindu</Author>
    <Description>{}</Description>
    <SecurityDescriptor>{}</SecurityDescriptor>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger>
      <Enabled>true</Enabled>
    </BootTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT5M</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{}</Command>
      <Arguments>{}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
            esc(self.description),
            Self::SECURITY,
            esc(&self.command),
            esc(&self.arguments)
        )
    }
}

impl Resource for StartupTask {
    fn label(&self) -> String {
        format!(r"scheduled task {}\{}", Self::FOLDER, self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = match self.task().current() {
            Ok(current) => current,
            // A SYSTEM task vindu registered before it was made readable:
            // it exists, but only an administrator can read it.
            Err(err) if access_denied(&err) => Some(String::new()),
            Err(err) => return Err(err),
        };
        Ok(match (current, self.enable) {
            (Some(xml), true) if self.matches(&xml) => Status::Ok,
            (current, true) => Status::Change {
                from: current.map(|xml| {
                    if xml.is_empty() {
                        "a task only administrators can read".into()
                    } else {
                        "a different task".into()
                    }
                }),
                to: "runs at startup as SYSTEM".into(),
            },
            (Some(_), false) => Status::Remove {
                what: "delete".into(),
            },
            (None, false) => Status::Ok,
        })
    }

    fn apply(&self, ctx: &mut Context) -> Result<()> {
        if !self.enable {
            return self.task().apply(ctx);
        }
        let _com = Com::init()?;
        let service = service()?;
        // SAFETY: COM calls with live arguments.
        unsafe {
            let folder = match self.task().folder(&service)? {
                Some(folder) => folder,
                None => service
                    .GetFolder(&BSTR::from("\\"))?
                    .CreateFolder(&BSTR::from(Self::FOLDER), &VARIANT::default())
                    .with_context(|| format!("could not create {}", Self::FOLDER))?,
            };
            folder
                .RegisterTask(
                    &BSTR::from(self.name),
                    &BSTR::from(self.xml()),
                    TASK_CREATE_OR_UPDATE.0,
                    &VARIANT::default(),
                    &VARIANT::default(),
                    TASK_LOGON_SERVICE_ACCOUNT,
                    &VARIANT::default(),
                )
                .context("could not register the task")?;
        }
        Ok(())
    }

    fn effects(&self) -> Vec<crate::resource::Effect> {
        self.effects.clone()
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(yaml: &str) -> Task {
        serde_norway::from_str(yaml).unwrap()
    }

    #[test]
    fn parses_paths() {
        let p = TaskPath::parse("AltSnap").unwrap();
        assert_eq!((p.folder.as_str(), p.name.as_str()), ("\\", "AltSnap"));
        let p = TaskPath::parse("\\Tools\\Sub\\AltSnap").unwrap();
        assert_eq!(
            (p.folder.as_str(), p.name.as_str()),
            ("\\Tools\\Sub", "AltSnap")
        );
        assert!(TaskPath::parse("\\Tools\\").is_err());
        assert!(TaskPath::parse("Tools\\\\x").is_err());
    }

    #[test]
    fn checks_config() {
        let ok = |y: &str| Shape::from_config(&task(y));
        assert!(ok("enable: true\ncommand: a.exe\ntrigger: logon\ndelaySeconds: 5").is_ok());
        assert!(ok("enable: true\ncommand: a.exe\ntrigger: daily\ntime: '09:30'").is_ok());
        assert!(ok("enable: true\ncommand: a.exe\ntrigger: daily").is_err());
        assert!(ok("enable: true\ncommand: a.exe\ntrigger: daily\ntime: '9:30'").is_err());
        assert!(
            ok("enable: true\ncommand: a.exe\ntrigger: daily\ntime: '09:30'\ndelaySeconds: 5")
                .is_err()
        );
        assert!(ok("enable: true\ntrigger: logon").is_err());
        assert!(ok("enable: true\ncommand: a.exe").is_err());
    }

    #[test]
    fn reads_back_what_it_writes() {
        for yaml in [
            "enable: true\ncommand: '%APPDATA%\\AltSnap\\AltSnap.exe'\ntrigger: logon\ndelaySeconds: 10\nrunWithHighestPrivileges: true",
            "enable: true\ncommand: a.exe\narguments: -x \"y & z\"\nworkingDirectory: C:\\t\ntrigger: daily\ntime: '23:05'",
        ] {
            let shape = Shape::from_config(&task(yaml)).unwrap();
            assert_eq!(Shape::from_xml(&shape.xml(r"PC\me")), shape);
        }
    }

    #[test]
    fn reads_an_exported_task() {
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <Delay>PT10S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <GroupId>S-1-5-32-545</GroupId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Actions Context="Author">
    <Exec>
      <Command>%APPDATA%\AltSnap\AltSnap.exe</Command>
    </Exec>
  </Actions>
</Task>"#;
        let want = Shape::from_config(&task(
            "enable: true\ncommand: '%APPDATA%\\AltSnap\\AltSnap.exe'\ntrigger: logon\ndelaySeconds: 10\nrunWithHighestPrivileges: true",
        ))
        .unwrap();
        assert_eq!(Shape::from_xml(xml), want);
    }

    #[test]
    fn parses_durations() {
        assert_eq!(seconds("PT10S"), Some(10));
        assert_eq!(seconds("PT1M30S"), Some(90));
        assert_eq!(seconds("P1DT1H"), Some(90_000));
        assert_eq!(seconds("PT"), Some(0));
        assert_eq!(seconds("10S"), None);
    }
}
