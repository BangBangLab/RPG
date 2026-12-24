//! Unified 9-scenario right-click context menu entry builder sharing the self-drawn popup renderer.

use super::{MenuContext, MenuEntry};
use crate::canvas::layout::ViewMode;
use crate::commands::{Cmd, ContextMenuTarget, FormMode, NavCmd, PointerTool, WorkspaceMode};
use crate::tab::SelectedEditObject;
use egui_phosphor::regular as ph;
use rpg_model::LinkTarget;

/// Build context menu entries for any of the 9 right-click interaction scenarios.
pub(super) fn build_context_entries(
    target: &ContextMenuTarget,
    ctx: &MenuContext<'_>,
) -> Vec<MenuEntry> {
    match target {
        ContextMenuTarget::CanvasBlank => build_canvas_blank(ctx),
        ContextMenuTarget::Selection => build_selection(ctx),
        ContextMenuTarget::Link(link) => build_link(link, ctx),
        ContextMenuTarget::Annotation(id) => build_annotation(*id, ctx),
        ContextMenuTarget::EditObject(sel) => build_edit_object(*sel, ctx),
        ContextMenuTarget::FormField(_key) => build_form_field(ctx),
        ContextMenuTarget::SidebarDoc(idx) => build_sidebar_doc(*idx, ctx),
        ContextMenuTarget::PageThumb(idx) => build_page_thumb(*idx, ctx),
        ContextMenuTarget::OutlineNode { page, top_y } => build_outline_node(*page, *top_y, ctx),
    }
}

fn build_canvas_blank(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let active = ctx.tabs.get(ctx.active_tab);
    let vm = active.map_or(ViewMode::ContinuousSingle, |t| t.layout.view_mode);
    vec![
        MenuEntry::item(
            ph::ARROWS_HORIZONTAL,
            l.pick("适合页宽", "Fit Width"),
            "Ctrl+1",
            Cmd::FitWidth,
        ),
        MenuEntry::item(
            ph::ARROWS_OUT_SIMPLE,
            l.pick("适合整页", "Fit Page"),
            "Ctrl+0",
            Cmd::FitPage,
        ),
        MenuEntry::item(
            ph::ARROW_CLOCKWISE,
            l.pick("视图顺时针旋转 90°", "Rotate View CW"),
            "",
            Cmd::Nav(NavCmd::RotateView(90)),
        )
        .divider(),
        MenuEntry::item(
            ph::ARROW_COUNTER_CLOCKWISE,
            l.pick("视图逆时针旋转 90°", "Rotate View CCW"),
            "",
            Cmd::Nav(NavCmd::RotateView(-90)),
        ),
        MenuEntry::item(
            ph::SCROLL,
            l.pick("连续单页", "Continuous Single"),
            "",
            Cmd::Nav(NavCmd::SetViewMode(ViewMode::ContinuousSingle)),
        )
        .checked(vm == ViewMode::ContinuousSingle)
        .divider(),
        MenuEntry::item(
            ph::FILE,
            l.pick("单页视图", "Single Page"),
            "",
            Cmd::Nav(NavCmd::SetViewMode(ViewMode::SinglePage)),
        )
        .checked(vm == ViewMode::SinglePage),
        MenuEntry::item(
            ph::COLUMNS,
            l.pick("双页对开", "Facing Spread"),
            "",
            Cmd::Nav(NavCmd::SetViewMode(ViewMode::ContinuousFacing)),
        )
        .checked(vm == ViewMode::ContinuousFacing),
        MenuEntry::item(
            ph::BOOK_OPEN_TEXT,
            l.pick("封面双页对开", "Cover Facing Spread"),
            "",
            Cmd::Nav(NavCmd::SetViewMode(ViewMode::ContinuousFacingCover)),
        )
        .checked(vm == ViewMode::ContinuousFacingCover),
        MenuEntry::item(
            ph::SELECTION_ALL,
            l.pick("全选本页文本", "Select Page Text"),
            "Ctrl+A",
            Cmd::Nav(NavCmd::SelectAllText),
        )
        .divider(),
        MenuEntry::item(
            ph::PRINTER,
            l.pick("打印文档…", "Print Document…"),
            "Ctrl+P",
            Cmd::Nav(NavCmd::PrintDocument),
        ),
        MenuEntry::item(
            ph::INFO,
            l.pick("文档属性", "Document Properties"),
            "Ctrl+D",
            Cmd::ShowProperties,
        ),
    ]
}

fn build_selection(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let can_copy = ctx
        .tabs
        .get(ctx.active_tab)
        .is_some_and(|t| t.doc.security_info().can_copy());
    let can_annot = ctx
        .tabs
        .get(ctx.active_tab)
        .is_some_and(|t| t.doc.security_info().can_annotate());
    let can_mod = ctx
        .tabs
        .get(ctx.active_tab)
        .is_some_and(|t| t.doc.security_info().can_modify());
    vec![
        MenuEntry::item(
            ph::COPY,
            l.pick("复制文本", "Copy Text"),
            "Ctrl+C",
            Cmd::CopySelection,
        )
        .enabled(can_copy),
        MenuEntry::item(
            ph::MAGNIFYING_GLASS,
            l.pick("在文档中查找所选文本", "Search Selected Text"),
            "",
            Cmd::Nav(NavCmd::SearchSelectedText),
        ),
        MenuEntry::item(
            ph::HIGHLIGHTER,
            l.pick("高亮标记", "Highlight"),
            "",
            Cmd::MarkupSelection(PointerTool::Highlight),
        )
        .enabled(can_annot)
        .divider(),
        MenuEntry::item(
            ph::TEXT_UNDERLINE,
            l.pick("下划线", "Underline"),
            "",
            Cmd::MarkupSelection(PointerTool::Underline),
        )
        .enabled(can_annot),
        MenuEntry::item(
            ph::TEXT_STRIKETHROUGH,
            l.pick("删除线", "Strikeout"),
            "",
            Cmd::MarkupSelection(PointerTool::StrikeOut),
        )
        .enabled(can_annot),
        MenuEntry::item(
            ph::PROHIBIT,
            l.pick("标记密文脱敏", "Mark for Redaction"),
            "",
            Cmd::MarkupSelection(PointerTool::Redact),
        )
        .enabled(can_mod)
        .divider(),
    ]
}

fn build_link(link: &LinkTarget, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    match link {
        LinkTarget::Page { page, top } => vec![MenuEntry::item(
            ph::ARROW_RIGHT,
            format!(
                "{} P.{}",
                l.pick("跳转到目标页", "Go to Target Page"),
                page.to_number()
            ),
            "",
            Cmd::GoToPage(*page, *top),
        )],
        LinkTarget::Uri(url) => vec![MenuEntry::item(
            ph::COPY,
            l.pick("复制链接地址", "Copy Link Address"),
            "",
            Cmd::Nav(NavCmd::CopyText(url.clone())),
        )],
    }
}

fn build_annotation(id: rpg_model::AnnotId, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let can_annot = ctx
        .tabs
        .get(ctx.active_tab)
        .is_some_and(|t| t.doc.security_info().can_annotate());
    vec![
        MenuEntry::item(
            ph::CHAT_TEXT,
            l.pick("在侧栏查看/编辑批注", "Inspect/Edit Note in Sidebar"),
            "",
            Cmd::Nav(NavCmd::FocusAnnotation(id)),
        ),
        MenuEntry::item(
            ph::TRASH,
            l.pick("删除此批注", "Delete Annotation"),
            "Del",
            Cmd::DeleteAnnotation(id),
        )
        .enabled(can_annot)
        .divider(),
    ]
}

fn build_edit_object(sel: SelectedEditObject, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let mut list = Vec::new();
    if matches!(sel, SelectedEditObject::Image(_)) {
        list.push(MenuEntry::item(
            ph::IMAGE,
            l.pick("替换此图像…", "Replace Image…"),
            "",
            Cmd::ReplaceSelectedEditImageDialog,
        ));
    }
    list.push(MenuEntry::item(
        ph::TRASH,
        l.pick("删除选中对象", "Delete Selected Object"),
        "Del",
        Cmd::DeleteSelectedEditObject,
    ));
    list.push(
        MenuEntry::item(
            ph::BOOK_OPEN_TEXT,
            l.pick("退出编辑返回阅读", "Return to Read Mode"),
            "",
            Cmd::SetWorkspaceMode(WorkspaceMode::Read),
        )
        .divider(),
    );
    list
}

fn build_form_field(ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    vec![
        MenuEntry::item(
            ph::TRASH,
            l.pick("删除此表单字段", "Delete Form Field"),
            "Del",
            Cmd::DeleteSelectedFormField,
        ),
        MenuEntry::item(
            ph::CHECK_SQUARE_OFFSET,
            l.pick("切换到填写表单预览", "Switch to Fill Form"),
            "",
            Cmd::SetFormMode(FormMode::Fill),
        )
        .divider(),
    ]
}

fn build_sidebar_doc(idx: usize, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let Some(tab) = ctx.tabs.get(idx) else {
        return Vec::new();
    };
    let is_active = idx == ctx.active_tab;
    let mut list = Vec::new();
    if is_active {
        list.push(MenuEntry::item(
            ph::FLOPPY_DISK,
            l.pick("保存", "Save"),
            "Ctrl+S",
            Cmd::SaveDocument,
        ));
        list.push(MenuEntry::item(
            ph::FLOPPY_DISK_BACK,
            l.pick("另存为…", "Save As…"),
            "Ctrl+Shift+S",
            Cmd::Nav(NavCmd::SaveDocumentAs),
        ));
    } else {
        list.push(MenuEntry::item(
            ph::ARROW_RIGHT,
            l.pick("切换到此文档", "Switch to Document"),
            "",
            Cmd::SwitchTab(idx),
        ));
    }
    if let Some(p) = &tab.path {
        list.push(
            MenuEntry::item(
                ph::COPY,
                l.pick("复制文件路径", "Copy File Path"),
                "",
                Cmd::Nav(NavCmd::CopyText(p.display().to_string())),
            )
            .divider(),
        );
    }
    if is_active {
        list.push(MenuEntry::item(
            ph::INFO,
            l.pick("文档属性", "Document Properties"),
            "Ctrl+D",
            Cmd::ShowProperties,
        ));
    }
    list.push(
        MenuEntry::item(
            ph::X,
            l.pick("关闭此文档", "Close Document"),
            if is_active { "Ctrl+W" } else { "" },
            Cmd::CloseTab(idx),
        )
        .divider(),
    );
    if ctx.tabs.len() > 1 {
        list.push(MenuEntry::item(
            ph::X_CIRCLE,
            l.pick("关闭其他文档", "Close Other Documents"),
            "",
            Cmd::Nav(NavCmd::CloseOtherTabs(idx)),
        ));
    }
    list
}

fn build_page_thumb(idx: usize, ctx: &MenuContext<'_>) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let active = ctx.tabs.get(ctx.active_tab);
    let can_assemble = active.is_some_and(|t| t.doc.security_info().can_assemble());
    let struct_ok = can_assemble && active.is_some_and(|t| !t.doc.is_encrypted());
    let total = active.map_or(0, |t| {
        t.overlay
            .page_plan()
            .map_or(t.doc.page_count(), |p| p.len())
    });
    vec![
        MenuEntry::item(
            ph::ARROW_CLOCKWISE,
            l.pick("顺时针旋转 90°", "Rotate Page CW"),
            "",
            Cmd::RotatePage(idx, 90),
        )
        .enabled(can_assemble),
        MenuEntry::item(
            ph::ARROW_COUNTER_CLOCKWISE,
            l.pick("逆时针旋转 90°", "Rotate Page CCW"),
            "",
            Cmd::RotatePage(idx, -90),
        )
        .enabled(can_assemble),
        MenuEntry::item(
            ph::FILE_PLUS,
            l.pick("在此页后插入空白页", "Insert Blank Page After"),
            "",
            Cmd::InsertBlankPage((idx + 1).min(total)),
        )
        .enabled(struct_ok)
        .divider(),
        MenuEntry::item(
            ph::FILES,
            l.pick("从外部 PDF 插入页面…", "Insert from External PDF…"),
            "",
            Cmd::OpenExternalInsertModal(false),
        )
        .enabled(struct_ok),
        MenuEntry::item(
            ph::EXPORT,
            l.pick("提取选中页…", "Extract Selected Pages…"),
            "",
            Cmd::ExtractSelectedPages,
        ),
        MenuEntry::item(
            ph::TRASH,
            l.pick("删除此页", "Delete Page"),
            "",
            Cmd::DeletePage(idx),
        )
        .enabled(struct_ok && total > 1)
        .divider(),
    ]
}

fn build_outline_node(
    page: Option<rpg_model::PageIndex>,
    top_y: Option<f32>,
    ctx: &MenuContext<'_>,
) -> Vec<MenuEntry> {
    let l = ctx.locale;
    let mut list = Vec::new();
    if let Some(p) = page {
        list.push(MenuEntry::item(
            ph::ARROW_RIGHT,
            format!(
                "{} P.{}",
                l.pick("跳转到章节", "Jump to Section"),
                p.to_number()
            ),
            "",
            Cmd::GoToPage(p, top_y),
        ));
    }
    list.push(MenuEntry::item(
        ph::ARROW_LINE_UP,
        l.pick("回到文档首页", "Go to First Page"),
        "Home",
        Cmd::Nav(NavCmd::FirstPage),
    ));
    list
}
