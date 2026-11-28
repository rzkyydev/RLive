//! Text hygiene shared by event validation and configuration.
//!
//! These helpers make text *safe to store and forward*. HTML escaping for overlays is done
//! at render time in the overlay layer (Phase 5), never by mutating stored text.

/// TikTok usernames are at most 24 characters.
pub const MAX_TIKTOK_USERNAME_CHARS: usize = 24;

/// Replaces line breaks/tabs with spaces, drops control characters and invisible
/// bidirectional-override characters (used for spoofing), trims, and truncates to
/// `max_chars` Unicode scalar values. Zero-width joiners are kept so emoji sequences survive.
pub fn clean_text(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars.saturating_mul(4)));
    let mut count = 0usize;
    for c in input.chars() {
        if count >= max_chars {
            break;
        }
        let c = match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' => continue,
            c => c,
        };
        out.push(c);
        count += 1;
    }
    out.trim().to_string()
}

/// Accepts `name` or `@name`; returns the bare username if it only contains letters, digits,
/// `_` or `.` and fits TikTok's length limit.
pub fn normalize_username(input: &str) -> Option<String> {
    let name = input.trim().trim_start_matches('@');
    if name.is_empty() || name.chars().count() > MAX_TIKTOK_USERNAME_CHARS {
        return None;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        .then(|| name.to_string())
}

/// Returns the URL only if it is a short, well-formed `https://` URL without characters that
/// could break out of an HTML attribute.
pub fn sanitize_https_url(input: &str, max_chars: usize) -> Option<String> {
    let url = input.trim();
    let ok = url.starts_with("https://")
        && url.chars().count() <= max_chars
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'));
    ok.then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_strips_controls_and_bidi_and_truncates() {
        assert_eq!(clean_text("  hi\nthere\t\u{0007}\u{202E}!  ", 100), "hi there !");
        assert_eq!(clean_text("abcdef", 3), "abc");
        assert_eq!(clean_text("héllo", 2), "hé");
    }

    #[test]
    fn clean_text_keeps_emoji_joiners() {
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(clean_text(family, 50), family);
    }

    #[test]
    fn username_rules() {
        assert_eq!(normalize_username(" @some.user_1 "), Some("some.user_1".into()));
        assert_eq!(normalize_username(""), None);
        assert_eq!(normalize_username("bad name"), None);
        assert_eq!(normalize_username("../etc"), None);
        assert_eq!(normalize_username(&"a".repeat(25)), None);
    }

    #[test]
    fn https_url_rules() {
        assert!(sanitize_https_url("https://cdn.example/a.png", 100).is_some());
        assert!(sanitize_https_url("http://cdn.example/a.png", 100).is_none());
        assert!(sanitize_https_url("javascript:alert(1)", 100).is_none());
        assert!(sanitize_https_url("https://x/\"onload=1", 100).is_none());
        assert!(sanitize_https_url("https://x/a b", 100).is_none());
    }
}
