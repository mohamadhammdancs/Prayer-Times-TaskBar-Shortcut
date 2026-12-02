//! The strip's entry model: one item shown on the taskbar, with its hover card.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DeviceKind {
    #[default]
    Other,
}

impl DeviceKind {
    /// Segoe MDL2 / Fluent icon glyph for the kind (a crescent moon, U+E708).
    pub fn glyph(self) -> char {
        match self {
            DeviceKind::Other => '\u{E708}',
        }
    }
}

/// One entry on the strip.
#[derive(Clone, Debug)]
pub struct DeviceStatus {
    /// Stable identity across refreshes.
    pub key: String,
    pub name: String,
    pub kind: DeviceKind,
    /// 0..=100, or -1 when the entry shows `level_text` instead.
    pub percent: i32,
    /// Text shown on the strip when `percent` is -1.
    pub level_text: String,
    /// The hover card's body (for a prayer entry: one tab-separated row per prayer).
    pub detail: String,
    /// The hover card's footer (for a prayer entry: the calculation method).
    pub via: String,
}

impl Default for DeviceStatus {
    fn default() -> Self {
        Self { key: String::new(), name: String::new(), kind: DeviceKind::Other, percent: -1, level_text: String::new(), detail: String::new(), via: String::new() }
    }
}

impl DeviceStatus {
    /// Text on the strip: "32%", the entry's own text, or "?".
    pub fn level(&self) -> String {
        if self.percent >= 0 {
            format!("{}%", self.percent)
        } else if !self.level_text.is_empty() {
            self.level_text.clone()
        } else {
            "?".into()
        }
    }
}
