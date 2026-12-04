//! Start at login without a UAC prompt: a Task Scheduler task for the
//! current user with "run with highest privileges", created from XML so the
//! laptop-hostile defaults (no start on battery, 3-day time limit) are off.

use std::os::windows::process::CommandExt;
use std::process::Command;

pub const TASK_NAME: &str = "victus-tray";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks(args: &[&str]) -> Result<String, String> {
    let out = Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run schtasks.exe: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string()
        + String::from_utf8_lossy(&out.stderr).trim();
    if out.status.success() {
        Ok(text)
    } else {
        Err(text)
    }
}

pub fn is_installed() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME]).is_ok()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `args` are passed to the executable at login (e.g. `--force`).
pub fn task_xml(exe: &str, args: &[&str], user: &str) -> String {
    let (exe, user) = (xml_escape(exe), xml_escape(user));
    let arguments = if args.is_empty() {
        String::new()
    } else {
        format!(
            "\n      <Arguments>{}</Arguments>",
            xml_escape(&args.join(" "))
        )
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>victus-ctl tray: fan and GPU mode control for HP Victus 16-r1xxx</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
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
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>{arguments}
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn current_user() -> Result<String, String> {
    let user = std::env::var("USERNAME").map_err(|_| "USERNAME is not set".to_string())?;
    Ok(match std::env::var("USERDOMAIN") {
        Ok(d) if !d.is_empty() => format!("{d}\\{user}"),
        _ => user,
    })
}

/// Registers the task for the running executable and current user.
pub fn install() -> Result<(), String> {
    install_with(&[])
}

/// Like [`install`], starting the executable with `args`.
pub fn install_with(args: &[&str]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate executable: {e}"))?;
    let xml = task_xml(&exe.to_string_lossy(), args, &current_user()?);

    // schtasks expects UTF-16 LE with BOM for this encoding declaration.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let tmp = std::env::temp_dir().join(format!("victus-tray-task-{}.xml", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    let r = schtasks(&[
        "/Create",
        "/TN",
        TASK_NAME,
        "/XML",
        &tmp.to_string_lossy(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&tmp);
    r.map(|_| ())
}

pub fn uninstall() -> Result<(), String> {
    schtasks(&["/Delete", "/TN", TASK_NAME, "/F"]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_escapes_and_disables_battery_limits() {
        let x = task_xml(r"C:\A&B\victus-tray.exe", &[], r"PC\<me>");
        assert!(!x.contains("<Arguments>"));
        assert!(x.contains(r"<Command>C:\A&amp;B\victus-tray.exe</Command>"));
        assert!(x.contains(r"<UserId>PC\&lt;me&gt;</UserId>"));
        assert!(x.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(x.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(x.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(x.contains("<RunLevel>HighestAvailable</RunLevel>"));
    }

    #[test]
    fn flags_are_passed_to_the_task() {
        let x = task_xml(r"C:\victus-tray.exe", &["--dry-run", "--force"], r"PC\me");
        assert!(x.contains(
            "<Command>C:\\victus-tray.exe</Command>\n      <Arguments>--dry-run --force</Arguments>"
        ));
    }
}
