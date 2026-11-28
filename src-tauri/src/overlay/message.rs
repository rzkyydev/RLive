//! Messages sent to overlay pages (server -> page, JSON text frames).

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Chat,
    Alerts,
    /// For overlays you write yourself: receives only `message` frames.
    Custom,
}

impl Channel {
    pub const ALL: [Channel; 3] = [Channel::Chat, Channel::Alerts, Channel::Custom];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "chat" => Some(Self::Chat),
            "alerts" => Some(Self::Alerts),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Alerts => "alerts",
            Self::Custom => "custom",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Chat => 0,
            Self::Alerts => 1,
            Self::Custom => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outgoing {
    Hello { overlay: &'static str, config: Value },
    Config { config: Value },
    Chat {
        id: String,
        user: String,
        nickname: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
        text: String,
    },
    Alert {
        id: String,
        /// `gift`, `follow`, `like`, `share` or `custom`.
        kind: &'static str,
        title: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
    },
    Message { text: String },
    Clear,
}

impl Outgoing {
    pub fn to_json(&self) -> String {
        // Serialising these plain structs cannot fail.
        serde_json::to_string(self).unwrap_or_else(|_| "{\"type\":\"clear\"}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_is_what_the_pages_expect() {
        let chat = Outgoing::Chat { id: "e1".into(), user: "amy".into(), nickname: "Amy".into(), avatar: None, text: "hi".into() };
        assert_eq!(chat.to_json(), r#"{"type":"chat","id":"e1","user":"amy","nickname":"Amy","text":"hi"}"#);
        let alert = Outgoing::Alert { id: "e2".into(), kind: "gift", title: "t".into(), text: "x".into(), avatar: Some("https://a/b.png".into()) };
        assert_eq!(alert.to_json(), r#"{"type":"alert","id":"e2","kind":"gift","title":"t","text":"x","avatar":"https://a/b.png"}"#);
        assert_eq!(Outgoing::Clear.to_json(), r#"{"type":"clear"}"#);
    }

    #[test]
    fn channels_parse_and_index_uniquely() {
        for (i, c) in Channel::ALL.iter().enumerate() {
            assert_eq!(Channel::parse(c.name()), Some(*c));
            assert_eq!(c.index(), i);
        }
        assert_eq!(Channel::parse("admin"), None);
        assert_eq!(Channel::parse("../chat"), None);
    }
}
