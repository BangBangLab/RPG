//! Shared PDF creation font bank backed by `rpg-io::fonts` + `ttf-parser` advance metrics
//! and `krilla::text::Font` subset embedding.

use crate::error::ConvertError;
use krilla::text::Font;
use rpg_io::{FontRole, shared_font_face};
use std::cell::Cell;
use std::sync::Arc;

/// Index into [`PdfFontBank::faces`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FaceId(pub usize);

type AdvanceSlot = Cell<(char, Option<f32>)>;

struct LoadedFace {
    data_addr: usize,
    face_index: u32,
    metrics: ttf_parser::Face<'static>,
    font: Font,
    cache: Box<[AdvanceSlot]>,
}

impl LoadedFace {
    fn from_static(data: &'static Arc<Vec<u8>>, face_index: u32) -> Option<Self> {
        let metrics = ttf_parser::Face::parse(data.as_slice(), face_index).ok()?;
        let font = Font::new(Arc::clone(data).into(), face_index)?;
        Some(Self {
            data_addr: Arc::as_ptr(data) as usize,
            face_index,
            metrics,
            font,
            cache: vec![Cell::new(('\0', None)); 2048].into_boxed_slice(),
        })
    }

    fn advance(&self, ch: char) -> Option<f32> {
        let slot = &self.cache[(ch as usize) % self.cache.len()];
        let (cached_ch, cached_adv) = slot.get();
        if cached_ch == ch {
            return cached_adv;
        }
        let adv = self
            .metrics
            .glyph_index(ch)
            .and_then(|gid| self.metrics.glyph_hor_advance(gid))
            .map(|w| w as f32 / f32::from(self.metrics.units_per_em().max(1)));
        slot.set((ch, adv));
        adv
    }
}

/// Multi-face font bank supporting mixed Latin, CJK, bold, and monospace PDF emission.
pub(crate) struct PdfFontBank {
    faces: Vec<LoadedFace>,
    latin_reg: usize,
    latin_bold: usize,
    cjk_reg: Option<usize>,
    cjk_bold: Option<usize>,
    mono: usize,
}

impl PdfFontBank {
    /// Load available OS/bundled fonts via `rpg-io::fonts`.
    pub(crate) fn load() -> Result<Self, ConvertError> {
        let mut faces: Vec<LoadedFace> = Vec::new();
        let mut push_role = |role: FontRole| -> Option<usize> {
            let (data, face_index) = shared_font_face(role)?;
            let addr = Arc::as_ptr(data) as usize;
            if let Some(existing) = faces
                .iter()
                .position(|f| f.data_addr == addr && f.face_index == face_index)
            {
                return Some(existing);
            }
            let loaded = LoadedFace::from_static(data, face_index)?;
            let idx = faces.len();
            faces.push(loaded);
            Some(idx)
        };

        let latin_reg_opt = push_role(FontRole::LatinRegular);
        let cjk_reg = push_role(FontRole::CjkRegular);
        let latin_bold_opt = push_role(FontRole::LatinBold);
        let cjk_bold = push_role(FontRole::CjkBold).or(cjk_reg);
        let mono_opt = push_role(FontRole::Mono);

        let fallback_any = latin_reg_opt
            .or(cjk_reg)
            .or(mono_opt)
            .or(latin_bold_opt)
            .ok_or_else(|| {
                ConvertError::Format(
                    "no TrueType/OpenType system or bundled fonts found for PDF generation".into(),
                )
            })?;

        let latin_reg = latin_reg_opt.unwrap_or(fallback_any);
        let latin_bold = latin_bold_opt.unwrap_or(latin_reg);
        let mono = mono_opt.unwrap_or(latin_reg);

        Ok(Self {
            faces,
            latin_reg,
            latin_bold,
            cjk_reg,
            cjk_bold,
            mono,
        })
    }

    /// Pick the best font face and advance width in points for character `ch`.
    pub(crate) fn resolve_char(
        &self,
        ch: char,
        bold: bool,
        mono: bool,
        size_pt: f32,
    ) -> (FaceId, f32) {
        let preferred = if mono {
            self.mono
        } else if is_cjk_or_fullwidth(ch) {
            if bold {
                self.cjk_bold.unwrap_or(self.latin_bold)
            } else {
                self.cjk_reg.unwrap_or(self.latin_reg)
            }
        } else if bold {
            self.latin_bold
        } else {
            self.latin_reg
        };

        if let Some(adv) = self.faces[preferred].advance(ch) {
            return (FaceId(preferred), adv * size_pt);
        }
        // Fallback chain: CJK regular -> Latin regular -> any loaded face with glyph.
        let fallbacks = [
            self.cjk_reg,
            Some(self.latin_reg),
            Some(self.mono),
            self.cjk_bold,
        ];
        for cand in fallbacks.into_iter().flatten() {
            if cand != preferred
                && let Some(adv) = self.faces[cand].advance(ch)
            {
                return (FaceId(cand), adv * size_pt);
            }
        }
        let est = if is_cjk_or_fullwidth(ch) { 1.0 } else { 0.55 };
        (FaceId(preferred), est * size_pt)
    }

    /// Measure total advance width of a string in points.
    pub(crate) fn measure_str(&self, s: &str, bold: bool, mono: bool, size_pt: f32) -> f32 {
        s.chars()
            .map(|c| self.resolve_char(c, bold, mono, size_pt).1)
            .sum()
    }

    /// Access the `krilla::text::Font` for a resolved [`FaceId`].
    pub(crate) fn krilla_font(&self, id: FaceId) -> Font {
        self.faces[id.0].font.clone()
    }

    /// Check whether `face` contains a real (non-`.notdef`) glyph for `ch`.
    pub(crate) fn has_glyph(&self, id: FaceId, ch: char) -> bool {
        self.faces
            .get(id.0)
            .and_then(|f| f.metrics.glyph_index(ch))
            .is_some_and(|gid| gid.0 != 0)
    }

    /// Default body font face ID for page numbers and artifacts.
    pub(crate) const fn body_face(&self) -> FaceId {
        FaceId(self.latin_reg)
    }
}

pub(crate) fn is_cjk_or_fullwidth(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
    )
}
