use std::collections::BTreeSet;
use std::ffi::c_void;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_NOT_ALL_ASSIGNED, GENERIC_READ,
    GENERIC_WRITE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, GetDriveTypeW, GetLogicalDriveStringsW, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Memory::SetSystemFileCacheSize;
use windows_sys::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::settings::Priority;
use crate::system::{last_error, normalize_process_name, processes, wide};
use crate::text::{t, tf};
use crate::log;

// Memory areas (bit values match the C# app so registry settings stay compatible).
pub const COMBINED_PAGE_LIST: u32 = 1;
pub const MODIFIED_FILE_CACHE: u32 = 2;
pub const MODIFIED_PAGE_LIST: u32 = 4;
pub const REGISTRY_CACHE: u32 = 8;
pub const STANDBY_LIST: u32 = 16;
pub const STANDBY_LIST_LOW_PRIORITY: u32 = 32;
pub const SYSTEM_FILE_CACHE: u32 = 64;
pub const WORKING_SET: u32 = 128;
pub const ALL_AREAS: u32 = 255;

/// (flag, localization key) in the order the UI lists them.
pub const AREAS: [(u32, &str); 8] = [
    (COMBINED_PAGE_LIST, "CombinedPageList"),
    (MODIFIED_FILE_CACHE, "ModifiedFileCache"),
    (MODIFIED_PAGE_LIST, "ModifiedPageList"),
    (REGISTRY_CACHE, "RegistryCache"),
    (STANDBY_LIST, "StandbyList"),
    (STANDBY_LIST_LOW_PRIORITY, "StandbyListLowPriority"),
    (SYSTEM_FILE_CACHE, "SystemFileCache"),
    (WORKING_SET, "WorkingSet"),
];

/// Areas that force large disk writes (whole-drive flush, pagefile). Opt-in, manual runs only.
pub const DISK_AREAS: u32 = MODIFIED_FILE_CACHE | MODIFIED_PAGE_LIST;
pub const DEFAULT_AREAS: u32 = ALL_AREAS & !STANDBY_LIST_LOW_PRIORITY & !DISK_AREAS;

/// Areas a run actually optimizes. Automatic runs must not cause disk storms while the user works:
/// trimming every process and flushing the result wrote 4+ GB to the pagefile per run, and purging
/// the standby list then dropped those pages, so every app had to read them back from disk.
/// Only a real memory shortage justifies trimming processes; the standby list has its own timer.
pub fn areas_for(reason: Reason, areas: u32) -> u32 {
    let automatic = areas & !DISK_AREAS & !STANDBY_LIST & !STANDBY_LIST_LOW_PRIORITY;
    match reason {
        Reason::Manual => areas,
        Reason::LowMemory => automatic,
        Reason::Schedule => automatic & !WORKING_SET,
    }
}

const SE_DEBUG_NAME: &str = "SeDebugPrivilege";
const SE_INCREASE_QUOTA_NAME: &str = "SeIncreaseQuotaPrivilege";
const SE_PROF_SINGLE_PROCESS_NAME: &str = "SeProfileSingleProcessPrivilege";

const SYSTEM_FILE_CACHE_INFORMATION: i32 = 21;
const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
const SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION: i32 = 130;
const SYSTEM_REGISTRY_RECONCILIATION_INFORMATION: i32 = 155;

const MEMORY_EMPTY_WORKING_SETS: i32 = 2;
const MEMORY_FLUSH_MODIFIED_LIST: i32 = 3;
const MEMORY_PURGE_STANDBY_LIST: i32 = 4;
const MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST: i32 = 5;

const DRIVE_FIXED: u32 = 3;
const FSCTL_DISCARD_VOLUME_CACHE: u32 = 0x0009_0054;
const FSCTL_RESET_WRITE_ORDER: u32 = 0x0009_00F8;

#[link(name = "ntdll")]
extern "system" {
    fn NtSetSystemInformation(class: i32, information: *mut c_void, length: u32) -> i32;
    fn NtQuerySystemInformation(class: i32, information: *mut c_void, length: u32, returned: *mut u32) -> i32;
}

#[repr(C)]
struct MemoryCombineInformationEx {
    handle: *mut c_void,
    pages_combined: usize,
    flags: u64,
}

#[repr(C)]
struct SystemFileCacheInformation {
    current_size: usize,
    peak_size: usize,
    page_fault_count: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    current_size_including_transition_in_pages: usize,
    peak_size_including_transition_in_pages: usize,
    transition_re_purpose_count: u32,
    flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    LowMemory,
    Manual,
    Schedule,
}

impl Reason {
    pub fn text(self) -> String {
        t(match self {
            Reason::LowMemory => "LowMemory",
            Reason::Manual => "Manual",
            Reason::Schedule => "Schedule",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub total: u64,
    pub free: u64,
    pub used_percentage: u32,
}

impl Stats {
    fn new(total: u64, free: u64, used_percentage: Option<u32>) -> Self {
        let used = total.abs_diff(free);
        let used_percentage = used_percentage
            .unwrap_or_else(|| (used * 100).checked_div(total).unwrap_or(0) as u32)
            .min(100);
        Self { total, free, used_percentage }
    }

    pub fn used(&self) -> u64 {
        self.total.abs_diff(self.free)
    }

    pub fn free_percentage(&self) -> u32 {
        100 - self.used_percentage
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub physical: Stats,
    pub virtual_memory: Stats,
}

pub fn status() -> Memory {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        log::error(&last_error());
        return Memory::default();
    }
    Memory {
        physical: Stats::new(status.ullTotalPhys, status.ullAvailPhys, Some(status.dwMemoryLoad)),
        virtual_memory: Stats::new(status.ullTotalPageFile, status.ullAvailPageFile, None),
    }
}

/// "1.5 GB" style size (one optional decimal, like the C# "{0:0.#}").
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 9] = ["B", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let text = format!("{value:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", UNITS[unit])
}

/// Number of progress steps for the selected areas (plus the final cleanup step).
pub fn step_count(areas: u32) -> u8 {
    let standby_both = areas & STANDBY_LIST != 0 && areas & STANDBY_LIST_LOW_PRIORITY != 0;
    ((areas & ALL_AREAS).count_ones() - standby_both as u32 + 1) as u8
}

type StepResult = Result<(), String>;
type StepFn = Box<dyn FnOnce() -> StepResult + Send>;

/// Longest a single memory area may take before it is reported as timed out.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);
/// Per-volume limit for flushing (a stuck/sleeping drive must not block the rest).
const VOLUME_TIMEOUT: Duration = Duration::from_secs(15);

/// Runs `work` on its own thread and waits at most `timeout`.
/// A kernel call that never returns only leaks that thread; the app and the
/// optimization keep going (the C# app blocked here and froze).
fn with_timeout(priority: Priority, timeout: Duration, work: StepFn) -> StepResult {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("optimize-step".into()).spawn(move || {
        crate::system::set_thread_priority(priority);
        let _ = sender.send(work());
    });
    if let Err(e) = spawned {
        return Err(e.to_string());
    }
    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(format!("timed out after {} seconds", timeout.as_secs())),
        Err(RecvTimeoutError::Disconnected) => Err("stopped unexpectedly".into()),
    }
}

/// Optimizes the selected areas as fast as Windows allows:
/// - independent areas (file cache flush on every drive, registry, page combining) run in parallel;
/// - the standby list is purged first, before anything is trimmed (C# app order);
/// - the memory-list chain then runs in order: working set -> system file cache -> modified pages.
///
/// Purging standby *after* trimming working sets throws away the pages every app was just
/// trimmed of, so they all hard-fault back from disk at once and the whole PC freezes for minutes.
///
/// `progress(done, running)` reports completed steps and what is running now. Returns the failure count.
pub fn optimize(
    reason: Reason,
    areas: u32,
    exclusions: &BTreeSet<String>,
    priority: Priority,
    progress: &(dyn Fn(u8, &str) + Sync),
) -> usize {
    if areas == 0 {
        return 0;
    }

    let low_priority = areas & STANDBY_LIST_LOW_PRIORITY != 0;
    let standby_key = if low_priority { "StandbyListLowPriority" } else { "StandbyList" };
    let exclusions = exclusions.clone();
    let selected = |flag: u32| areas & flag != 0;

    let mut parallel: Vec<(&str, StepFn)> = Vec::new();
    if selected(MODIFIED_FILE_CACHE) {
        parallel.push(("ModifiedFileCache", Box::new(move || optimize_modified_file_cache(priority))));
    }
    if selected(REGISTRY_CACHE) {
        parallel.push(("RegistryCache", Box::new(|| {
            nt_set_system_information(SYSTEM_REGISTRY_RECONCILIATION_INFORMATION, std::ptr::null_mut(), 0)
        })));
    }
    if selected(COMBINED_PAGE_LIST) {
        parallel.push(("CombinedPageList", Box::new(optimize_combined_page_list)));
    }

    let mut chain: Vec<(&str, StepFn)> = Vec::new();
    if selected(WORKING_SET) {
        chain.push(("WorkingSet", Box::new(move || optimize_working_set(&exclusions))));
    }
    if selected(SYSTEM_FILE_CACHE) {
        chain.push(("SystemFileCache", Box::new(optimize_system_file_cache)));
    }
    if selected(MODIFIED_PAGE_LIST) {
        chain.push(("ModifiedPageList", Box::new(|| {
            enable_privilege(SE_PROF_SINGLE_PROCESS_NAME)?;
            memory_list_command(MEMORY_FLUSH_MODIFIED_LIST)
        })));
    }
    let standby: Option<StepFn> = selected(STANDBY_LIST | STANDBY_LIST_LOW_PRIORITY).then(|| -> StepFn {
        Box::new(move || purge_standby_list(low_priority))
    });

    let done = std::sync::atomic::AtomicU8::new(0);
    let results: std::sync::Mutex<Vec<(String, f64, StepResult)>> = std::sync::Mutex::new(Vec::new());
    let run = |key: &str, work: StepFn| {
        let name = t(key);
        let started = Instant::now();
        let result = with_timeout(priority, STEP_TIMEOUT, work);
        let finished = done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        progress(finished, &name);
        results.lock().unwrap_or_else(|e| e.into_inner()).push((name, started.elapsed().as_secs_f64(), result));
    };

    let started = Instant::now();
    if let Some(work) = standby {
        progress(0, &t(standby_key));
        run(standby_key, work);
    }
    std::thread::scope(|scope| {
        for (key, work) in parallel {
            let run = &run;
            scope.spawn(move || run(key, work));
        }
        for (key, work) in chain {
            progress(done.load(std::sync::atomic::Ordering::SeqCst), &t(key));
            run(key, work);
        }
    });
    crate::system::release_memory();

    let seconds = t("Seconds").to_lowercase();
    let reason_line = format!("{}: {}", t("Reason"), reason.text());
    let total = started.elapsed().as_secs_f64();
    let results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    let (ok, failed): (Vec<_>, Vec<_>) = results.into_iter().partition(|(_, _, result)| result.is_ok());
    if !ok.is_empty() {
        let lines: Vec<String> = ok.iter().map(|(name, secs, _)| format!("{name} ({secs:.1} {seconds})")).collect();
        log::info(&format!("{}\n{reason_line}\n{total:.1} {seconds}\n{}", t("MemoryOptimized"), lines.join("\n")));
    }
    if !failed.is_empty() {
        let lines: Vec<String> = failed
            .iter()
            .map(|(name, secs, result)| format!("{name} ({secs:.1} {seconds}): {}", result.as_ref().err().map_or("", String::as_str)))
            .collect();
        log::error(&format!("{}\n{reason_line}\n{total:.1} {seconds}\n{}", t("Error"), lines.join("\n")));
    }
    failed.len()
}

/// Below this much empty RAM, cached memory is worth purging; above it a purge only costs disk reads.
const EMPTY_RAM_LOW: usize = 1024 * 1024 * 1024;

/// Bytes of RAM holding nothing at all (zeroed + free lists). "Available" memory also counts the cache.
fn empty_ram() -> Option<usize> {
    // SYSTEM_MEMORY_LIST_INFORMATION: 22 pointer-sized page counts, starting with zeroed and free.
    let mut counts = [0usize; 22];
    let size = std::mem::size_of_val(&counts) as u32;
    let status = unsafe {
        NtQuerySystemInformation(SYSTEM_MEMORY_LIST_INFORMATION, counts.as_mut_ptr().cast(), size, std::ptr::null_mut())
    };
    const PAGE_SIZE: usize = 4096; // x86, x64 and ARM64 Windows
    (status == 0).then(|| (counts[0] + counts[1]) * PAGE_SIZE)
}

/// Whether the timed standby purge would help. Unknown counts as no: a needless purge slows every app.
pub fn standby_purge_needed() -> bool {
    empty_ram().is_some_and(|bytes| bytes < EMPTY_RAM_LOW)
}

/// Purges only the standby list (cached memory). Used by "keep standby list clear".
pub fn purge_standby(priority: Priority) -> Result<(), String> {
    with_timeout(priority, STEP_TIMEOUT, Box::new(|| purge_standby_list(false)))
}

fn purge_standby_list(low_priority: bool) -> StepResult {
    enable_privilege(SE_PROF_SINGLE_PROCESS_NAME)?;
    memory_list_command(if low_priority { MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST } else { MEMORY_PURGE_STANDBY_LIST })
}


fn nt_set_system_information(class: i32, information: *mut c_void, length: u32) -> Result<(), String> {
    let status = unsafe { NtSetSystemInformation(class, information, length) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("NTSTATUS 0x{:08X}", status as u32))
    }
}

fn memory_list_command(mut command: i32) -> Result<(), String> {
    nt_set_system_information(
        SYSTEM_MEMORY_LIST_INFORMATION,
        &mut command as *mut i32 as *mut c_void,
        std::mem::size_of::<i32>() as u32,
    )
}

fn enable_privilege(name: &str) -> Result<(), String> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(tf("ErrorAdminPrivilegeRequired", name));
        }
        let mut privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
                Luid: LUID { LowPart: 0, HighPart: 0 },
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // AdjustTokenPrivileges succeeds even when the privilege is missing, so also check NOT_ALL_ASSIGNED.
        let enabled = LookupPrivilegeValueW(std::ptr::null(), wide(name).as_ptr(), &mut privileges.Privileges[0].Luid) != 0
            && AdjustTokenPrivileges(token, 0, &privileges, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0
            && GetLastError() != ERROR_NOT_ALL_ASSIGNED;
        CloseHandle(token);
        if enabled {
            Ok(())
        } else {
            Err(tf("ErrorAdminPrivilegeRequired", name))
        }
    }
}

fn optimize_working_set(exclusions: &BTreeSet<String>) -> Result<(), String> {
    if exclusions.is_empty() {
        enable_privilege(SE_PROF_SINGLE_PROCESS_NAME)?;
        return memory_list_command(MEMORY_EMPTY_WORKING_SETS);
    }

    enable_privilege(SE_DEBUG_NAME)?;
    let mut errors = Vec::new();
    for (pid, name) in processes() {
        if pid == 0 || exclusions.contains(&normalize_process_name(&name)) {
            continue;
        }
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
            if process.is_null() {
                continue; // protected/system processes cannot be opened, same as access denied
            }
            if EmptyWorkingSet(process) == 0 && GetLastError() != ERROR_ACCESS_DENIED {
                errors.push(format!("{name}: {}", last_error()));
            }
            CloseHandle(process);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(" | "))
    }
}

fn optimize_system_file_cache() -> Result<(), String> {
    enable_privilege(SE_INCREASE_QUOTA_NAME)?;
    let mut information: SystemFileCacheInformation = unsafe { std::mem::zeroed() };
    information.minimum_working_set = usize::MAX;
    information.maximum_working_set = usize::MAX;
    nt_set_system_information(
        SYSTEM_FILE_CACHE_INFORMATION,
        &mut information as *mut _ as *mut c_void,
        std::mem::size_of::<SystemFileCacheInformation>() as u32,
    )?;
    if unsafe { SetSystemFileCacheSize(usize::MAX, usize::MAX, 0) } == 0 {
        return Err(last_error());
    }
    Ok(())
}

fn optimize_combined_page_list() -> Result<(), String> {
    enable_privilege(SE_PROF_SINGLE_PROCESS_NAME)?;
    let mut information = MemoryCombineInformationEx { handle: std::ptr::null_mut(), pages_combined: 0, flags: 0 };
    nt_set_system_information(
        SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION,
        &mut information as *mut _ as *mut c_void,
        std::mem::size_of::<MemoryCombineInformationEx>() as u32,
    )
}

fn optimize_modified_file_cache(priority: Priority) -> Result<(), String> {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetLogicalDriveStringsW(buffer.len() as u32, buffer.as_mut_ptr()) } as usize;
    let letters: Vec<String> = buffer[..length.min(buffer.len())]
        .split(|&c| c == 0)
        .filter(|d| !d.is_empty())
        .map(String::from_utf16_lossy)
        .filter(|drive| unsafe { GetDriveTypeW(wide(drive).as_ptr()) } == DRIVE_FIXED)
        .map(|drive| drive.trim_end_matches(['\\', ':']).to_string())
        .collect();
    // All drives flush at the same time: total time is the slowest drive, not the sum.
    let errors: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = letters
            .iter()
            .map(|letter| {
                let path = format!(r"\\.\{letter}:");
                scope.spawn(move || with_timeout(priority, VOLUME_TIMEOUT, Box::new(move || flush_volume(&path))))
            })
            .collect();
        letters
            .iter()
            .zip(handles)
            .filter_map(|(letter, handle)| match handle.join() {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("{letter}: {e}")),
                Err(_) => Some(format!("{letter}: stopped unexpectedly")),
            })
            .collect()
    });
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(" | "))
    }
}

fn flush_volume(path: &str) -> Result<(), String> {
    {
        unsafe {
            let volume = CreateFileW(
                wide(path).as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_NO_BUFFERING,
                std::ptr::null_mut(),
            );
            if volume == INVALID_HANDLE_VALUE {
                return Ok(()); // locked/unavailable volume: nothing to flush
            }
            let mut returned = 0u32;
            let mut input = 0u8;
            // Best effort, like the C# app: failures here are ignored.
            DeviceIoControl(volume, FSCTL_RESET_WRITE_ORDER, &mut input as *mut u8 as *mut c_void, 1, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
            DeviceIoControl(volume, FSCTL_DISCARD_VOLUME_CACHE, std::ptr::null_mut(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
            let flushed = FlushFileBuffers(volume) != 0;
            let error = last_error();
            CloseHandle(volume);
            if !flushed {
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_format_like_csharp() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(8 * 1024 * 1024 * 1024), "8 GB");
    }

    #[test]
    fn stats_percentages() {
        let stats = Stats::new(100, 25, None);
        assert_eq!((stats.used(), stats.used_percentage, stats.free_percentage()), (75, 75, 25));
        assert_eq!(Stats::new(0, 0, None).used_percentage, 0);
    }

    #[test]
    fn steps_count_standby_once() {
        assert_eq!(step_count(DEFAULT_AREAS), 6);
        assert_eq!(step_count(STANDBY_LIST | STANDBY_LIST_LOW_PRIORITY), 2);
        assert_eq!(step_count(0), 1);
    }

    #[test]
    fn automatic_runs_never_cause_disk_storms() {
        assert_eq!(areas_for(Reason::Manual, ALL_AREAS), ALL_AREAS);
        for reason in [Reason::Schedule, Reason::LowMemory] {
            assert_eq!(areas_for(reason, ALL_AREAS) & (DISK_AREAS | STANDBY_LIST | STANDBY_LIST_LOW_PRIORITY), 0);
        }
        assert_eq!(areas_for(Reason::Schedule, ALL_AREAS) & WORKING_SET, 0);
        assert_eq!(areas_for(Reason::LowMemory, ALL_AREAS) & WORKING_SET, WORKING_SET);
    }

    #[test]
    fn empty_ram_is_plausible() {
        let bytes = empty_ram().expect("memory list query") as u64;
        assert!(bytes > 0 && bytes < status().physical.total);
    }

    #[test]
    fn hung_steps_time_out_instead_of_blocking() {
        let started = Instant::now();
        let hung = with_timeout(Priority::Normal, Duration::from_millis(50), Box::new(|| {
            std::thread::sleep(Duration::from_secs(5));
            Ok(())
        }));
        assert!(hung.unwrap_err().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(2));
        let failed = with_timeout(Priority::Normal, STEP_TIMEOUT, Box::new(|| Err("boom".into())));
        assert_eq!(failed, Err("boom".into()));
        let panicked = with_timeout(Priority::Normal, STEP_TIMEOUT, Box::new(|| panic!("test panic")));
        assert!(panicked.is_err());
    }

    #[test]
    fn native_struct_sizes() {
        assert_eq!(std::mem::size_of::<MemoryCombineInformationEx>(), 24);
        assert_eq!(std::mem::size_of::<SystemFileCacheInformation>(), 64);
    }
}
