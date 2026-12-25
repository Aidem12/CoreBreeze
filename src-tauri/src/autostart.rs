//! Start with Windows.
//!
//! The app needs administrator rights, and Windows does not start elevated
//! apps from the Run key or the Startup folder. A scheduled task that runs
//! "with highest privileges" at logon does, without a UAC prompt.

use std::path::Path;
use std::process::{Command, Output};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const TASK_NAME: &str = "CoreBreeze";
/// The task of this app when it was called fanControl.
const OLD_TASK_NAME: &str = "fanControl";
/// Passed by the task so the app starts hidden in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks(args: &[&str]) -> std::io::Result<Output> {
    let mut command = Command::new("schtasks.exe");
    command.args(args);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.output()
}

fn error_text(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if text.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        text
    }
}

fn exists(task: &str) -> bool {
    schtasks(&["/Query", "/TN", task])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn delete(task: &str) -> Result<(), String> {
    if !exists(task) {
        return Ok(());
    }
    let output = schtasks(&["/Delete", "/TN", task, "/F"]).map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(error_text(&output))
    }
}

pub fn is_enabled() -> bool {
    exists(TASK_NAME)
}

/// If fanControl started with Windows, `exe` does from now on instead of it.
/// True if it changed anything.
pub fn take_over(exe: &Path) -> Result<bool, String> {
    if !exists(OLD_TASK_NAME) {
        return Ok(false);
    }
    enable(exe)?;
    delete(OLD_TASK_NAME)?;
    Ok(true)
}

pub fn enable(exe: &Path) -> Result<(), String> {
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(name)) => format!("{domain}\\{name}"),
        _ => return Err("could not tell the current user".into()),
    };
    let xml = task_xml(&exe.display().to_string(), &user);

    // schtasks reads task XML as UTF-16
    let file = std::env::temp_dir().join("CoreBreeze-task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;

    let file_arg = file.display().to_string();
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &file_arg, "/F"]);
    let _ = std::fs::remove_file(&file);
    let output = result.map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(error_text(&output))
    }
}

pub fn disable() -> Result<(), String> {
    delete(TASK_NAME)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Runs the app hidden, elevated, at this user's logon, on battery too and
/// with no time limit (by default tasks stop after 3 days and skip battery).
fn task_xml(exe: &str, user: &str) -> String {
    let dir = escape(
        &Path::new(exe)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    );
    let exe = escape(exe);
    let user = escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Starts CoreBreeze in the tray when you sign in to Windows.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>PT5S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{MINIMIZED_ARG}</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}
