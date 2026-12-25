use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, CursorIcon, Layout, RichText, Sense, ViewportCommand, WindowLevel};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowRect, IsIconic, IsWindowVisible, SendMessageTimeoutW, SendMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindow, ICON_BIG, ICON_SMALL, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_RESTORE, SW_SHOW, WM_NULL, WM_SETICON,
};

use crate::memory::{format_size, Reason, AREAS, STANDBY_LIST, STANDBY_LIST_LOW_PRIORITY};
use crate::settings::{hotkey_keys, wpf_key_name, Priority, Settings, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
use crate::state::{self, lock};
use crate::system::{self, normalize_process_name, wide};
use crate::text::{capitalize, format_ago, format_minutes, tc, tf};
use crate::theme::{self, muted, row, section_title, toggle_row, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_6};
use crate::{tray, REPOSITORY_URL, TITLE};

/// Registry writes wait until edits pause (slider drags would otherwise write every frame).
const SAVE_DELAY: Duration = Duration::from_millis(350);
const DEFAULT_INTERVAL_MINUTES: u32 = 60;
const DEFAULT_LOW_MEMORY_PERCENT: u32 = 10;
const DEFAULT_STANDBY_MINUTES: u32 = 5;
const WINDOW_WIDTH: f32 = 400.0;
/// Frames after a resize during which the window is kept inside the monitor work area.
const CLAMP_FRAMES: u8 = 6;
const TITLE_BAR_HEIGHT: f32 = 36.0;
/// Small top margin so the title bar sits near the window edge, where users grab it.
const PANEL_MARGIN: egui::Margin = egui::Margin { left: SPACE_4, right: SPACE_4, top: SPACE_2, bottom: SPACE_4 };

fn window() -> HWND {
    state::get().window.load(Ordering::SeqCst) as HWND
}

pub fn show_window() {
    let hwnd = window();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    state::repaint();
}

pub fn hide_window() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        system::release_memory();
    }
}

/// Tray left click.
pub fn toggle_window() {
    let hwnd = window();
    if !hwnd.is_null() && unsafe { IsWindowVisible(hwnd) } != 0 {
        hide_window();
    } else {
        show_window();
    }
}

/// Saves pending settings, removes the tray icon and ends the process. Never blocks on other threads.
pub fn exit() -> ! {
    if !window().is_null() {
        state::settings().save();
    }
    tray::remove();
    std::process::exit(0);
}

/// Brings a running instance to the front. Returns false when there is none or it is hung.
pub fn activate_existing() -> bool {
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), wide(TITLE).as_ptr());
        if hwnd.is_null() {
            return false;
        }
        let mut result = 0;
        if SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 2_000, &mut result) == 0 {
            return false;
        }
        ShowWindow(hwnd, SW_SHOW);
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
        true
    }
}

pub fn run() -> eframe::Result<()> {
    let settings = state::settings();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            // Empty icon = eframe skips its own logo; the exe's icon resource is applied on the first frame.
            .with_icon(std::sync::Arc::new(egui::IconData::default()))
            // Height is fitted to the content every frame (see `fit_window`); width is fixed.
            .with_inner_size([WINDOW_WIDTH, 470.0])
            .with_resizable(false)
            // No native title bar or frame: the whole window is drawn by the app (see `title_bar`).
            .with_decorations(false)
            .with_visible(!settings.start_minimized)
            .with_window_level(window_level(settings.always_on_top)),
        // OpenGL flickers on hybrid-GPU laptops; Direct3D 12 on the power-saving GPU is stable and light.
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            supported_backends: eframe::wgpu::Backends::DX12,
            power_preference: eframe::wgpu::PowerPreference::LowPower,
            ..Default::default()
        },
        centered: true,
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

fn window_level(always_on_top: bool) -> WindowLevel {
    if always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }
}

fn zoom(font_size: f32) -> f32 {
    font_size.clamp(12.0, 18.0) / 14.0
}

fn color32(argb: u32) -> Color32 {
    let [a, r, g, b] = argb.to_be_bytes();
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn argb(color: Color32) -> u32 {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    u32::from_be_bytes([a, r, g, b])
}

/// Rounded corners (Windows 11) and the system drop shadow for the borderless window.
fn style_window(hwnd: HWND) {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: i32 = 2;
    // A 1px extended frame makes DWM draw its shadow around a window without a native frame.
    let margins = MARGINS { cxLeftWidth: 1, cxRightWidth: 1, cyTopHeight: 1, cyBottomHeight: 1 };
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND as *const i32 as _, 4);
        DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

/// The app's own title bar: drag it to move the window; page content on the left,
/// minimize and close (to the tray) on the right.
fn title_bar<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let rect = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), TITLE_BAR_HEIGHT));
    // Registered before the content, so buttons on the bar still get their clicks.
    let bar = ui.interact(rect, ui.id().with("title-bar"), Sense::click_and_drag());
    if bar.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)), |ui| {
        if theme::window_button(ui, true, &tc("Close")).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if theme::window_button(ui, false, &tc("Minimize")).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        ui.add_space(SPACE_1);
        ui.with_layout(Layout::left_to_right(Align::Center), content).inner
    })
    .inner
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Settings,
}

struct App {
    /// Working copy edited by the widgets; applied at the end of each frame.
    settings: Settings,
    page: Page,
    processes: Vec<String>,
    new_process: String,
    confirm_reset: bool,
    save_at: Option<Instant>,
    icon_applied: bool,
    /// Tallest the window may get (points), from the monitor work area.
    max_inner_height: f32,
    clamp_frames: u8,
    /// (original top, top after moving up) while the window is shifted to fit on screen.
    moved: Option<(i32, i32)>,
    /// After a page switch: frames left in which the new page is laid out but not painted.
    settling: u8,
    /// Height the new page needs, measured while settling.
    target_height: Option<f32>,
    /// Process has admin rights (checked once at startup).
    elevated: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let state = state::get();
        let _ = state.ui.set(cc.egui_ctx.clone());
        if let Ok(handle) = cc.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = win32.hwnd.get() as HWND;
                state.window.store(hwnd as isize, Ordering::SeqCst);
                style_window(hwnd);
            }
        }

        let settings = state::settings();
        theme::install(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(zoom(settings.font_size));
        tray::spawn();
        // Startup touches fonts, GPU setup and settings once; give those pages back to Windows.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(3));
            system::release_memory();
        });

        Self { settings, page: Page::Home, processes: Vec::new(), new_process: String::new(), confirm_reset: false, save_at: None, icon_applied: false, max_inner_height: 720.0, clamp_frames: 0, moved: None, elevated: system::is_elevated(), settling: 0, target_height: None }
    }

    /// Applies side effects of changed settings now; the registry write is debounced.
    fn apply(&mut self, ctx: &egui::Context) {
        if let Some(at) = self.save_at {
            let now = Instant::now();
            if now >= at {
                self.save_at = None;
                self.settings.save();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }

        // Compared under the lock: cloning the settings (and exclusion list) every frame is wasted work.
        if *lock(&state::get().settings) == self.settings {
            return;
        }
        let old = state::settings();
        let new = self.settings.clone();
        *lock(&state::get().settings) = new.clone();
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        ctx.request_repaint_after(SAVE_DELAY);

        if old.always_on_top != new.always_on_top {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(window_level(new.always_on_top)));
        }
        if old.font_size != new.font_size {
            ctx.set_zoom_factor(zoom(new.font_size));
        }
        if (old.use_hotkey, old.optimization_key, old.optimization_modifiers)
            != (new.use_hotkey, new.optimization_key, new.optimization_modifiers)
        {
            tray::refresh_hotkey();
        }
        tray::refresh();

        let startup_changed = old.run_on_startup != new.run_on_startup;
        let shortcut_changed = old.create_start_menu_shortcut != new.create_start_menu_shortcut;
        if startup_changed || shortcut_changed {
            // schtasks/PowerShell are slow; never block the UI on them.
            std::thread::spawn(move || {
                if startup_changed {
                    system::run_on_startup(new.run_on_startup);
                }
                if shortcut_changed {
                    system::start_menu_shortcut(new.create_start_menu_shortcut);
                }
            });
        }
    }

    /// Resizes the window to the content height (like the C# app's SizeToContent).
    fn fit_window(&mut self, ctx: &egui::Context, desired: f32) {
        let desired = desired.min(self.max_inner_height).ceil();
        let current = ctx.screen_rect().height();
        // 1 point tolerance avoids resize loops from sub-pixel rounding.
        if (desired - current).abs() > 1.0 {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(WINDOW_WIDTH, desired)));
            if desired > current {
                self.clamp_frames = CLAMP_FRAMES;
            } else if let Some((original_top, moved_top)) = self.moved.take() {
                // Shrinking back: return to where the window was before it had to move up,
                // unless the user dragged it since.
                move_top_if_at(window(), moved_top, original_top);
            }
        }
        if self.clamp_frames > 0 {
            self.clamp_frames -= 1;
            if let Some((original_top, moved_top)) = keep_in_work_area(window()) {
                let original_top = self.moved.map_or(original_top, |(first, _)| first);
                self.moved = Some((original_top, moved_top));
            }
            ctx.request_repaint();
        }
    }

    /// Switches page; the next frames resize the window before the new page is painted.
    fn go(&mut self, page: Page) {
        if self.page != page {
            self.page = page;
            // Upper bound on hidden frames (a slow resize can take several), so a window that cannot
            // reach the size still shows content.
            self.settling = 10;
            self.target_height = None;
        }
    }

    // ---- Home --------------------------------------------------------------------------------

    /// Returns the page's natural height.
    fn home(&mut self, ui: &mut egui::Ui) -> f32 {
        let settings = title_bar(ui, |ui| {
            ui.heading(TITLE);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button(tc("Settings")).clicked()).inner
        });
        if settings {
            self.go(Page::Settings);
        }
        ui.add_space(SPACE_3);

        if !self.elevated {
            self.admin_notice(ui);
            ui.add_space(SPACE_3);
        }

        let memory = *lock(&state::get().memory);
        let physical = memory.physical;
        let color = theme::usage_color(physical.used_percentage, self.settings.tray_icon_warning_level, self.settings.tray_icon_danger_level);
        theme::card(ui, |ui| {
            ui.label(RichText::new(tc("PhysicalMemory")).font(theme::semibold(14.0)));
            ui.add_space(SPACE_2);
            ui.horizontal(|ui| {
                theme::gauge(ui, physical.used_percentage, color, &tc("Used"), 132.0);
                ui.add_space(SPACE_6);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 132.0),
                    Layout::top_down(Align::Min).with_main_align(Align::Center),
                    |ui| {
                        egui::Grid::new("physical-stats").num_columns(2).spacing([SPACE_4, SPACE_2]).show(ui, |ui| {
                            for (label, bytes) in [("Used", physical.used()), ("Free", physical.free), ("Total", physical.total)] {
                                ui.label(muted(tc(label)));
                                ui.label(RichText::new(format_size(bytes)).font(theme::semibold(15.0)));
                                ui.end_row();
                            }
                        });
                    },
                );
            });
        });

        if self.settings.show_virtual_memory {
            ui.add_space(SPACE_3);
            let virtual_memory = memory.virtual_memory;
            theme::card(ui, |ui| {
                row(ui, &tc("VirtualMemory"), |ui| {
                    ui.label(muted(format!(
                        "{} / {} ({}%)",
                        format_size(virtual_memory.used()),
                        format_size(virtual_memory.total),
                        virtual_memory.used_percentage
                    )));
                });
                theme::bar(
                    ui,
                    virtual_memory.used_percentage as f32 / 100.0,
                    theme::usage_color(virtual_memory.used_percentage, self.settings.tray_icon_warning_level, self.settings.tray_icon_danger_level),
                );
            });
        }

        ui.add_space(SPACE_4);
        if state::is_busy() {
            let progress = lock(&state::get().progress);
            theme::progress_button(
                ui,
                progress.value as f32 / progress.total.max(1) as f32,
                &format!("{} {}", tc("Optimizing"), progress.step),
                &format!(
                    "{}/{} · {:.1} s",
                    progress.value.min(progress.total),
                    progress.total,
                    progress.started.elapsed().as_secs_f32()
                ),
            );
        } else if theme::primary_button(ui, &tc("Optimize"), self.settings.memory_areas != 0).clicked() {
            state::optimize_async(Reason::Manual);
        }

        ui.add_space(SPACE_3);
        ui.vertical_centered(|ui| {
            match *lock(&state::get().last) {
                Some(last) => {
                    let freed = capitalize(&tf("Freed", format_size(last.freed)));
                    ui.label(muted(format!("{freed} · {}", format_ago(last.at.elapsed().as_secs()))));
                    if last.failed > 0 {
                        // Details (including timeouts) are in the Windows Event Log.
                        ui.label(RichText::new(tf("AreasFailed", last.failed)).color(theme::WARNING).small());
                    }
                }
                None => {
                    ui.label(muted(tc("NotOptimizedYet")));
                }
            }

            let summary = auto_summary(&self.settings);
            let link = ui.add(egui::Label::new(muted(summary).small()).sense(Sense::click()));
            if link.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.go(Page::Settings);
            }
        });
        ui.min_rect().height()
    }

    /// Shown when running without admin rights: most memory areas would fail.
    fn admin_notice(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, |ui| {
            ui.label(RichText::new(tc("AdminRequiredTitle")).font(theme::semibold(14.0)).color(theme::WARNING));
            ui.label(muted(tc("AdminRequiredMessage")));
            ui.add_space(SPACE_2);
            // If the UAC prompt is declined, keep running and keep the notice.
            if ui.button(tc("RestartAsAdministrator")).clicked() && system::restart_elevated() {
                exit();
            }
        });
    }

    // ---- Settings ----------------------------------------------------------------------------

    /// Returns the page's natural height (header + full scroll content, capped to the screen).
    fn settings_page(&mut self, ui: &mut egui::Ui) -> f32 {
        let back = title_bar(ui, |ui| {
            let clicked = ui.button(tc("Back")).clicked();
            ui.heading(tc("Settings"));
            clicked
        });
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape) && !self.confirm_reset) {
            self.go(Page::Home);
        }
        ui.add_space(SPACE_2);

        // Grow with the content up to the screen height, then scroll.
        let max_scroll = (self.max_inner_height - PANEL_MARGIN.sum().y - ui.min_rect().height()).max(160.0);
        let header_height = ui.min_rect().height();
        let scroll = egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(max_scroll).show(ui, |ui| {
            section_title(ui, &tc("AutoOptimization"));
            theme::card(ui, |ui| self.auto_section(ui));
            section_title(ui, &tc("General"));
            theme::card(ui, |ui| self.general_section(ui));
            section_title(ui, &tc("MemoryAreas"));
            theme::card(ui, |ui| self.areas_section(ui));
            section_title(ui, &tc("OptimizationHotkey"));
            theme::card(ui, |ui| self.hotkey_section(ui));
            section_title(ui, &tc("TrayIcon"));
            theme::card(ui, |ui| self.tray_section(ui));
            section_title(ui, &tc("ProcessExclusionList"));
            theme::card(ui, |ui| self.exclusion_section(ui));
            section_title(ui, &tc("About"));
            theme::card(ui, |ui| self.about_section(ui));
            ui.add_space(SPACE_4);
        });
        // The scroll area is capped by the current window, so use its content size to know how tall to grow.
        header_height + ui.spacing().item_spacing.y + scroll.content_size.y.min(max_scroll)
    }

    fn auto_section(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings;
        let mut every = s.auto_optimization_interval_minutes > 0;
        if toggle_row(ui, &tc("OptimizeEvery"), &mut every) {
            s.auto_optimization_interval_minutes = if every { DEFAULT_INTERVAL_MINUTES } else { 0 };
        }
        if every {
            full_width_slider(
                ui,
                egui::Slider::new(&mut s.auto_optimization_interval_minutes, 5..=1440)
                    .logarithmic(true)
                    .custom_formatter(|v, _| format_minutes(v.round() as u32)),
            );
            ui.label(muted(tc("OptimizeEveryNote")).small());
        }
        ui.separator();
        let mut low = s.auto_optimization_memory_usage > 0;
        if toggle_row(ui, &tc("OptimizeWhenFreeMemoryIsBelow"), &mut low) {
            s.auto_optimization_memory_usage = if low { DEFAULT_LOW_MEMORY_PERCENT } else { 0 };
        }
        if low {
            full_width_slider(ui, egui::Slider::new(&mut s.auto_optimization_memory_usage, 1..=99).suffix("%"));
            ui.label(muted(tc("LowMemoryNote")).small());
        }
        ui.separator();
        let mut keep_clear = s.standby_clean_interval_minutes > 0;
        if toggle_row(ui, &tc("KeepStandbyListClear"), &mut keep_clear) {
            s.standby_clean_interval_minutes = if keep_clear { DEFAULT_STANDBY_MINUTES } else { 0 };
        }
        if keep_clear {
            full_width_slider(
                ui,
                egui::Slider::new(&mut s.standby_clean_interval_minutes, 1..=60)
                    .custom_formatter(|v, _| format_minutes(v.round() as u32)),
            );
            ui.label(muted(tc("KeepStandbyListClearNote")).small());
        }
    }

    fn general_section(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings;
        toggle_row(ui, &tc("RunOnStartup"), &mut s.run_on_startup);
        toggle_row(ui, &tc("StartMinimized"), &mut s.start_minimized);
        toggle_row(ui, &tc("CloseAfterOptimization"), &mut s.close_after_optimization);
        toggle_row(ui, &tc("ShowOptimizationNotifications"), &mut s.show_optimization_notifications);
        toggle_row(ui, &tc("ShowVirtualMemory"), &mut s.show_virtual_memory);
        toggle_row(ui, &tc("AlwaysOnTop"), &mut s.always_on_top);
        let mut low_priority = s.run_on_priority == Priority::Low;
        if toggle_row(ui, &tc("RunOnLowPriority"), &mut low_priority) {
            s.run_on_priority = if low_priority { Priority::Low } else { Priority::Normal };
        }
        toggle_row(ui, &tc("CreateStartMenuShortcut"), &mut s.create_start_menu_shortcut);
        row(ui, &tc("TextSize"), |ui| {
            ui.add(egui::Slider::new(&mut s.font_size, 12.0..=18.0).step_by(1.0).show_value(false));
        });
    }

    fn areas_section(&mut self, ui: &mut egui::Ui) {
        let areas = &mut self.settings.memory_areas;
        for (flag, key) in AREAS {
            let mut on = *areas & flag != 0;
            if toggle_row(ui, &tc(key), &mut on) {
                if on {
                    *areas |= flag;
                    // The two standby list modes are mutually exclusive.
                    match flag {
                        STANDBY_LIST => *areas &= !STANDBY_LIST_LOW_PRIORITY,
                        STANDBY_LIST_LOW_PRIORITY => *areas &= !STANDBY_LIST,
                        _ => {}
                    }
                } else {
                    *areas &= !flag;
                }
            }
        }
    }

    fn hotkey_section(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings;
        let label = s.hotkey_text();
        toggle_row(ui, &label, &mut s.use_hotkey);
        if !s.use_hotkey {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (flag, name) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
                let on = s.optimization_modifiers & flag != 0;
                // At least one modifier, so the hotkey never swallows a plain key.
                if ui.selectable_label(on, name).clicked() && s.optimization_modifiers ^ flag != 0 {
                    s.optimization_modifiers ^= flag;
                }
            }
            egui::ComboBox::from_id_salt("hotkey-key")
                .selected_text(wpf_key_name(s.optimization_key))
                .width(72.0)
                .show_ui(ui, |ui| {
                    for key in hotkey_keys() {
                        ui.selectable_value(&mut s.optimization_key, key, wpf_key_name(key));
                    }
                });
        });
        if !state::get().hotkey_valid.load(Ordering::SeqCst) {
            ui.colored_label(theme::DANGER, tf("HotkeyIsInUseByOperatingSystem", s.hotkey_text()));
        }
    }

    fn tray_section(&mut self, ui: &mut egui::Ui) {
        let s = &mut self.settings;
        toggle_row(ui, &tc("ShowMemoryUsage"), &mut s.tray_icon_show_memory_usage);
        toggle_row(ui, &tc("OptimizeOnMiddleMouseClick"), &mut s.tray_icon_optimize_on_middle_mouse_click);
        if !s.tray_icon_show_memory_usage {
            return;
        }
        toggle_row(ui, &tc("UseTransparentBackground"), &mut s.tray_icon_use_transparent_background);
        ui.separator();
        color_row(ui, &tc("Background"), &mut s.tray_icon_background_color, None);
        color_row(ui, &tc("Text"), &mut s.tray_icon_text_color, None);
        color_row(ui, &tc("WarningLevel"), &mut s.tray_icon_warning_color, Some(&mut s.tray_icon_warning_level));
        color_row(ui, &tc("DangerLevel"), &mut s.tray_icon_danger_color, Some(&mut s.tray_icon_danger_level));
        color_row(ui, &tc("Optimizing"), &mut s.tray_icon_optimizing_color, None);
    }

    fn exclusion_section(&mut self, ui: &mut egui::Ui) {
        let mut add = None;
        ui.horizontal(|ui| {
            let add_width = 64.0;
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.new_process)
                    .hint_text(tc("SearchProcess"))
                    .desired_width(ui.available_width() - add_width - SPACE_2),
            );
            // Running processes are read when the field gets focus, not every frame.
            if search.gained_focus() {
                self.processes = running_processes(&self.settings);
            }
            let typed = normalize_process_name(&self.new_process);
            let button = egui::Button::new(tc("Add")).min_size(egui::vec2(add_width, 28.0));
            let entered = search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(!typed.is_empty(), button).clicked() || entered) && !typed.is_empty() {
                add = Some(typed);
            }
        });

        let query = normalize_process_name(&self.new_process);
        let matches: Vec<&String> = self
            .processes
            .iter()
            .filter(|name| name.contains(&query) && !self.settings.process_exclusion_list.contains(*name))
            .collect();
        // Suggestions open once the field is focused and close after adding; clicking one adds it.
        if !matches.is_empty() {
            ui.add_space(SPACE_2);
            egui::ScrollArea::vertical().id_salt("process-matches").max_height(160.0).show(ui, |ui| {
                for name in matches {
                    let item = ui.add_sized([ui.available_width(), 28.0], egui::SelectableLabel::new(false, name.as_str()));
                    if item.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        add = Some(name.clone());
                    }
                }
            });
        }
        if let Some(name) = add {
            self.settings.process_exclusion_list.insert(name);
            self.new_process.clear();
            self.processes.clear();
        }
        ui.add_space(SPACE_2);

        if self.settings.process_exclusion_list.is_empty() {
            ui.label(muted(tc("NoExcludedProcesses")));
            return;
        }
        let mut remove = None;
        for name in &self.settings.process_exclusion_list {
            row(ui, name, |ui| {
                if ui.small_button(tc("Remove")).clicked() {
                    remove = Some(name.clone());
                }
            });
        }
        if let Some(name) = remove {
            self.settings.process_exclusion_list.remove(&name);
        }
    }

    fn about_section(&mut self, ui: &mut egui::Ui) {
        row(ui, TITLE, |ui| {
            ui.label(muted(format!("v{}", env!("CARGO_PKG_VERSION"))));
        });
        row(ui, &tc("Author"), |ui| {
            let author = format!("{} {}", env!("CARGO_PKG_AUTHORS"), egui::special_emojis::GITHUB);
            let link = ui.add(egui::Label::new(author).sense(Sense::click()));
            if link.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                system::open_url(REPOSITORY_URL);
            }
        });
        ui.horizontal(|ui| {
            if ui.button(tc("ProjectPage")).clicked() {
                system::open_url(REPOSITORY_URL);
            }
            if ui.button(RichText::new(tc("ResetToDefaults")).color(theme::DANGER)).clicked() {
                self.confirm_reset = true;
            }
        });
    }

    fn reset_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_reset {
            return;
        }
        if theme::backdrop(ctx) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.confirm_reset = false;
            return;
        }
        egui::Window::new(tc("Reset"))
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([300.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(tc("ResetToDefaults")).font(theme::semibold(16.0)));
                ui.add_space(SPACE_2);
                ui.label(tc("ResetConfirmation"));
                ui.add_space(SPACE_4);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let yes = ui.button(RichText::new(tc("Reset")).color(theme::DANGER));
                    let no = ui.button(tc("No"));
                    if no.clicked() {
                        self.confirm_reset = false;
                    }
                    if yes.clicked() {
                        self.settings = self.settings.defaults_keeping_language();
                        self.confirm_reset = false;
                    }
                    // Safe default focus: the non-destructive choice.
                    if !ui.ctx().memory(|m| m.focused().is_some()) {
                        no.request_focus();
                    }
                });
            });
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe installs its own window icon during startup, so ours goes on after the first frame.
        if !self.icon_applied {
            self.icon_applied = true;
            set_window_icon(window());
            if !self.settings.always_on_top {
                clear_topmost(window());
            }
        }
        // Closing the window (title bar, Alt+F4, taskbar) keeps the app running in the tray; Exit is in the tray menu.
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            hide_window();
        }

        // Space optimizes whenever the window has keyboard focus. On Home it is consumed before the
        // widgets run, so a focused button cannot swallow it; on Settings a focused toggle or text field keeps it.
        let space_free = !self.confirm_reset && (self.page == Page::Home || ctx.memory(|m| m.focused().is_none()));
        if space_free && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) && self.settings.memory_areas != 0 {
            state::optimize_async(Reason::Manual);
        }

        self.max_inner_height = max_inner_height(ctx);
        let rendered = self.page;
        let content_height = egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG).inner_margin(PANEL_MARGIN))
            .show(ctx, |ui| {
                // Right after a page switch the window still has the old height. Painting the new page
                // now would be shown stretched while Windows resizes the window, so it is only laid out
                // (to measure it) until the window has reached the new height.
                let current = ui.ctx().screen_rect().height();
                let waiting = self.settling > 0 && self.target_height.is_none_or(|target| (target - current).abs() > 1.0);
                let builder = if waiting { egui::UiBuilder::new().invisible() } else { egui::UiBuilder::new() };
                // Measured inside a child block: the panel itself always reports the full window rect.
                ui.scope_builder(builder, |ui| match self.page {
                    Page::Home => self.home(ui),
                    Page::Settings => self.settings_page(ui),
                })
                .inner
            })
            .inner;
        let desired = (content_height + PANEL_MARGIN.sum().y).min(self.max_inner_height).ceil();
        if self.page != rendered {
            // Switched during this frame: `desired` is the old page's height. Recording it as the target
            // made the next frame paint the new page at the old size, which Windows then stretched.
            ctx.request_repaint();
        } else {
            if self.settling > 0 {
                self.settling -= 1;
                self.target_height = Some(desired);
                // Keep frames coming until the page is painted at its final size.
                ctx.request_repaint();
            }
            self.fit_window(ctx, desired);
        }

        self.reset_dialog(ctx);
        self.apply(ctx);
    }
}

/// Usable monitor height for the window's client area, in points.
fn max_inner_height(ctx: &egui::Context) -> f32 {
    // No native title bar or borders; keep a small gap from the work area edges.
    const FRAME_ALLOWANCE: f32 = 16.0;
    work_area(window())
        .map(|work| (work.bottom - work.top) as f32 / ctx.pixels_per_point() - FRAME_ALLOWANCE)
        .unwrap_or(720.0)
        .max(320.0)
}

fn work_area(hwnd: HWND) -> Option<RECT> {
    if hwnd.is_null() {
        return None;
    }
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork)
    }
}

/// Moves the window up when growing pushed its bottom below the work area.
/// Returns `(old_top, new_top)` when it moved the window.
fn keep_in_work_area(hwnd: HWND) -> Option<(i32, i32)> {
    let work = work_area(hwnd)?;
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 || rect.bottom <= work.bottom {
            return None;
        }
        let top = (work.bottom - (rect.bottom - rect.top)).max(work.top);
        SetWindowPos(hwnd, std::ptr::null_mut(), rect.left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        Some((rect.top, top))
    }
}

/// Moves the window's top edge to `top` only if it is still at `expected` (not dragged by the user).
fn move_top_if_at(hwnd: HWND, expected: i32, top: i32) {
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) != 0 && rect.top == expected {
            SetWindowPos(hwnd, std::ptr::null_mut(), rect.left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

/// Drops any stale "topmost" flag so clicking another window sends this one behind it.
fn clear_topmost(hwnd: HWND) {
    const HWND_NOTOPMOST: HWND = -2isize as HWND;
    if !hwnd.is_null() {
        unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }
}

fn set_window_icon(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let icon = tray::app_icon() as isize;
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon);
    }
}

fn auto_summary(settings: &Settings) -> String {
    let mut parts = Vec::new();
    if settings.auto_optimization_interval_minutes > 0 {
        parts.push(tf("AutoEvery", format_minutes(settings.auto_optimization_interval_minutes)));
    }
    if settings.auto_optimization_memory_usage > 0 {
        parts.push(tf("AutoBelow", settings.auto_optimization_memory_usage));
    }
    if settings.standby_clean_interval_minutes > 0 {
        parts.push(tf("AutoStandby", format_minutes(settings.standby_clean_interval_minutes)));
    }
    if parts.is_empty() {
        tc("AutoOptimizationOff")
    } else {
        format!("{}: {}", tc("AutoOptimization"), parts.join(" · "))
    }
}

fn full_width_slider(ui: &mut egui::Ui, slider: egui::Slider<'_>) {
    // Leave room for the value text drawn to the right of the slider.
    ui.spacing_mut().slider_width = (ui.available_width() - 96.0).max(80.0);
    ui.add(slider);
}

fn color_row(ui: &mut egui::Ui, label: &str, color: &mut u32, level: Option<&mut u32>) {
    row(ui, label, |ui| {
        let mut value = color32(*color);
        if ui.color_edit_button_srgba(&mut value).changed() {
            *color = argb(value);
        }
        if let Some(level) = level {
            // Right-to-left row: value label sits between the slider and the swatch.
            ui.label(muted(format!("{level}%")));
            ui.add(egui::Slider::new(level, 1..=100).show_value(false));
        }
    });
}

fn running_processes(settings: &Settings) -> Vec<String> {
    let mut names: Vec<String> = system::processes()
        .into_iter()
        .map(|(_, name)| normalize_process_name(&name))
        .filter(|name| !name.is_empty() && !settings.process_exclusion_list.contains(name))
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_convert_both_ways() {
        let original = 0xFFB8_860B;
        assert_eq!(argb(color32(original)), original);
        assert_eq!(color32(0xFF00_6400), Color32::from_rgb(0, 100, 0));
    }

    #[test]
    fn auto_summary_reads_naturally() {
        let mut settings = Settings::default();
        assert_eq!(auto_summary(&settings), "Auto optimization is off");
        settings.auto_optimization_interval_minutes = 90;
        settings.auto_optimization_memory_usage = 10;
        assert_eq!(auto_summary(&settings), "Auto optimization: every 1 h 30 min · below 10% free");
    }
}
