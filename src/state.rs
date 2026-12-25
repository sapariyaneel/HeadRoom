use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

use crate::memory::{self, Memory, Reason};
use crate::settings::Settings;
use crate::text::t;
use crate::tray;

/// Minimum gap between low-memory auto optimizations.
pub const LOW_MEMORY_INTERVAL: Duration = Duration::from_secs(5 * 60);

pub struct Progress {
    pub value: u8,
    pub total: u8,
    pub step: String,
    pub started: Instant,
}

#[derive(Clone, Copy)]
pub struct LastOptimization {
    pub at: Instant,
    pub freed: u64,
    /// Memory areas that failed or timed out.
    pub failed: usize,
}

pub struct State {
    pub settings: Mutex<Settings>,
    pub memory: Mutex<Memory>,
    pub progress: Mutex<Progress>,
    pub last: Mutex<Option<LastOptimization>>,
    pub busy: AtomicBool,
    pub hotkey_valid: AtomicBool,
    /// Main window HWND (0 when not running the UI).
    pub window: AtomicIsize,
    /// Tray message window HWND (0 when not running the UI).
    pub tray: AtomicIsize,
    pub ui: OnceLock<eframe::egui::Context>,
}

static STATE: LazyLock<State> = LazyLock::new(|| State {
    settings: Mutex::new(Settings::load()),
    memory: Mutex::new(memory::status()),
    progress: Mutex::new(Progress { value: 0, total: 1, step: String::new(), started: Instant::now() }),
    last: Mutex::new(None),
    busy: AtomicBool::new(false),
    hotkey_valid: AtomicBool::new(true),
    window: AtomicIsize::new(0),
    tray: AtomicIsize::new(0),
    ui: OnceLock::new(),
});

pub fn get() -> &'static State {
    &STATE
}

/// Locks ignoring poisoning: a panicked optimizer thread must not freeze the app.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn settings() -> Settings {
    lock(&get().settings).clone()
}

/// Asks the UI to redraw, skipped while the window is hidden (no wasted GPU/CPU in the tray).
pub fn repaint() {
    let hwnd = get().window.load(Ordering::SeqCst);
    if hwnd == 0 || unsafe { IsWindowVisible(hwnd as _) } == 0 {
        return;
    }
    if let Some(ctx) = get().ui.get() {
        ctx.request_repaint();
    }
}

pub fn is_busy() -> bool {
    get().busy.load(Ordering::SeqCst)
}

pub fn refresh_memory() -> Memory {
    let memory = memory::status();
    *lock(&get().memory) = memory;
    memory
}

/// Clears the busy flag even if the optimization panics, so the app never stays stuck "optimizing".
struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        get().busy.store(false, Ordering::SeqCst);
        tray::refresh();
        repaint();
    }
}

/// Claims the busy flag and shows progress right away. False if an optimization is already running.
fn begin(total: u8) -> bool {
    let state = get();
    if state.busy.swap(true, Ordering::SeqCst) {
        return false;
    }
    *lock(&state.progress) = Progress { value: 0, total, step: t("Optimizing"), started: Instant::now() };
    tray::refresh();
    repaint();
    true
}

/// Starts an optimization in the background. The UI switches to progress on the same frame as the click.
pub fn optimize_async(reason: Reason) {
    if begin(memory::step_count(memory::areas_for(reason, settings().memory_areas))) {
        let _ = std::thread::Builder::new().name("optimize".into()).spawn(move || run(reason));
    }
}

/// Body of an optimization; the caller already holds the busy flag via `begin`.
fn run(reason: Reason) {
    let state = get();
    let guard = BusyGuard;
    let settings = settings();
    let before = refresh_memory();
    let total = lock(&state.progress).total;

    let failed = memory::optimize(
        reason,
        memory::areas_for(reason, settings.memory_areas),
        &settings.process_exclusion_list,
        settings.run_on_priority,
        &|value, step| {
            let mut progress = lock(&state.progress);
            progress.value = value.min(total);
            progress.step = step.to_string();
            drop(progress);
            repaint();
        },
    );

    let after = refresh_memory();
    *lock(&state.last) = Some(LastOptimization {
        at: Instant::now(),
        freed: after.physical.free.saturating_sub(before.physical.free),
        failed,
    });
    drop(guard);

    if settings.show_optimization_notifications {
        tray::notify(&released_message(reason, &before, &after, settings.show_virtual_memory));
    }
    if settings.close_after_optimization && state.window.load(Ordering::SeqCst) != 0 {
        crate::app::hide_window();
    }
}

/// Quietly purges the standby list (cached memory) in the background. Skipped while any optimization runs.
pub fn purge_standby_async(priority: crate::settings::Priority) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if is_busy() || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("standby".into()).spawn(move || {
        if let Err(e) = memory::purge_standby(priority) {
            crate::log::error(&format!("{}: {e}", t("StandbyList")));
        }
        refresh_memory();
        tray::refresh();
        repaint();
        RUNNING.store(false, Ordering::SeqCst);
    });
}

fn released_message(reason: Reason, before: &Memory, after: &Memory, show_virtual: bool) -> String {
    let mut message = format!(
        "{}\n\n{}: {}\n{}: {}",
        t("MemoryOptimized").to_uppercase(),
        crate::text::tc("Reason"),
        reason.text(),
        crate::text::tc("PhysicalMemory"),
        memory::format_size(after.physical.free.saturating_sub(before.physical.free)),
    );
    if show_virtual {
        message.push_str(&format!(
            "\n{}: {}",
            crate::text::tc("VirtualMemory"),
            memory::format_size(after.virtual_memory.free.saturating_sub(before.virtual_memory.free))
        ));
    }
    message
}

/// Decides when auto optimization is due (shared by the app and the service).
pub struct AutoOptimizer {
    started: Instant,
    last_low_memory: Instant,
    last_standby: Instant,
}

impl AutoOptimizer {
    pub fn new(now: Instant) -> Self {
        Self { started: now, last_low_memory: now, last_standby: now }
    }

    /// `last_optimization` is the last run of any kind, so a manual optimization
    /// also restarts the "every N minutes" countdown.
    pub fn due(&mut self, settings: &Settings, memory: &Memory, last_optimization: Option<Instant>, now: Instant) -> Option<Reason> {
        let interval = Duration::from_secs(settings.auto_optimization_interval_minutes as u64 * 60);
        let since = last_optimization.unwrap_or(self.started).max(self.started);
        if settings.auto_optimization_interval_minutes > 0 && now.duration_since(since) >= interval {
            return Some(Reason::Schedule);
        }
        if settings.auto_optimization_memory_usage > 0
            && memory.physical.free_percentage() < settings.auto_optimization_memory_usage
            && now.duration_since(self.last_low_memory) >= LOW_MEMORY_INTERVAL
        {
            self.last_low_memory = now;
            return Some(Reason::LowMemory);
        }
        None
    }

    /// Checks and starts an optimization in the background when due.
    pub fn tick(&mut self, settings: &Settings) {
        if is_busy() {
            return;
        }
        let now = Instant::now();
        let last = lock(&get().last).map(|l| l.at);
        // An optimization also restarts the standby countdown: purging right after one would drop
        // the pages apps were just trimmed of and make them all reload from disk.
        let standby_since = last.map_or(self.last_standby, |at| at.max(self.last_standby));
        if settings.standby_clean_interval_minutes > 0
            && now.duration_since(standby_since) >= Duration::from_secs(settings.standby_clean_interval_minutes as u64 * 60)
        {
            self.last_standby = now;
            if memory::standby_purge_needed() {
                purge_standby_async(settings.run_on_priority);
            }
        }
        let memory = *lock(&get().memory);
        if let Some(reason) = self.due(settings, &memory, last, Instant::now()) {
            optimize_async(reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Stats;

    fn memory_with_free(free_percentage: u32) -> Memory {
        Memory {
            physical: Stats { total: 100, free: free_percentage as u64, used_percentage: 100 - free_percentage },
            virtual_memory: Stats::default(),
        }
    }

    #[test]
    fn auto_optimizer_respects_settings() {
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        let mut auto = AutoOptimizer::new(start);
        let mut settings = Settings::default();
        let low = memory_with_free(5);
        assert_eq!(auto.due(&settings, &low, None, start + minute * 1440), None);

        settings.auto_optimization_memory_usage = 10;
        assert_eq!(auto.due(&settings, &low, None, start + minute), None);
        assert_eq!(auto.due(&settings, &low, None, start + LOW_MEMORY_INTERVAL), Some(Reason::LowMemory));
        assert_eq!(auto.due(&settings, &memory_with_free(50), None, start + LOW_MEMORY_INTERVAL * 3), None);

        settings.auto_optimization_interval_minutes = 30;
        let ok = memory_with_free(50);
        assert_eq!(auto.due(&settings, &ok, None, start + minute * 29), None);
        assert_eq!(auto.due(&settings, &ok, None, start + minute * 30), Some(Reason::Schedule));
        // A manual run at minute 20 pushes the next scheduled run to minute 50.
        let manual = Some(start + minute * 20);
        assert_eq!(auto.due(&settings, &ok, manual, start + minute * 49), None);
        assert_eq!(auto.due(&settings, &ok, manual, start + minute * 50), Some(Reason::Schedule));
    }
}
