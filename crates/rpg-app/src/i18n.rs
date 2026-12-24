//! Lightweight bilingual localization (`zh-CN` / `en`) with instant runtime toggle.

use rpg_model::AnnotationKind;

/// Active UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Locale {
    /// Simplified Chinese.
    #[default]
    ZhCn,
    /// English.
    En,
}

impl Locale {
    /// Detect initial UI language from OS locale settings.
    #[must_use]
    pub fn detect() -> Self {
        match sys_locale::get_locale() {
            Some(loc) if loc.to_ascii_lowercase().starts_with("zh") => Self::ZhCn,
            Some(_) => Self::En,
            None => Self::ZhCn,
        }
    }

    /// Toggle between Simplified Chinese and English.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::ZhCn => Self::En,
            Self::En => Self::ZhCn,
        }
    }

    /// Resolve a bilingual string pair `(zh, en)`.
    #[must_use]
    pub const fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::ZhCn => zh,
            Self::En => en,
        }
    }

    /// Localized display name for an [`AnnotationKind`] (kept strictly in Layer 3).
    #[must_use]
    pub const fn annot_kind_label(self, kind: &AnnotationKind) -> &'static str {
        match kind {
            AnnotationKind::Highlight { .. } => self.pick("高亮", "Highlight"),
            AnnotationKind::Underline { .. } => self.pick("下划线", "Underline"),
            AnnotationKind::StrikeOut { .. } => self.pick("删除线", "StrikeOut"),
            AnnotationKind::StickyNote => self.pick("便签", "Sticky Note"),
            AnnotationKind::FreeText { .. } => self.pick("文本框", "FreeText"),
            AnnotationKind::Ink { .. } => self.pick("手绘墨迹", "Ink"),
            AnnotationKind::Rectangle { .. } => self.pick("矩形", "Rectangle"),
            AnnotationKind::Ellipse { .. } => self.pick("椭圆", "Ellipse"),
            AnnotationKind::Arrow { .. } => self.pick("箭头", "Arrow"),
            AnnotationKind::Stamp { .. } => self.pick("图章", "Stamp"),
            AnnotationKind::Redaction { .. } => self.pick("密文脱敏", "Redaction"),
        }
    }
}
