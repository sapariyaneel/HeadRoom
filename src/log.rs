use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::EventLog::{
    DeregisterEventSource, RegisterEventSourceW, ReportEventW, EVENTLOG_ERROR_TYPE,
    EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE, REPORT_EVENT_TYPE,
};

use crate::system::wide;
use crate::TITLE;

static CONSOLE: AtomicBool = AtomicBool::new(false);

/// Mirror log lines to the parent console (used by `/Reset`).
pub fn enable_console() {
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX) };
    CONSOLE.store(true, Ordering::Relaxed);
}

pub fn info(message: &str) {
    write(EVENTLOG_INFORMATION_TYPE, message);
}

pub fn warning(message: &str) {
    write(EVENTLOG_WARNING_TYPE, message);
}

pub fn error(message: &str) {
    write(EVENTLOG_ERROR_TYPE, message);
}

pub fn debug(message: &str) {
    if cfg!(debug_assertions) {
        write(EVENTLOG_INFORMATION_TYPE, message);
    }
}

fn write(kind: REPORT_EVENT_TYPE, message: &str) {
    if CONSOLE.load(Ordering::Relaxed) {
        println!("{message}");
    }
    unsafe {
        let source = RegisterEventSourceW(std::ptr::null(), wide(TITLE).as_ptr());
        if source.is_null() {
            return;
        }
        let text = wide(message);
        let strings = [text.as_ptr()];
        ReportEventW(source, kind, 0, 0, std::ptr::null_mut(), 1, 0, strings.as_ptr(), std::ptr::null());
        DeregisterEventSource(source);
    }
}
