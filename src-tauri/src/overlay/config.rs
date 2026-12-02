//! Overlay settings stored in `overlay.json`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::message::Channel;
use crate::core::text::clean_text;

pub const DEFAULT_PORT: u16 = 8765;
const TOKEN_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Animation {
    Fade,
    Slide,
    Pop,
    None,
}

/// How an overlay looks. Colours are `#rrggbb`; the font must be installed on the PC running OBS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub font_family: String,
    pub font_size: u32,
    pub text_color: String,
    pub background_color: String,
    /// 0-100.
    pub background_opacity: u32,
    pub position: Position,
    pub animation: Animation,
    /// How long one item stays on screen.
    pub duration_ms: u32,
    pub max_visible: u32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: "Segoe UI".into(),
            font_size: 26,
            text_color: "#ffffff".into(),
            background_color: "#000000".into(),
            // Chat is plain text with a soft shadow by default; raise this for a box behind each line.
            background_opacity: 0,
            position: Position::BottomLeft,
            animation: Animation::Slide,
            duration_ms: 12_000,
            max_visible: 7,
        }
    }
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn is_safe_font(s: &str) -> bool {
    let len = s.chars().count();
    (1..=60).contains(&len) && s.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
}

fn clamp(value: &mut u32, min: u32, max: u32, what: &str, notes: &mut Vec<String>) {
    let clamped = (*value).clamp(min, max);
    if clamped != *value {
        notes.push(format!("{what} must be between {min} and {max}; reset to {clamped}"));
        *value = clamped;
    }
}

impl Appearance {
    fn validate(&mut self, label: &str, defaults: &Appearance, notes: &mut Vec<String>) {
        if !is_safe_font(&self.font_family) {
            notes.push(format!("{label}: the font name is not valid; reset to {}", defaults.font_family));
            self.font_family = defaults.font_family.clone();
        }
        if !is_hex_color(&self.text_color) {
            notes.push(format!("{label}: the text colour is not valid; reset"));
            self.text_color = defaults.text_color.clone();
        }
        if !is_hex_color(&self.background_color) {
            notes.push(format!("{label}: the background colour is not valid; reset"));
            self.background_color = defaults.background_color.clone();
        }
        clamp(&mut self.font_size, 12, 96, &format!("{label}: font size"), notes);
        clamp(&mut self.background_opacity, 0, 100, &format!("{label}: background opacity"), notes);
        clamp(&mut self.duration_ms, 1000, 60_000, &format!("{label}: display time"), notes);
        clamp(&mut self.max_visible, 1, 30, &format!("{label}: maximum visible items"), notes);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatOverlay {
    pub enabled: bool,
    pub show_avatars: bool,
    pub style: Appearance,
}

impl Default for ChatOverlay {
    fn default() -> Self {
        Self { enabled: true, show_avatars: true, style: Appearance::default() }
    }
}

/// One kind of built-in alert. Text may use `{username}`, `{nickname}`, `{gift}` and `{count}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertTemplate {
    pub enabled: bool,
    pub title: String,
    pub text: String,
    /// Likes only: alert once a single like event reaches this many likes.
    pub min_count: u32,
}

impl AlertTemplate {
    fn new(enabled: bool, text: &str) -> Self {
        Self { enabled, title: "{username}".into(), text: text.into(), min_count: 1 }
    }

    fn validate(&mut self, label: &str, default_text: &str, notes: &mut Vec<String>) {
        self.title = clean_text(&self.title, 80);
        self.text = clean_text(&self.text, 160);
        if self.title.is_empty() {
            self.title = "{username}".into();
        }
        if self.text.is_empty() {
            self.text = default_text.into();
            notes.push(format!("{label} alert text was empty; reset"));
        }
        clamp(&mut self.min_count, 1, 100_000, &format!("{label} minimum likes"), notes);
    }
}

impl Default for AlertTemplate {
    fn default() -> Self {
        Self::new(true, "sent {count} × {gift}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertsOverlay {
    pub style: Appearance,
    pub gift: AlertTemplate,
    pub follow: AlertTemplate,
    pub share: AlertTemplate,
    pub like: AlertTemplate,
}

impl Default for AlertsOverlay {
    fn default() -> Self {
        Self {
            style: Appearance {
                position: Position::TopRight,
                animation: Animation::Slide,
                background_color: "#0a0c12".into(),
                background_opacity: 72,
                duration_ms: 5000,
                max_visible: 3,
                ..Appearance::default()
            },
            gift: AlertTemplate::new(true, "sent {count} × {gift}"),
            follow: AlertTemplate::new(true, "just followed!"),
            share: AlertTemplate::new(false, "shared the stream"),
            like: AlertTemplate { min_count: 10, ..AlertTemplate::new(false, "sent {count} likes") },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub port: u16,
    /// Secret that every overlay URL carries. Created automatically; never typed by hand.
    pub token: String,
    pub chat: ChatOverlay,
    pub alerts: AlertsOverlay,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self { port: DEFAULT_PORT, token: String::new(), chat: ChatOverlay::default(), alerts: AlertsOverlay::default() }
    }
}

pub fn generate_token() -> Option<String> {
    let mut bytes = [0u8; TOKEN_LEN / 2];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn is_valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN && token.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl OverlayConfig {
    /// Cleans every field and creates the token if it is missing or malformed.
    pub fn validate(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.port < 1024 {
            notes.push(format!("Overlay port must be 1024-65535; reset to {DEFAULT_PORT}"));
            self.port = DEFAULT_PORT;
        }
        if !is_valid_token(&self.token) {
            self.token = generate_token().unwrap_or_default();
            notes.push(if self.token.is_empty() {
                "Could not create the overlay access token; overlays stay off".to_string()
            } else {
                "Created a new overlay access token".to_string()
            });
        }
        let chat_defaults = ChatOverlay::default().style;
        self.chat.style.validate("Chat overlay", &chat_defaults, &mut notes);
        let alert_defaults = AlertsOverlay::default().style;
        self.alerts.style.validate("Alerts overlay", &alert_defaults, &mut notes);
        let defaults = AlertsOverlay::default();
        self.alerts.gift.validate("Gift", &defaults.gift.text, &mut notes);
        self.alerts.follow.validate("Follow", &defaults.follow.text, &mut notes);
        self.alerts.share.validate("Share", &defaults.share.text, &mut notes);
        self.alerts.like.validate("Like", &defaults.like.text, &mut notes);
        notes
    }

    /// What an overlay page needs to know (sent in `hello` and `config` messages).
    pub fn client_config(&self, channel: Channel) -> Value {
        match channel {
            Channel::Chat => json!({ "style": self.chat.style, "show_avatars": self.chat.show_avatars }),
            Channel::Alerts => json!({ "style": self.alerts.style }),
            Channel::Custom => json!({}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate_cleanly_and_create_a_token() {
        let mut c = OverlayConfig::default();
        let notes = c.validate();
        assert_eq!(notes, vec!["Created a new overlay access token".to_string()]);
        assert!(is_valid_token(&c.token));
        assert!(c.validate().is_empty(), "a valid config is left alone");
        let mut other = OverlayConfig::default();
        other.validate();
        assert_ne!(c.token, other.token, "tokens must be random");
    }

    #[test]
    fn bad_values_are_repaired() {
        let mut c = OverlayConfig::default();
        c.validate();
        let token = c.token.clone();
        c.port = 80;
        c.chat.style.text_color = "red; background:url(x)".into();
        c.chat.style.font_family = "Arial\"; } body{display:none".into();
        c.chat.style.font_size = 500;
        c.chat.style.duration_ms = 5;
        c.chat.style.max_visible = 0;
        c.alerts.style.background_opacity = 900;
        c.alerts.gift.text = "  ".into();
        c.alerts.like.min_count = 0;
        let notes = c.validate();
        assert!(notes.len() >= 8, "{notes:?}");
        assert_eq!(c.token, token, "a valid token is never replaced");
        assert_eq!(c.port, DEFAULT_PORT);
        assert_eq!(c.chat.style.text_color, "#ffffff");
        assert_eq!(c.chat.style.font_family, "Segoe UI");
        assert_eq!((c.chat.style.font_size, c.chat.style.duration_ms, c.chat.style.max_visible), (96, 1000, 1));
        assert_eq!(c.alerts.style.background_opacity, 100);
        assert_eq!(c.alerts.gift.text, "sent {count} × {gift}");
        assert_eq!(c.alerts.like.min_count, 1);
    }

    #[test]
    fn a_malformed_token_is_replaced() {
        for bad in ["", "short", &"G".repeat(32), &"A".repeat(32)] {
            let mut c = OverlayConfig { token: bad.to_string(), ..Default::default() };
            c.validate();
            assert!(is_valid_token(&c.token), "{bad:?}");
        }
    }

    #[test]
    fn client_config_has_what_the_pages_read() {
        let mut c = OverlayConfig::default();
        c.validate();
        let chat = c.client_config(Channel::Chat);
        assert_eq!(chat["style"]["position"], "bottom_left");
        assert_eq!(chat["show_avatars"], true);
        assert_eq!(c.client_config(Channel::Alerts)["style"]["animation"], "slide");
        assert!(c.client_config(Channel::Custom).as_object().unwrap().is_empty());
        assert!(chat.to_string().find("token").is_none(), "the secret must never be sent to pages");
    }
}
