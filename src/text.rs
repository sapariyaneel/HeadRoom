use std::collections::HashMap;
use std::sync::LazyLock;

static STRINGS: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/English.json")).unwrap_or_default());

/// Localized string by key (falls back to the key itself).
pub fn t(key: &str) -> String {
    STRINGS.get(key).cloned().unwrap_or_else(|| key.to_string())
}

/// Localized string with the first letter capitalized.
pub fn tc(key: &str) -> String {
    capitalize(&t(key))
}

/// Localized string with `{0}` replaced.
pub fn tf(key: &str, arg: impl std::fmt::Display) -> String {
    t(key).replace("{0}", &arg.to_string())
}

/// "45 min", "1 h", "2 h 30 min".
pub fn format_minutes(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "just now", "5 min ago", "2 h ago".
pub fn format_ago(seconds: u64) -> String {
    match seconds / 60 {
        0 => t("JustNow"),
        m if m < 60 => tf("MinutesAgo", m),
        m => tf("HoursAgo", m / 60),
    }
}

pub fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_strings_load() {
        assert_eq!(t("WorkingSet"), "working set");
        assert_eq!(tc("Optimize"), "Optimize");
        assert_eq!(tf("EveryHour", 3), "every 3h");
        assert_eq!(t("MissingKey"), "MissingKey");
    }

    #[test]
    fn durations_format() {
        assert_eq!(format_minutes(45), "45 min");
        assert_eq!(format_minutes(60), "1 h");
        assert_eq!(format_minutes(150), "2 h 30 min");
        assert_eq!(format_ago(30), "just now");
        assert_eq!(format_ago(300), "5 min ago");
        assert_eq!(format_ago(7300), "2 h ago");
    }
}
