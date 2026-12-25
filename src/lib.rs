mod app;
mod log;
mod memory;
mod service;
mod settings;
mod state;
mod system;
mod text;
mod theme;
mod tray;

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

use memory::{Reason, ALL_AREAS, AREAS};
use system::wide;
use text::t;

pub const TITLE: &str = "Headroom";
pub const REPOSITORY_URL: &str = "https://github.com/sapariyaneel";
/// Same id as the C# app, so the two never run at the same time.
const MUTEX_ID: &str = "C7F29A45-8B3E-4D2F-9A1C-5E7B2D4F8C6A";

#[derive(Debug, PartialEq)]
enum Startup {
    App,
    Install,
    Reset,
    Service,
    Silent(u32),
    Uninstall,
}

/// Same rules as the C# app: `/Area` (or `-Area`) flags run a silent optimization;
/// `/Install`, `/Uninstall`, `/Service`, `/Reset` switch mode; later arguments win.
fn parse_arguments<S: AsRef<str>>(arguments: impl IntoIterator<Item = S>) -> Startup {
    let mut startup = Startup::App;
    let mut areas = 0;
    for argument in arguments {
        let argument = argument.as_ref().trim().trim_start_matches(['/', '-']);
        if let Some((flag, _)) = AREAS.iter().find(|(_, key)| key.eq_ignore_ascii_case(argument)) {
            areas |= flag;
        } else if let Ok(value) = argument.parse::<u32>() {
            areas |= value & ALL_AREAS;
        }
        if areas != 0 {
            startup = Startup::Silent(0);
        }
        match argument.to_ascii_lowercase().as_str() {
            "install" => startup = Startup::Install,
            "reset" => startup = Startup::Reset,
            "service" => startup = Startup::Service,
            "uninstall" => startup = Startup::Uninstall,
            _ => {}
        }
    }
    match startup {
        Startup::Silent(_) => Startup::Silent(areas),
        other => other,
    }
}

/// App entry point (the binary is a thin wrapper so unit tests run without the admin manifest).
pub fn run() {
    match parse_arguments(std::env::args().skip(1)) {
        Startup::App => run_app(),
        Startup::Install => {
            if let Err(e) = service::install() {
                log::error(&format!("Service installation failed: {e}"));
            }
        }
        Startup::Uninstall => {
            if let Err(e) = service::uninstall() {
                log::error(&format!("Service uninstallation failed: {e}"));
            }
        }
        Startup::Service => service::run(),
        Startup::Reset => reset(),
        Startup::Silent(areas) => {
            let settings = state::settings();
            memory::optimize(Reason::Manual, areas, &settings.process_exclusion_list, settings.run_on_priority, &|_, _| {});
        }
    }
}

/// Takes the single-instance mutex. A responsive instance is brought to the front instead;
/// a hung one is ended so the user never needs Task Manager (the C# app only re-activated it).
fn acquire_single_instance() -> bool {
    unsafe {
        // Never released or closed: held for the whole process lifetime.
        let mutex = CreateMutexW(std::ptr::null(), 0, wide(MUTEX_ID).as_ptr());
        if mutex.is_null() {
            return true; // cannot enforce single instance; still start
        }
        let acquired = |ms| matches!(WaitForSingleObject(mutex, ms), WAIT_OBJECT_0 | WAIT_ABANDONED);
        if acquired(0) {
            return true;
        }
        // Relaunched as administrator: the old instance is exiting, so wait for it instead of activating it.
        let restarted = std::env::args().any(|a| a.eq_ignore_ascii_case(system::RESTARTED_ARGUMENT));
        if restarted && acquired(10_000) {
            return true;
        }
        if app::activate_existing() {
            return false;
        }
        // Another instance holds the mutex but has no responsive window: give it a moment, then end it.
        if acquired(3_000) {
            return true;
        }
        log::warning("Another instance is not responding; ending it.");
        system::kill_other_instances(true);
        acquired(5_000)
    }
}

fn run_app() {
    if !acquire_single_instance() {
        return;
    }

    let settings = state::settings();
    std::thread::spawn(move || {
        system::start_menu_shortcut(settings.create_start_menu_shortcut);
        system::run_on_startup(settings.run_on_startup);
    });

    if let Err(e) = app::run() {
        log::error(&format!("{e}"));
        let message = wide(&format!("{TITLE} could not start. Check the Windows Event Log for details."));
        unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), wide(TITLE).as_ptr(), MB_OK | MB_ICONERROR) };
    }
    app::exit();
}

fn reset() {
    log::enable_console();
    system::kill_other_instances(false);
    let mut settings = state::settings().defaults_keeping_language();
    // Disable auto update to avoid update-related issues after a reset (same as the C# app).
    settings.auto_update = false;
    settings.save();
    log::info(&t("ResetCommand"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use memory::{STANDBY_LIST, WORKING_SET};

    #[test]
    fn arguments_select_startup_mode() {
        assert_eq!(parse_arguments(Vec::<String>::new()), Startup::App);
        assert_eq!(parse_arguments(["/WorkingSet", "-standbylist"]), Startup::Silent(WORKING_SET | STANDBY_LIST));
        assert_eq!(parse_arguments(["/Install"]), Startup::Install);
        assert_eq!(parse_arguments(["/Service"]), Startup::Service);
        assert_eq!(parse_arguments(["/reset"]), Startup::Reset);
        assert_eq!(parse_arguments(["/Uninstall"]), Startup::Uninstall);
        assert_eq!(parse_arguments(["/Install", "/WorkingSet"]), Startup::Silent(WORKING_SET));
        assert_eq!(parse_arguments(["/128"]), Startup::Silent(WORKING_SET));
        assert_eq!(parse_arguments(["/unknown"]), Startup::App);
    }
}
