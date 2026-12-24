//! Anchored self-drawn dropdown menus (`File`, `Export`, `Toolbox`, `More`, `Zoom`, `Docs`).

mod context_menu;
mod popup;

use crate::commands::{Cmd, MenuKind, NavCmd, OpenMenu, PrefCmd, QuickExportTarget, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{Rect, Ui};
use egui_phosphor::regular as ph;
use std::path::PathBuf;

pub(crate) use popup::show_menu_popup;

/// Snapshot of app state read when building dropdown menu entries.
pub(crate) struct MenuContext<'a> {
    pub tabs: &'a [DocumentTab],
    pub active_tab: usize,
    pub recent_files: &'a [PathBuf],
    pub mode: WorkspaceMode,
    pub auto_ocr: bool,
    pub show_ocr_overlay: bool,
    pub focus_mode: bool,
    pub locale: Locale,
    pub palette: Palette,
}

/// One row inside a self-drawn dropdown menu.
pub(super) struct MenuEntry {
    pub icon: &'static str,
    pub label: String,
    pub shortcut: &'static str,
    pub checked: bool,
    pub enabled: bool,
    pub divider_before: bool,
    pub cmd: Cmd,
}

impl MenuEntry {
    fn item(
        icon: &'static str,
        label: impl Into<String>,
        shortcut: &'static str,
        cmd: Cmd,
    ) -> Self {
        Self {
            icon,
            label: label.into(),
            shortcut,
            checked: false,
            enabled: true,
            divider_before: false,
            cmd,
        }
    }

    fn checked(mut self, v: bool) -> Self {
        self.checked = v;
        self
    }

    fn enabled(mut self, v: bool) -> Self {
        self.enabled = v;
        self
    }

    fn divider(mut self) -> Self {
        self.divider_before = true;
        self
    }
}

pub(super) fn build_entries(kind: &MenuKind, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    match kind {
        MenuKind::File => build_file_entries(ctx),
        MenuKind::Export => build_export_entries(ctx),
        MenuKind::Toolbox => build_toolbox_entries(ctx),
        MenuKind::More => build_more_entries(ctx),
        MenuKind::Zoom => build_zoom_entries(ctx),
        MenuKind::Docs => build_docs_entries(ctx),
        MenuKind::Context(target) => context_menu::build_context_entries(target, ctx),
    }
}

fn build_file_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let has_doc = ctx.tabs.get(ctx.active_tab).is_some();
    let mut list = vec![
        MenuEntry::item(
            ph::FOLDER_OPEN,
            l.pick("打开 PDF…", "Open PDF…"),
            "Ctrl+O",
            Cmd::OpenDialog,
        ),
        MenuEntry::item(
            ph::FLOPPY_DISK,
            l.pick("保存", "Save"),
            "Ctrl+S",
            Cmd::SaveDocument,
        )
        .enabled(has_doc)
        .divider(),
        MenuEntry::item(
            ph::FLOPPY_DISK_BACK,
            l.pick("另存为…", "Save As…"),
            "Ctrl+Shift+S",
            Cmd::Nav(NavCmd::SaveDocumentAs),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::PRINTER,
            l.pick("打印…", "Print…"),
            "Ctrl+P",
            Cmd::Nav(NavCmd::PrintDocument),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::INFO,
            l.pick("文档属性", "Document Properties"),
            "Ctrl+D",
            Cmd::ShowProperties,
        )
        .enabled(has_doc),
    ];
    if has_doc {
        list.push(
            MenuEntry::item(
                ph::X,
                l.pick("关闭当前文档", "Close Document"),
                "Ctrl+W",
                Cmd::CloseTab(ctx.active_tab),
            )
            .divider(),
        );
    }
    for (idx, path) in ctx.recent_files.iter().take(5).enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |s| s.to_string_lossy().into_owned(),
        );
        let mut e = MenuEntry::item(
            ph::CLOCK_COUNTER_CLOCKWISE,
            name,
            "",
            Cmd::OpenRecent(path.clone()),
        );
        if idx == 0 {
            e = e.divider();
        }
        list.push(e);
    }
    list
}

fn build_export_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let has_doc = ctx.tabs.get(ctx.active_tab).is_some();
    vec![
        MenuEntry::item(
            ph::FILE_MD,
            l.pick("导出 Markdown (.md)", "Export Markdown (.md)"),
            "",
            Cmd::QuickExport(QuickExportTarget::Markdown),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::FILE_DOC,
            l.pick("导出 Word (.docx)", "Export Word (.docx)"),
            "",
            Cmd::QuickExport(QuickExportTarget::Docx),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::FILE_XLS,
            l.pick("导出 Excel (.xlsx)", "Export Excel (.xlsx)"),
            "",
            Cmd::QuickExport(QuickExportTarget::Xlsx),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::IMAGES,
            l.pick("导出高清图片", "Export Images"),
            "",
            Cmd::QuickExport(QuickExportTarget::Images),
        )
        .enabled(has_doc),
        MenuEntry::item(
            ph::ARCHIVE,
            l.pick("导出 PDF/A 归档", "Export PDF/A Archive"),
            "",
            Cmd::QuickExport(QuickExportTarget::PdfA),
        )
        .enabled(has_doc)
        .divider(),
    ]
}

fn build_toolbox_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    vec![
        MenuEntry::item(
            ph::ARROWS_LEFT_RIGHT,
            l.pick("格式转换与 PDF/A", "Convert & PDF/A"),
            "",
            Cmd::SetWorkspaceMode(WorkspaceMode::Convert),
        )
        .checked(ctx.mode == WorkspaceMode::Convert),
        MenuEntry::item(
            ph::SHIELD_CHECK,
            l.pick("安全加密与数字签名", "Security & Signatures"),
            "",
            Cmd::SetWorkspaceMode(WorkspaceMode::Security),
        )
        .checked(ctx.mode == WorkspaceMode::Security),
        MenuEntry::item(
            ph::GIT_DIFF,
            l.pick("多文档对比", "Document Compare"),
            "",
            Cmd::SetWorkspaceMode(WorkspaceMode::Diff),
        )
        .checked(ctx.mode == WorkspaceMode::Diff),
        MenuEntry::item(
            ph::STACK,
            l.pick("批处理工作台", "Batch Workflow"),
            "",
            Cmd::SetWorkspaceMode(WorkspaceMode::Batch),
        )
        .checked(ctx.mode == WorkspaceMode::Batch),
    ]
}

fn build_more_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let has_doc = ctx.tabs.get(ctx.active_tab).is_some();
    vec![
        MenuEntry::item(
            ph::COMMAND,
            l.pick("命令面板", "Command Palette"),
            "Ctrl+Shift+P",
            Cmd::TogglePalette,
        ),
        MenuEntry::item(
            ph::CORNERS_OUT,
            l.pick("专注模式", "Focus Mode"),
            "F8",
            Cmd::Pref(PrefCmd::ToggleFocusMode),
        )
        .checked(ctx.focus_mode)
        .enabled(has_doc || ctx.focus_mode),
        MenuEntry::item(
            ph::SCAN,
            l.pick("离线 OCR 识别本页", "OCR Current Page"),
            "",
            Cmd::OcrCurrentPage,
        )
        .enabled(has_doc)
        .divider(),
        MenuEntry::item(
            ph::MAGIC_WAND,
            l.pick("自动识别扫描页 (Auto-OCR)", "Auto-OCR Scanned Pages"),
            "",
            Cmd::ToggleAutoOcr,
        )
        .checked(ctx.auto_ocr),
        MenuEntry::item(
            ph::BOUNDING_BOX,
            l.pick("显示 OCR 识别框", "Show OCR Overlay"),
            "",
            Cmd::ToggleOcrOverlay,
        )
        .checked(ctx.show_ocr_overlay),
        MenuEntry::item(
            ph::TRANSLATE,
            l.pick("切换界面语言 (中文 / EN)", "Switch Language (ZH / EN)"),
            "",
            Cmd::ToggleLocale,
        )
        .divider(),
        MenuEntry::item(
            ph::GEAR_SIX,
            l.pick("偏好设置", "Preferences"),
            "Ctrl+,",
            Cmd::Pref(PrefCmd::ToggleSettings),
        ),
        MenuEntry::item(
            ph::QUESTION,
            l.pick("快捷键与帮助", "Shortcuts & Help"),
            "",
            Cmd::Pref(PrefCmd::ToggleHelp),
        ),
    ]
}

fn build_zoom_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let active = ctx.tabs.get(ctx.active_tab);
    let cur_zoom = active.map_or(1.0, |t| t.layout.zoom);
    let cur_fit = active.map_or(crate::canvas::layout::FitMode::Manual, |t| t.layout.fit);
    let mut list = vec![
        MenuEntry::item(
            ph::ARROWS_HORIZONTAL,
            l.pick("适合页宽", "Fit Width"),
            "Ctrl+1",
            Cmd::FitWidth,
        )
        .checked(cur_fit == crate::canvas::layout::FitMode::FitWidth),
        MenuEntry::item(
            ph::ARROWS_OUT_SIMPLE,
            l.pick("适合整页", "Fit Page"),
            "Ctrl+0",
            Cmd::FitPage,
        )
        .checked(cur_fit == crate::canvas::layout::FitMode::FitPage),
    ];
    for (i, pct) in [50u32, 75, 100, 125, 150, 200, 300, 400]
        .into_iter()
        .enumerate()
    {
        let z = pct as f32 / 100.0;
        let is_cur =
            cur_fit == crate::canvas::layout::FitMode::Manual && (cur_zoom - z).abs() < 0.02;
        let mut e = MenuEntry::item(ph::MAGNIFYING_GLASS, format!("{pct}%"), "", Cmd::SetZoom(z))
            .checked(is_cur);
        if i == 0 {
            e = e.divider();
        }
        list.push(e);
    }
    list
}

fn build_docs_entries(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let mut list: Vec<MenuEntry> = ctx
        .tabs
        .iter()
        .enumerate()
        .map(|(idx, tab)| {
            MenuEntry::item(ph::FILE_PDF, tab.title.clone(), "", Cmd::SwitchTab(idx))
                .checked(idx == ctx.active_tab)
        })
        .collect();
    list.push(
        MenuEntry::item(
            ph::FOLDER_OPEN,
            l.pick("打开 PDF…", "Open PDF…"),
            "Ctrl+O",
            Cmd::OpenDialog,
        )
        .divider(),
    );
    list
}

/// Show the active anchored popup menu, clearing `*open_menu` when dismissed or chosen.
pub(crate) fn show_active_menu(
    ui: &Ui,
    screen: Rect,
    open_menu: &mut Option<OpenMenu>,
    ctx: &MenuContext<'_>,
) -> Option<Cmd> {
    show_menu_popup(ui, screen, open_menu, ctx)
}
