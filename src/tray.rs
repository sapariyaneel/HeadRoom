//! Notification-area icon on its own thread with a Win32 message loop.
//! It also owns the global hotkey and the memory/auto-optimization timers,
//! so they keep running while the main window is hidden.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::memory::{Memory, Reason};
use crate::settings::{wpf_key_to_vk, Settings};
use crate::state::{self, lock, AutoOptimizer};
use crate::system::wide;
use crate::text::{tc, tf};
use crate::{app, log, TITLE};

const WM_TRAY: u32 = WM_APP + 1;
const WM_TRAY_NOTIFY: u32 = WM_APP + 2;
const WM_TRAY_REFRESH: u32 = WM_APP + 3;
const WM_TRAY_HOTKEY: u32 = WM_APP + 4;

const TIMER_MEMORY: usize = 1;
const TIMER_AUTO: usize = 2;
const HOTKEY_ID: i32 = 1;
const MENU_OPTIMIZE: usize = 1;
const MENU_EXIT: usize = 2;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AUTO: OnceLock<Mutex<AutoOptimizer>> = OnceLock::new();
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
static CUSTOM_ICON: Mutex<isize> = Mutex::new(0);

fn hwnd() -> HWND {
    state::get().tray.load(Ordering::SeqCst) as HWND
}

fn post(message: u32) {
    let hwnd = hwnd();
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, message, 0, 0) };
    }
}

/// Shows a balloon notification (no-op without a tray, e.g. in service mode).
pub fn notify(message: &str) {
    if hwnd().is_null() {
        return;
    }
    lock(&PENDING).push(message.to_string());
    post(WM_TRAY_NOTIFY);
}

/// Redraws icon and tooltip (call after settings or busy state change).
pub fn refresh() {
    post(WM_TRAY_REFRESH);
}

/// Re-registers the hotkey from current settings.
pub fn refresh_hotkey() {
    post(WM_TRAY_HOTKEY);
}

/// Removes the icon. Called directly (not via the tray thread) so exit works even if that thread is busy.
pub fn remove() {
    let hwnd = hwnd();
    if !hwnd.is_null() {
        unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd)) };
    }
}

pub fn spawn() {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = wide("HeadroomTray");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
        AUTO.get_or_init(|| Mutex::new(AutoOptimizer::new(Instant::now())));

        // Hidden top-level window (not message-only) so it receives TaskbarCreated and power broadcasts.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        state::get().tray.store(hwnd as isize, Ordering::SeqCst);
        let _ = ready_tx.send(());
        if hwnd.is_null() {
            log::error(&crate::system::last_error());
            return;
        }

        add_icon(hwnd);
        register_hotkey(hwnd, false);
        SetTimer(hwnd, TIMER_MEMORY, 5_000, None);
        SetTimer(hwnd, TIMER_AUTO, 15_000, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let _ = ready_rx.recv();
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data
}

fn copy_wide(target: &mut [u16], text: &str) {
    let source: Vec<u16> = text.encode_utf16().take(target.len() - 1).collect();
    target[..source.len()].copy_from_slice(&source);
    target[source.len()] = 0;
}

fn add_icon(hwnd: HWND) {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_MESSAGE;
    data.uCallbackMessage = WM_TRAY;
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    update_icon_with(hwnd, true);
}

pub fn app_icon() -> HICON {
    unsafe { LoadIconW(GetModuleHandleW(std::ptr::null()), 1 as _) }
}

/// What the icon currently shows; Explorer is only touched when this changes (avoids tray flicker).
/// (tooltip, Some((percent, background, text, transparent)) when drawing usage)
type IconLook = (String, Option<(u32, u32, u32, bool)>);
static SHOWN: Mutex<Option<IconLook>> = Mutex::new(None);

fn update_icon(hwnd: HWND) {
    update_icon_with(hwnd, false);
}

fn update_icon_with(hwnd: HWND, force: bool) {
    let memory = *lock(&state::get().memory);
    let settings = state::settings();
    let busy = state::is_busy();

    let tip = if busy {
        format!("{TITLE}\n{}...", tc("Optimizing"))
    } else {
        format!("{TITLE}\n{}: {}%", tc("MemoryUsage"), memory.physical.used_percentage)
    };
    let used = memory.physical.used_percentage;
    let look = settings.tray_icon_show_memory_usage.then(|| {
        (used.min(99), level_color(&settings, used, busy), settings.tray_icon_text_color, settings.tray_icon_use_transparent_background)
    });
    let shown = (tip, look);
    {
        let mut last = lock(&SHOWN);
        if !force && last.as_ref() == Some(&shown) {
            return;
        }
        *last = Some(shown.clone());
    }

    let mut data = icon_data(hwnd);
    data.uFlags = NIF_ICON | NIF_TIP;
    copy_wide(&mut data.szTip, &shown.0);

    let custom = if look.is_some() { usage_icon(&settings, &memory, busy) } else { std::ptr::null_mut() };
    data.hIcon = if custom.is_null() { app_icon() } else { custom };
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };

    // Destroy the previous generated icon only after the shell has the new one.
    let previous = std::mem::replace(&mut *lock(&CUSTOM_ICON), custom as isize);
    if previous != 0 {
        unsafe { DestroyIcon(previous as HICON) };
    }
}

fn show_balloon(hwnd: HWND) {
    let messages: Vec<String> = std::mem::take(&mut *lock(&PENDING));
    for message in messages {
        let mut data = icon_data(hwnd);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO;
        copy_wide(&mut data.szInfo, &message);
        copy_wide(&mut data.szInfoTitle, TITLE);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

fn register_hotkey(hwnd: HWND, notify_failure: bool) {
    let settings = state::settings();
    unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
    if !settings.use_hotkey {
        state::get().hotkey_valid.store(true, Ordering::SeqCst);
        return;
    }
    let registered = wpf_key_to_vk(settings.optimization_key).is_some_and(|vk| unsafe {
        RegisterHotKey(hwnd, HOTKEY_ID, settings.optimization_modifiers | MOD_NOREPEAT, vk) != 0
    });
    state::get().hotkey_valid.store(registered, Ordering::SeqCst);
    if !registered && notify_failure {
        let message = tf("HotkeyIsInUseByOperatingSystem", settings.hotkey_text());
        log::warning(&message);
        notify(&message);
    }
    state::repaint();
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        let optimize = wide(&tc("Optimize"));
        let exit = wide(&tc("Exit"));
        let optimize_flags = if state::is_busy() { MF_STRING | MF_GRAYED } else { MF_STRING };
        AppendMenuW(menu, optimize_flags, MENU_OPTIMIZE, optimize.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, MENU_EXIT, exit.as_ptr());

        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // Required so the menu closes when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match command as usize {
            MENU_OPTIMIZE => state::optimize_async(Reason::Manual),
            MENU_EXIT => app::exit(),
            _ => {}
        }
    }
}

fn on_auto_timer() {
    if let Some(auto) = AUTO.get() {
        lock(auto).tick(&state::settings());
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP => app::toggle_window(),
                WM_MBUTTONUP if state::settings().tray_icon_optimize_on_middle_mouse_click => {
                    state::optimize_async(Reason::Manual)
                }
                WM_RBUTTONUP => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_TRAY_NOTIFY => {
            show_balloon(hwnd);
            0
        }
        WM_TRAY_REFRESH => {
            update_icon(hwnd);
            0
        }
        WM_TRAY_HOTKEY => {
            register_hotkey(hwnd, true);
            0
        }
        WM_HOTKEY => {
            state::optimize_async(Reason::Manual);
            0
        }
        WM_TIMER => {
            match wparam {
                TIMER_MEMORY if !state::is_busy() => {
                    state::refresh_memory();
                    update_icon(hwnd);
                    state::repaint();
                }
                TIMER_AUTO => on_auto_timer(),
                _ => {}
            }
            0
        }
        WM_POWERBROADCAST => {
            if wparam == PBT_APMRESUMEAUTOMATIC {
                register_hotkey(hwnd, false);
                state::refresh_memory();
                update_icon(hwnd);
            }
            1
        }
        WM_CLOSE => {
            Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            state::get().tray.store(0, Ordering::SeqCst);
            PostQuitMessage(0);
            0
        }
        _ if Some(&message) == TASKBAR_CREATED.get() => {
            add_icon(hwnd); // Explorer restarted
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

// ---- memory usage icon -------------------------------------------------------

const ICON_SIZE: usize = 16;

/// 5x7 digit glyphs, one byte per row (low 5 bits, MSB on the left).
const DIGITS: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

/// Background/level color like the C# app: optimizing > danger > warning > normal.
fn level_color(settings: &Settings, used_percentage: u32, busy: bool) -> u32 {
    if busy {
        settings.tray_icon_optimizing_color
    } else if used_percentage >= settings.tray_icon_danger_level {
        settings.tray_icon_danger_color
    } else if used_percentage >= settings.tray_icon_warning_level {
        settings.tray_icon_warning_color
    } else {
        settings.tray_icon_background_color
    }
}

/// ARGB pixels (row-major, top-down) showing the used percentage as two digits.
fn usage_pixels(percentage: u32, background: Option<u32>, text: u32) -> [u32; ICON_SIZE * ICON_SIZE] {
    let mut pixels = [0u32; ICON_SIZE * ICON_SIZE];
    if let Some(color) = background {
        for y in 0..ICON_SIZE {
            for x in 0..ICON_SIZE {
                // Rounded corners: skip a 3-pixel triangle in each corner.
                let dx = x.min(ICON_SIZE - 1 - x);
                let dy = y.min(ICON_SIZE - 1 - y);
                if dx + dy >= 2 {
                    pixels[y * ICON_SIZE + x] = color;
                }
            }
        }
    }
    let value = percentage.min(99);
    for (index, digit) in [value / 10, value % 10].into_iter().enumerate() {
        let left = 2 + index * 7;
        for (row, bits) in DIGITS[digit as usize].iter().enumerate() {
            for column in 0..5 {
                if bits & (0b10000 >> column) != 0 {
                    pixels[(4 + row) * ICON_SIZE + left + column] = text;
                }
            }
        }
    }
    pixels
}

fn usage_icon(settings: &Settings, memory: &Memory, busy: bool) -> HICON {
    let used = memory.physical.used_percentage;
    let level = level_color(settings, used, busy);
    let (background, text) = if settings.tray_icon_use_transparent_background {
        (None, level)
    } else {
        (Some(level), settings.tray_icon_text_color)
    };
    let pixels = usage_pixels(used, background, text);

    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE as i32,
            biHeight: -(ICON_SIZE as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(std::ptr::null_mut(), &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if color.is_null() || bits.is_null() {
            return std::ptr::null_mut();
        }
        // 32bpp DIB pixels are BGRA in memory, which is 0xAARRGGBB as a little-endian u32.
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
        let mask_bits = [0u8; ICON_SIZE * ICON_SIZE / 8];
        let mask = CreateBitmap(ICON_SIZE as i32, ICON_SIZE as i32, 1, 1, mask_bits.as_ptr() as _);
        let icon_info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_colors_follow_thresholds() {
        let s = Settings::default();
        assert_eq!(level_color(&s, 50, false), s.tray_icon_background_color);
        assert_eq!(level_color(&s, 80, false), s.tray_icon_warning_color);
        assert_eq!(level_color(&s, 95, false), s.tray_icon_danger_color);
        assert_eq!(level_color(&s, 95, true), s.tray_icon_optimizing_color);
    }

    #[test]
    fn usage_pixels_draw_digits() {
        let pixels = usage_pixels(100, None, 0xFFFF_FFFF);
        // 100% renders as "99": top row of a 9 is 01110, so column 1 of the first digit is lit.
        assert_eq!(pixels[4 * ICON_SIZE + 3], 0xFFFF_FFFF);
        assert_eq!(pixels[0], 0);
        let filled = usage_pixels(0, Some(0xFF00_0000), 0xFFFF_FFFF);
        assert_eq!(filled[0], 0); // rounded corner
        assert_eq!(filled[ICON_SIZE * 8], 0xFF00_0000);
    }
}
