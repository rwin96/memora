//! Text helpers shared by every UI surface.

/// True if the first strongly directional character is right-to-left
/// (Persian, Arabic, Hebrew, …). Used to align previews of RTL items.
pub fn is_rtl(text: &str) -> bool {
    for ch in text.chars() {
        let c = ch as u32;
        if (0x0590..=0x08FF).contains(&c)
            || (0xFB1D..=0xFDFF).contains(&c)
            || (0xFE70..=0xFEFF).contains(&c)
        {
            return true;
        }
        if ch.is_alphabetic() {
            return false;
        }
    }
    false
}

/// One-line preview: whitespace runs collapsed, at most `max_chars` chars.
pub fn preview(text: &str, max_chars: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

/// Short human description of how long ago `then` was (both in ms).
pub fn relative_time(now_ms: i64, then_ms: i64) -> String {
    let secs = (now_ms - then_ms).max(0) / 1000;
    let (n, unit) = match secs {
        0..60 => return "just now".into(),
        60..3_600 => (secs / 60, "min"),
        3_600..86_400 => (secs / 3_600, "h"),
        86_400..5_184_000 => (secs / 86_400, "day"),
        5_184_000..63_072_000 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    let plural = if n != 1 && matches!(unit, "day" | "month" | "year") {
        "s"
    } else {
        ""
    };
    format!("{n} {unit}{plural} ago")
}

/// Human-readable byte size ("512 B", "2.3 MB").
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        let m = 60_000;
        assert_eq!(relative_time(10 * m, 10 * m), "just now");
        assert_eq!(relative_time(10 * m, 5 * m), "5 min ago");
        assert_eq!(relative_time(300 * m, 0), "5 h ago");
        assert_eq!(relative_time(1_440 * m, 0), "1 day ago");
        assert_eq!(relative_time(1_440 * 3 * m, 0), "3 days ago");
        assert_eq!(relative_time(1_440 * 90 * m, 0), "3 months ago");
        assert_eq!(relative_time(0, 5 * m), "just now"); // clock skew
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2_300_000), "2.3 MB");
        assert_eq!(format_size(1_000), "1.0 KB");
    }

    #[test]
    fn direction_from_first_strong_char() {
        assert!(is_rtl("سلام world"));
        assert!(is_rtl("  ۱۲۳ سلام"));
        assert!(!is_rtl("hello سلام"));
        assert!(!is_rtl("123 ..."));
    }

    #[test]
    fn preview_collapses_whitespace_and_truncates() {
        assert_eq!(preview("a\n\n  b\tc", 10), "a b c");
        assert_eq!(preview("سلام دنیا", 4), "سلام");
    }
}
