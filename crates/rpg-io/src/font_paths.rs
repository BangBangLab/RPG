//! Cross-platform (Linux / macOS / Windows) system and bundled font candidate lists
//! covering Sans, Serif, Mono, and CJK Sans/Serif regular, bold, italic, and bold-italic.

use std::path::{Path, PathBuf};

fn paths(static_paths: &[&str], win_fonts: &Path, win_names: &[&str]) -> Vec<PathBuf> {
    static_paths
        .iter()
        .map(PathBuf::from)
        .chain(win_names.iter().map(|n| win_fonts.join(n)))
        .collect()
}

pub(super) fn cjk_sans_regular_candidates(
    bundled: Option<&Path>,
    win_fonts: &Path,
) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(root) = bundled {
        list.push(root.join("NotoSansCJKsc-Regular.otf"));
    }
    list.extend(paths(
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolHei-Regular.otf",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/truetype/arphic-gkai00mp/gkai00mp.ttf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        win_fonts,
        &[
            "msyh.ttc",
            "Deng.ttf",
            "simhei.ttf",
            "simsun.ttc",
            "YuGothR.ttc",
            "msgothic.ttc",
            "malgun.ttf",
        ],
    ));
    list
}

pub(super) fn cjk_sans_bold_candidates(bundled: Option<&Path>, win_fonts: &Path) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(root) = bundled {
        list.push(root.join("NotoSansCJKsc-Bold.otf"));
    }
    list.extend(paths(
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
            "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolHei-Bold.otf",
            "/System/Library/Fonts/PingFang.ttc",
        ],
        win_fonts,
        &[
            "msyhbd.ttc",
            "Dengb.ttf",
            "simhei.ttf",
            "YuGothB.ttc",
            "malgunbd.ttf",
        ],
    ));
    list
}

pub(super) fn cjk_serif_regular_candidates(
    bundled: Option<&Path>,
    win_fonts: &Path,
) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(root) = bundled {
        list.push(root.join("NotoSerifCJKsc-Regular.otf"));
    }
    list.extend(paths(
        &[
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc",
            "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolSong-Regular.otf",
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
        ],
        win_fonts,
        &["simsun.ttc", "STSONG.TTF", "msmincho.ttc"],
    ));
    list
}

pub(super) fn cjk_serif_bold_candidates(bundled: Option<&Path>, win_fonts: &Path) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(root) = bundled {
        list.push(root.join("NotoSerifCJKsc-Bold.otf"));
    }
    list.extend(paths(
        &[
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
            "/usr/share/fonts/noto-cjk/NotoSerifCJK-Bold.ttc",
            "/usr/share/texlive/texmf-dist/fonts/opentype/public/fandol/FandolSong-Bold.otf",
            "/System/Library/Fonts/Supplemental/Songti.ttc",
        ],
        win_fonts,
        &["simsunb.ttf", "simsun.ttc", "STSONG.TTF"],
    ));
    list
}

pub(super) fn latin_sans_candidates(
    win_fonts: &Path,
) -> (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
    let regular = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/croscore/Arimo-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            "/usr/share/fonts/fonts-go/Go-Regular.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
        ],
        win_fonts,
        &["arial.ttf", "segoeui.ttf"],
    );
    let bold = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/croscore/Arimo-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
            "/usr/share/fonts/fonts-go/Go-Bold.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/System/Library/Fonts/HelveticaNeue.ttc",
        ],
        win_fonts,
        &["arialbd.ttf", "segoeuib.ttf"],
    );
    let italic = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSans-Italic.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-Italic.ttf",
            "/usr/share/fonts/truetype/croscore/Arimo-Italic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-RI.ttf",
            "/usr/share/fonts/fonts-go/Go-Italic.ttf",
            "/System/Library/Fonts/Supplemental/Arial Italic.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
        ],
        win_fonts,
        &["ariali.ttf", "segoeuii.ttf"],
    );
    let bold_italic = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSans-BoldItalic.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSans-BoldItalic.ttf",
            "/usr/share/fonts/truetype/croscore/Arimo-BoldItalic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-BoldOblique.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-BI.ttf",
            "/usr/share/fonts/fonts-go/Go-Bold-Italic.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold Italic.ttf",
            "/System/Library/Fonts/HelveticaNeue.ttc",
        ],
        win_fonts,
        &["arialbi.ttf", "segoeuiz.ttf"],
    );
    (regular, bold, italic, bold_italic)
}

pub(super) fn latin_serif_candidates(
    win_fonts: &Path,
) -> (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
    let regular = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSerif-Regular.ttf",
            "/usr/share/fonts/truetype/croscore/Tinos-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSerif.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman.ttf",
            "/System/Library/Fonts/Times.ttc",
        ],
        win_fonts,
        &["times.ttf", "georgia.ttf", "cambria.ttc"],
    );
    let bold = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Bold.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSerif-Bold.ttf",
            "/usr/share/fonts/truetype/croscore/Tinos-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Bold.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSerifBold.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Bold.ttf",
            "/System/Library/Fonts/Times.ttc",
        ],
        win_fonts,
        &["timesbd.ttf", "georgiab.ttf", "cambriab.ttf"],
    );
    let italic = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSerif-Italic.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSerif-Italic.ttf",
            "/usr/share/fonts/truetype/croscore/Tinos-Italic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif-Italic.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSerifItalic.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Italic.ttf",
            "/System/Library/Fonts/Times.ttc",
        ],
        win_fonts,
        &["timesi.ttf", "georgiai.ttf", "cambriai.ttf"],
    );
    let bold_italic = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationSerif-BoldItalic.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationSerif-BoldItalic.ttf",
            "/usr/share/fonts/truetype/croscore/Tinos-BoldItalic.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif-BoldItalic.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSerifBoldItalic.ttf",
            "/System/Library/Fonts/Supplemental/Times New Roman Bold Italic.ttf",
            "/System/Library/Fonts/Times.ttc",
        ],
        win_fonts,
        &["timesbi.ttf", "georgiaz.ttf", "cambriaz.ttf"],
    );
    (regular, bold, italic, bold_italic)
}

pub(super) fn mono_candidates(win_fonts: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let regular = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/croscore/Cousine-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/fonts-go/Go-Mono.ttf",
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/Monaco.ttf",
        ],
        win_fonts,
        &["cour.ttf", "consola.ttf"],
    );
    let bold = paths(
        &[
            "/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf",
            "/usr/share/fonts/truetype/liberation2/LiberationMono-Bold.ttf",
            "/usr/share/fonts/truetype/croscore/Cousine-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
            "/usr/share/fonts/fonts-go/Go-Mono-Bold.ttf",
            "/System/Library/Fonts/Menlo.ttc",
        ],
        win_fonts,
        &["courbd.ttf", "consolab.ttf"],
    );
    (regular, bold)
}
