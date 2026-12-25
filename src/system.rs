use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, OpenProcess, SetPriorityClass,
    SetProcessPriorityBoost, SetThreadPriority, TerminateProcess, WaitForSingleObject, HIGH_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, THREAD_PRIORITY_HIGHEST,
    THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
};
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::OpenProcessToken;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::log;
use crate::settings::Priority;
use crate::TITLE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Null-terminated UTF-16 string for Win32 calls.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

/// Lowercase name without whitespace and `.exe`, the form used by the exclusion list.
pub fn normalize_process_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
}

/// Running processes as (pid, exe name).
pub fn processes() -> Vec<(u32, String)> {
    let mut list = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return list;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            list.push((entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
            ok = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    list
}

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// Kills other running instances of this exe. With `same_session_only`, the service
/// (session 0) and other users' instances are left alone.
pub fn kill_other_instances(same_session_only: bool) {
    let exe = exe_path();
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return };
    let me = unsafe { GetCurrentProcessId() };
    let my_session = session_of(me);
    for (pid, process_name) in processes() {
        if pid == me || process_name.to_lowercase() != name || (same_session_only && session_of(pid) != my_session) {
            continue;
        }
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if !process.is_null() {
                TerminateProcess(process, 0);
                WaitForSingleObject(process, 5000);
                CloseHandle(process);
            }
        }
    }
}

fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

/// Priority for the calling (worker) thread only. The UI keeps normal priority so it
/// never starves; the C# app lowered the whole process to Idle, which froze its UI under load.
pub fn set_thread_priority(priority: Priority) {
    let level = match priority {
        Priority::Low => THREAD_PRIORITY_LOWEST,
        Priority::Normal => THREAD_PRIORITY_NORMAL,
        Priority::High => THREAD_PRIORITY_HIGHEST,
    };
    unsafe { SetThreadPriority(GetCurrentThread(), level) };
}

/// Whole-process priority, used only by the service (it has no UI).
pub fn set_priority(priority: Priority) {
    let (class, boost) = match priority {
        Priority::Low => (IDLE_PRIORITY_CLASS, false),
        Priority::Normal => (NORMAL_PRIORITY_CLASS, true),
        Priority::High => (HIGH_PRIORITY_CLASS, true),
    };
    unsafe {
        SetPriorityClass(GetCurrentProcess(), class);
        SetProcessPriorityBoost(GetCurrentProcess(), (!boost) as i32);
    }
}

/// Command-line flag telling a relaunched (elevated) instance to wait for this one to exit.
pub const RESTARTED_ARGUMENT: &str = "/Restarted";

/// True when the process token is elevated (needed for 5 of the 8 memory areas).
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut TOKEN_ELEVATION as *mut _,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        ) != 0;
        CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Starts this exe again through the UAC prompt. Returns false if the user declined or it failed.
pub fn restart_elevated() -> bool {
    let exe = exe_path();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("runas").as_ptr(),
            wide(&exe.to_string_lossy()).as_ptr(),
            wide(RESTARTED_ARGUMENT).as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute reports success with a value greater than 32.
    result as isize > 32
}

/// Trims this app's own working set.
pub fn release_memory() {
    unsafe { EmptyWorkingSet(GetCurrentProcess()) };
}

pub fn open_url(url: &str) {
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn hidden(program: &str) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Creates or deletes the logon scheduled task (runs elevated without a UAC prompt).
pub fn run_on_startup(enable: bool) {
    if !enable {
        let _ = hidden("schtasks").args(["/DELETE", "/F", "/TN", TITLE]).output();
        return;
    }

    let exe = exe_path().to_string_lossy().into_owned();
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>{author}</Author>
    <Description>Runs {title} at logon.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>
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
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>"{exe}"</Command></Exec>
  </Actions>
</Task>"#,
        author = xml_escape(&format!("{TITLE} {} ({})", env!("CARGO_PKG_VERSION"), std::env::var("USERNAME").unwrap_or_default())),
        title = TITLE,
        user = xml_escape(&user),
        exe = xml_escape(&exe),
    );

    // schtasks expects the file encoding to match the UTF-16 declaration.
    let bytes: Vec<u8> = std::iter::once(0xFEFFu16).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let file = std::env::temp_dir().join(format!("headroom-task-{}.xml", std::process::id()));
    let created = std::fs::write(&file, bytes).is_ok()
        && hidden("schtasks")
            .args(["/CREATE", "/F", "/TN", TITLE, "/XML"])
            .arg(&file)
            .output()
            .is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_file(&file);

    if !created {
        log::info("Attempting basic fallback method to create startup task.");
        let fallback = hidden("schtasks")
            .args(["/CREATE", "/F", "/SC", "ONLOGON", "/RL", "HIGHEST", "/TN", TITLE, "/TR"])
            .arg(format!("\"{exe}\""))
            .output();
        if !fallback.is_ok_and(|o| o.status.success()) {
            log::error(&format!("Fallback task creation also failed for '{TITLE}'."));
        }
    }
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{TITLE}.lnk")))
}

pub fn start_menu_shortcut(create: bool) {
    let Some(path) = start_menu_shortcut_path() else { return };
    if !create {
        let _ = std::fs::remove_file(path);
        return;
    }
    if path.exists() {
        return;
    }
    // shortcut: uses PowerShell's WScript.Shell instead of IShellLink COM bindings; switch to the windows crate COM API if PowerShell is unavailable.
    let exe = exe_path();
    let result = hidden("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:HEADROOM_LNK);$s.TargetPath=$env:HEADROOM_EXE;$s.WorkingDirectory=$env:HEADROOM_DIR;$s.Description=$env:HEADROOM_TITLE;$s.Save()",
        ])
        .env("HEADROOM_LNK", &path)
        .env("HEADROOM_EXE", &exe)
        .env("HEADROOM_DIR", exe.parent().unwrap_or(&exe))
        .env("HEADROOM_TITLE", TITLE)
        .output();
    if !result.is_ok_and(|o| o.status.success()) {
        log::debug("Failed to create Start Menu shortcut");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_normalize() {
        assert_eq!(normalize_process_name(" Chrome.EXE "), "chrome");
        assert_eq!(normalize_process_name("my app.exe"), "myapp");
        assert_eq!(normalize_process_name("explorer"), "explorer");
    }

    #[test]
    fn xml_is_escaped() {
        assert_eq!(xml_escape(r#"C:\A&B\"x".exe"#), r"C:\A&amp;B\&quot;x&quot;.exe");
    }
}
