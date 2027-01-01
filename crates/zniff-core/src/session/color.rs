use crate::i18n::Lang;

/// User-assigned row highlight color tag (`Red`, `Orange`, `Yellow`, `Green`, `Blue`, `Purple`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlowColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl FlowColor {
    /// All supported highlight colors in canonical display order.
    pub const ALL: [Self; 6] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    /// Canonical lowercase ASCII identifier persisted to HAR `_zniffColor`, Web API, and MCP.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
        }
    }

    /// Concise localized color name (`红`/`Red`, etc.).
    pub const fn label(self, lang: Lang) -> &'static str {
        match (lang, self) {
            (Lang::Zh, Self::Red) => "红",
            (Lang::Zh, Self::Orange) => "橙",
            (Lang::Zh, Self::Yellow) => "黄",
            (Lang::Zh, Self::Green) => "绿",
            (Lang::Zh, Self::Blue) => "蓝",
            (Lang::Zh, Self::Purple) => "紫",
            (Lang::En, Self::Red) => "Red",
            (Lang::En, Self::Orange) => "Orange",
            (Lang::En, Self::Yellow) => "Yellow",
            (Lang::En, Self::Green) => "Green",
            (Lang::En, Self::Blue) => "Blue",
            (Lang::En, Self::Purple) => "Purple",
        }
    }

    /// Full localized color name (`红色`/`Red`, etc.).
    pub const fn label_full(self, lang: Lang) -> &'static str {
        match (lang, self) {
            (Lang::Zh, Self::Red) => "红色",
            (Lang::Zh, Self::Orange) => "橙色",
            (Lang::Zh, Self::Yellow) => "黄色",
            (Lang::Zh, Self::Green) => "绿色",
            (Lang::Zh, Self::Blue) => "蓝色",
            (Lang::Zh, Self::Purple) => "紫色",
            (Lang::En, _) => self.label(lang),
        }
    }

    /// Parses English or Chinese color names (case-insensitive for ASCII).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed {
            "红" | "红色" => return Some(Self::Red),
            "橙" | "橙色" => return Some(Self::Orange),
            "黄" | "黄色" => return Some(Self::Yellow),
            "绿" | "绿色" => return Some(Self::Green),
            "蓝" | "蓝色" => return Some(Self::Blue),
            "紫" | "紫色" => return Some(Self::Purple),
            _ => {}
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "red" => Some(Self::Red),
            "orange" => Some(Self::Orange),
            "yellow" => Some(Self::Yellow),
            "green" => Some(Self::Green),
            "blue" => Some(Self::Blue),
            "purple" => Some(Self::Purple),
            _ => None,
        }
    }
}
