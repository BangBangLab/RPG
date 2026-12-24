//! Shared bundled and OS system font discovery for rendering, UI, and PDF creation.
//!
//! Reads font files lazily on first use and caches them in a process-wide
//! [`OnceLock`] bank so `rpg-render`, `rpg-convert`, and `rpg-app` share a
//! single source of truth with zero duplicate font reads or OS path tables.

use crate::ResourceLocator;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Semantic font role shared across PDF rendering fallback, UI chrome, and PDF creation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontRole {
    /// Proportional Latin regular sans-serif.
    LatinRegular,
    /// Proportional Latin bold sans-serif.
    LatinBold,
    /// CJK-capable regular sans-serif.
    CjkRegular,
    /// CJK-capable bold sans-serif (falls back to `CjkRegular` if unavailable).
    CjkBold,
    /// Monospace font for code blocks and fixed-pitch PDF fallback.
    Mono,
}

#[derive(Default)]
struct SharedFontBank {
    latin_regular: Option<Arc<Vec<u8>>>,
    latin_bold: Option<Arc<Vec<u8>>>,
    cjk_regular: Option<Arc<Vec<u8>>>,
    cjk_bold: Option<Arc<Vec<u8>>>,
    mono: Option<Arc<Vec<u8>>>,
}

fn load_first(paths: &[PathBuf]) -> Option<Arc<Vec<u8>>> {
    for path in paths {
        if path.is_file()
            && let Ok(bytes) = std::fs::read(path)
            && !bytes.is_empty()
        {
            return Some(Arc::new(bytes));
        }
    }
    None
}

fn init_font_bank() -> SharedFontBank {
    let locator = ResourceLocator::new();
    let bundled = locator.fonts_root();
    let win_fonts = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Windows"))
        .join("Fonts");

    let mut cjk_regular = Vec::new();
    let mut cjk_bold = Vec::new();
    if let Some(root) = &bundled {
        cjk_regular.push(root.join("NotoSansCJKsc-Regular.otf"));
        cjk_bold.push(root.join("NotoSansCJKsc-Bold.otf"));
    }
    for p in [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolHei-Regular.otf",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/truetype/arphic-gkai00mp/gkai00mp.ttf",
        "/System/Library/Fonts/PingFang.ttc",
    ] {
        cjk_regular.push(PathBuf::from(p));
    }
    for name in [
        "msyh.ttc",
        "Deng.ttf",
        "simhei.ttf",
        "simsun.ttc",
        "YuGothR.ttc",
        "msgothic.ttc",
        "malgun.ttf",
    ] {
        cjk_regular.push(win_fonts.join(name));
    }

    for p in [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
        "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolHei-Bold.otf",
        "/System/Library/Fonts/PingFang.ttc",
    ] {
        cjk_bold.push(PathBuf::from(p));
    }
    for name in [
        "msyhbd.ttc",
        "Dengb.ttf",
        "simhei.ttf",
        "YuGothB.ttc",
        "malgunbd.ttf",
    ] {
        cjk_bold.push(win_fonts.join(name));
    }

    let latin_regular = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/croscore/Arimo-Regular.ttf",
        "/usr/share/fonts/fonts-go/Go-Regular.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain([win_fonts.join("segoeui.ttf"), win_fonts.join("arial.ttf")])
    .collect::<Vec<_>>();

    let latin_bold = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
        "/usr/share/fonts/truetype/croscore/Arimo-Bold.ttf",
        "/usr/share/fonts/fonts-go/Go-Bold.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/System/Library/Fonts/HelveticaNeue.ttc",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain([
        win_fonts.join("segoeuib.ttf"),
        win_fonts.join("arialbd.ttf"),
    ])
    .collect::<Vec<_>>();

    let mono = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
        "/usr/share/fonts/truetype/croscore/Cousine-Regular.ttf",
        "/usr/share/fonts/fonts-go/Go-Mono.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/Monaco.ttf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .chain([win_fonts.join("consola.ttf")])
    .collect::<Vec<_>>();

    let cjk_reg = load_first(&cjk_regular);
    let cjk_bld = load_first(&cjk_bold).or_else(|| cjk_reg.clone());
    let lat_reg = load_first(&latin_regular);
    let lat_bld = load_first(&latin_bold).or_else(|| lat_reg.clone());

    SharedFontBank {
        latin_regular: lat_reg,
        latin_bold: lat_bld,
        cjk_regular: cjk_reg,
        cjk_bold: cjk_bld,
        mono: load_first(&mono),
    }
}

fn bank() -> &'static SharedFontBank {
    static BANK: OnceLock<SharedFontBank> = OnceLock::new();
    BANK.get_or_init(init_font_bank)
}

/// Return a `'static` reference to cached raw TTF/OTF/TTC font bytes for `role`.
#[must_use]
pub fn shared_font_ref(role: FontRole) -> Option<&'static Arc<Vec<u8>>> {
    let b = bank();
    match role {
        FontRole::LatinRegular => b.latin_regular.as_ref(),
        FontRole::LatinBold => b.latin_bold.as_ref(),
        FontRole::CjkRegular => b.cjk_regular.as_ref(),
        FontRole::CjkBold => b.cjk_bold.as_ref(),
        FontRole::Mono => b.mono.as_ref(),
    }
}

/// Return cached raw TTF/OTF/TTC bytes for the requested [`FontRole`], if available.
#[must_use]
pub fn shared_font_bytes(role: FontRole) -> Option<Arc<Vec<u8>>> {
    shared_font_ref(role).cloned()
}
