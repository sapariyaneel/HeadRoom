use std::collections::BTreeSet;

use winreg::enums::{HKEY_LOCAL_MACHINE, REG_DWORD};
use winreg::{RegKey, RegValue};

use crate::log;
use crate::memory::{DEFAULT_AREAS, ALL_AREAS, DISK_AREAS, STANDBY_LIST, STANDBY_LIST_LOW_PRIORITY};
use crate::system::normalize_process_name;

const SETTINGS_KEY: &str = r"SOFTWARE\Headroom";
const EXCLUSION_KEY: &str = r"SOFTWARE\Headroom\ProcessExclusionList";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Low = 0,
    Normal = 1,
    High = 2,
}

// WPF ModifierKeys values; they equal the Win32 MOD_* flags.
pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

/// Colors are stored as 0xAARRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub always_on_top: bool,
    /// Minutes between scheduled optimizations (0 = off).
    pub auto_optimization_interval_minutes: u32,
    pub auto_optimization_memory_usage: u32,
    pub auto_update: bool,
    pub close_after_optimization: bool,
    pub compact_mode: bool,
    pub create_start_menu_shortcut: bool,
    pub font_size: f32,
    pub language: String,
    pub memory_areas: u32,
    /// WPF `Key` enum value (kept for registry compatibility).
    pub optimization_key: u32,
    pub optimization_modifiers: u32,
    pub process_exclusion_list: BTreeSet<String>,
    pub run_on_priority: Priority,
    pub run_on_startup: bool,
    pub show_optimization_notifications: bool,
    /// Minutes between quiet standby list purges (0 = off).
    pub standby_clean_interval_minutes: u32,
    pub show_virtual_memory: bool,
    pub start_minimized: bool,
    pub tray_icon_background_color: u32,
    pub tray_icon_danger_color: u32,
    pub tray_icon_danger_level: u32,
    pub tray_icon_optimize_on_middle_mouse_click: bool,
    pub tray_icon_optimizing_color: u32,
    pub tray_icon_show_memory_usage: bool,
    pub tray_icon_text_color: u32,
    pub tray_icon_use_transparent_background: bool,
    pub tray_icon_warning_color: u32,
    pub tray_icon_warning_level: u32,
    pub use_hotkey: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            always_on_top: false,
            auto_optimization_interval_minutes: 0,
            auto_optimization_memory_usage: 0,
            auto_update: true,
            close_after_optimization: false,
            compact_mode: false,
            create_start_menu_shortcut: true,
            font_size: 14.0,
            language: "en".into(),
            memory_areas: DEFAULT_AREAS,
            optimization_key: WPF_KEY_A + (b'M' - b'A') as u32,
            optimization_modifiers: MOD_CONTROL | MOD_SHIFT,
            process_exclusion_list: BTreeSet::new(),
            run_on_priority: Priority::Low,
            run_on_startup: false,
            show_optimization_notifications: true,
            standby_clean_interval_minutes: 0,
            show_virtual_memory: false,
            start_minimized: false,
            tray_icon_background_color: 0xFF00_6400, // DarkGreen
            tray_icon_danger_color: 0xFF8B_0000,     // DarkRed
            tray_icon_danger_level: 90,
            tray_icon_optimize_on_middle_mouse_click: false,
            tray_icon_optimizing_color: 0xFF69_6969, // DimGray
            tray_icon_show_memory_usage: false,
            tray_icon_text_color: 0xFFFF_FFFF,       // White
            tray_icon_use_transparent_background: false,
            tray_icon_warning_color: 0xFFB8_860B,    // DarkGoldenrod
            tray_icon_warning_level: 80,
            use_hotkey: false,
        }
    }
}

/// Reads a value stored either as REG_DWORD or REG_SZ (the C# app wrote both).
fn read(key: &RegKey, name: &str) -> Option<String> {
    let value: RegValue = key.get_raw_value(name).ok()?;
    match value.vtype {
        REG_DWORD if value.bytes.len() >= 4 => {
            Some(u32::from_le_bytes([value.bytes[0], value.bytes[1], value.bytes[2], value.bytes[3]]).to_string())
        }
        _ => key.get_value::<String, _>(name).ok().map(|s| s.trim().to_string()),
    }
}

fn read_bool(key: &RegKey, name: &str, target: &mut bool) {
    if let Some(v) = read(key, name) {
        match v.to_ascii_lowercase().as_str() {
            "1" | "true" => *target = true,
            "0" | "false" => *target = false,
            _ => {}
        }
    }
}

fn read_number<T: std::str::FromStr>(key: &RegKey, name: &str, target: &mut T) {
    if let Some(v) = read(key, name).and_then(|v| v.parse().ok()) {
        *target = v;
    }
}

fn read_color(key: &RegKey, name: &str, target: &mut u32) {
    if let Some(v) = read(key, name).and_then(|v| parse_color(&v)) {
        *target = v;
    }
}

/// Parses "#AARRGGBB" or "#RRGGBB".
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        8 => Some(value),
        6 => Some(0xFF00_0000 | value),
        _ => None,
    }
}

pub fn format_color(argb: u32) -> String {
    format!("#{argb:08X}")
}

impl Settings {
    pub fn load() -> Self {
        let mut s = Self::default();
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

        if let Ok(key) = hklm.open_subkey(EXCLUSION_KEY) {
            s.process_exclusion_list = key
                .enum_values()
                .filter_map(Result::ok)
                .map(|(name, _)| normalize_process_name(&name))
                .filter(|name| !name.is_empty())
                .collect();
        }

        let Ok(key) = hklm.open_subkey(SETTINGS_KEY) else { return s };
        read_bool(&key, "AlwaysOnTop", &mut s.always_on_top);
        read_number(&key, "AutoOptimizationIntervalMinutes", &mut s.auto_optimization_interval_minutes);
        read_number(&key, "AutoOptimizationMemoryUsage", &mut s.auto_optimization_memory_usage);
        read_bool(&key, "AutoUpdate", &mut s.auto_update);
        read_bool(&key, "CloseAfterOptimization", &mut s.close_after_optimization);
        read_bool(&key, "CompactMode", &mut s.compact_mode);
        read_bool(&key, "CreateStartMenuShortcut", &mut s.create_start_menu_shortcut);
        read_number(&key, "FontSize", &mut s.font_size);
        if let Some(language) = read(&key, "Language").filter(|l| !l.is_empty()) {
            s.language = language;
        }

        let mut areas = s.memory_areas;
        read_number(&key, "MemoryAreas", &mut areas);
        if areas & !ALL_AREAS == 0 {
            if areas & STANDBY_LIST != 0 {
                areas &= !STANDBY_LIST_LOW_PRIORITY;
            }
            // These were on by default before; switch them off once. Saving records that, so a later choice sticks.
            let mut disk_areas_opt_in = false;
            read_bool(&key, "DiskAreasOptIn", &mut disk_areas_opt_in);
            if !disk_areas_opt_in {
                areas &= !DISK_AREAS;
            }
            s.memory_areas = areas;
        }

        let mut hotkey = s.optimization_key;
        read_number(&key, "OptimizationKey", &mut hotkey);
        if wpf_key_to_vk(hotkey).is_some() {
            s.optimization_key = hotkey;
        }
        let mut modifiers = s.optimization_modifiers;
        read_number(&key, "OptimizationModifiers", &mut modifiers);
        if modifiers != 0 && modifiers & !(MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN) == 0 {
            s.optimization_modifiers = modifiers;
        }

        let mut priority = s.run_on_priority as u32;
        read_number(&key, "RunOnPriority", &mut priority);
        s.run_on_priority = match priority {
            1 => Priority::Normal,
            2 => Priority::High,
            _ => Priority::Low,
        };

        read_bool(&key, "RunOnStartup", &mut s.run_on_startup);
        read_bool(&key, "ShowOptimizationNotifications", &mut s.show_optimization_notifications);
        read_number(&key, "StandbyCleanIntervalMinutes", &mut s.standby_clean_interval_minutes);
        read_bool(&key, "ShowVirtualMemory", &mut s.show_virtual_memory);
        read_bool(&key, "StartMinimized", &mut s.start_minimized);
        read_color(&key, "TrayIconBackgroundColor", &mut s.tray_icon_background_color);
        read_color(&key, "TrayIconDangerColor", &mut s.tray_icon_danger_color);
        read_number(&key, "TrayIconDangerLevel", &mut s.tray_icon_danger_level);
        read_bool(&key, "TrayIconOptimizeOnMiddleMouseClick", &mut s.tray_icon_optimize_on_middle_mouse_click);
        read_color(&key, "TrayIconOptimizingColor", &mut s.tray_icon_optimizing_color);
        read_bool(&key, "TrayIconShowMemoryUsage", &mut s.tray_icon_show_memory_usage);
        read_color(&key, "TrayIconTextColor", &mut s.tray_icon_text_color);
        read_bool(&key, "TrayIconUseTransparentBackground", &mut s.tray_icon_use_transparent_background);
        read_color(&key, "TrayIconWarningColor", &mut s.tray_icon_warning_color);
        read_number(&key, "TrayIconWarningLevel", &mut s.tray_icon_warning_level);
        read_bool(&key, "UseHotkey", &mut s.use_hotkey);
        s
    }

    pub fn save(&self) {
        if let Err(e) = self.try_save() {
            log::error(&format!("Failed to save settings: {e}"));
        }
    }

    fn try_save(&self) -> std::io::Result<()> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

        let _ = hklm.delete_subkey_all(EXCLUSION_KEY);
        if !self.process_exclusion_list.is_empty() {
            let (key, _) = hklm.create_subkey(EXCLUSION_KEY)?;
            for process in &self.process_exclusion_list {
                key.set_value(normalize_process_name(process), &"")?;
            }
        }

        let (key, _) = hklm.create_subkey(SETTINGS_KEY)?;
        let dword = |name: &str, value: u32| key.set_value(name, &value);
        let flag = |name: &str, value: bool| key.set_value(name, &(value as u32));
        let text = |name: &str, value: &str| key.set_value(name, &value);

        flag("AlwaysOnTop", self.always_on_top)?;
        dword("AutoOptimizationIntervalMinutes", self.auto_optimization_interval_minutes)?;
        dword("AutoOptimizationMemoryUsage", self.auto_optimization_memory_usage)?;
        flag("AutoUpdate", self.auto_update)?;
        flag("CloseAfterOptimization", self.close_after_optimization)?;
        flag("CompactMode", self.compact_mode)?;
        flag("CreateStartMenuShortcut", self.create_start_menu_shortcut)?;
        text("FontSize", &self.font_size.to_string())?;
        text("Language", &self.language)?;
        dword("MemoryAreas", self.memory_areas)?;
        flag("DiskAreasOptIn", true)?;
        dword("OptimizationKey", self.optimization_key)?;
        dword("OptimizationModifiers", self.optimization_modifiers)?;
        dword("RunOnPriority", self.run_on_priority as u32)?;
        flag("RunOnStartup", self.run_on_startup)?;
        flag("ShowOptimizationNotifications", self.show_optimization_notifications)?;
        dword("StandbyCleanIntervalMinutes", self.standby_clean_interval_minutes)?;
        flag("ShowVirtualMemory", self.show_virtual_memory)?;
        flag("StartMinimized", self.start_minimized)?;
        text("TrayIconBackgroundColor", &format_color(self.tray_icon_background_color))?;
        text("TrayIconDangerColor", &format_color(self.tray_icon_danger_color))?;
        text("TrayIconDangerLevel", &self.tray_icon_danger_level.to_string())?;
        flag("TrayIconOptimizeOnMiddleMouseClick", self.tray_icon_optimize_on_middle_mouse_click)?;
        text("TrayIconOptimizingColor", &format_color(self.tray_icon_optimizing_color))?;
        flag("TrayIconShowMemoryUsage", self.tray_icon_show_memory_usage)?;
        text("TrayIconTextColor", &format_color(self.tray_icon_text_color))?;
        flag("TrayIconUseTransparentBackground", self.tray_icon_use_transparent_background)?;
        text("TrayIconWarningColor", &format_color(self.tray_icon_warning_color))?;
        text("TrayIconWarningLevel", &self.tray_icon_warning_level.to_string())?;
        flag("UseHotkey", self.use_hotkey)?;
        Ok(())
    }

    /// Default settings that keep the current language (not saved).
    pub fn defaults_keeping_language(&self) -> Self {
        Self { language: self.language.clone(), ..Self::default() }
    }

    pub fn hotkey_text(&self) -> String {
        let mut parts = Vec::new();
        for (flag, name) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
            if self.optimization_modifiers & flag != 0 {
                parts.push(name.to_string());
            }
        }
        parts.push(wpf_key_name(self.optimization_key));
        parts.join(" + ")
    }
}

// WPF `Key` enum ranges used for the hotkey (stored as WPF values for compatibility).
const WPF_KEY_D0: u32 = 34;
const WPF_KEY_A: u32 = 44;
const WPF_KEY_NUMPAD0: u32 = 74;
const WPF_KEY_F1: u32 = 90;

/// Win32 virtual-key code for a WPF `Key` value (letters, digits, numpad digits, F1-F24).
pub fn wpf_key_to_vk(key: u32) -> Option<u32> {
    match key {
        WPF_KEY_D0..=43 => Some(0x30 + key - WPF_KEY_D0),
        WPF_KEY_A..=69 => Some(0x41 + key - WPF_KEY_A),
        WPF_KEY_NUMPAD0..=83 => Some(0x60 + key - WPF_KEY_NUMPAD0),
        WPF_KEY_F1..=113 => Some(0x70 + key - WPF_KEY_F1),
        _ => None,
    }
}

pub fn wpf_key_name(key: u32) -> String {
    match key {
        WPF_KEY_D0..=43 => ((b'0' + (key - WPF_KEY_D0) as u8) as char).to_string(),
        WPF_KEY_A..=69 => ((b'A' + (key - WPF_KEY_A) as u8) as char).to_string(),
        WPF_KEY_NUMPAD0..=83 => format!("NumPad{}", key - WPF_KEY_NUMPAD0),
        WPF_KEY_F1..=113 => format!("F{}", key - WPF_KEY_F1 + 1),
        _ => "?".into(),
    }
}

/// Keys offered in the hotkey picker.
pub fn hotkey_keys() -> impl Iterator<Item = u32> {
    (WPF_KEY_A..=69).chain(WPF_KEY_D0..=43).chain(WPF_KEY_F1..WPF_KEY_F1 + 12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip() {
        assert_eq!(parse_color("#FF006400"), Some(0xFF00_6400));
        assert_eq!(parse_color("#006400"), Some(0xFF00_6400));
        assert_eq!(parse_color("DarkGreen"), None);
        assert_eq!(format_color(0xFF00_6400), "#FF006400");
    }

    #[test]
    fn wpf_keys_map_to_virtual_keys() {
        assert_eq!(wpf_key_to_vk(Settings::default().optimization_key), Some(0x4D)); // M
        assert_eq!(wpf_key_to_vk(34), Some(0x30)); // D0
        assert_eq!(wpf_key_to_vk(90), Some(0x70)); // F1
        assert_eq!(wpf_key_to_vk(1), None);
        assert_eq!(Settings::default().hotkey_text(), "Ctrl + Shift + M");
    }
}
