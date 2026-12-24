//! Fuzzy searchable Command Palette (`Ctrl+Shift+P`) modal widget.

use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Key, Modifiers};

/// Static catalog entry exposed in the Command Palette.
pub(crate) struct PaletteEntry {
    pub zh: &'static str,
    pub en: &'static str,
    pub shortcut: &'static str,
    pub cmd: Cmd,
}

/// Return all searchable commands for the Command Palette.
#[must_use]
pub(crate) fn palette_entries() -> Vec<PaletteEntry> {
    vec![
        PaletteEntry {
            zh: "打开 PDF 文件",
            en: "Open PDF File",
            shortcut: "Ctrl+O",
            cmd: Cmd::OpenDialog,
        },
        PaletteEntry {
            zh: "保存文档（智能增量 / 结构写盘）",
            en: "Save Document (Incremental / Rewrite)",
            shortcut: "Ctrl+S",
            cmd: Cmd::SaveDocument,
        },
        PaletteEntry {
            zh: "切换到阅读模式",
            en: "Switch to Read Mode",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Read),
        },
        PaletteEntry {
            zh: "切换到编辑 PDF 模式（原地编辑文字与图像）",
            en: "Switch to Edit PDF Mode (Direct Text & Image Editing)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Edit),
        },
        PaletteEntry {
            zh: "编辑 PDF：添加原生文字块",
            en: "Edit PDF: Add Native Text Block",
            shortcut: "",
            cmd: Cmd::SetEditTool(crate::commands::EditTool::AddText),
        },
        PaletteEntry {
            zh: "编辑 PDF：插入图像...",
            en: "Edit PDF: Insert Image...",
            shortcut: "",
            cmd: Cmd::InsertEditImageDialog,
        },
        PaletteEntry {
            zh: "切换到批注与脱敏模式",
            en: "Switch to Annotate & Redact Mode",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Annotate),
        },
        PaletteEntry {
            zh: "切换到页面组织器（插入/替换/合并/拆分/重排/旋转）",
            en: "Switch to Page Organizer (Insert / Replace / Merge / Split)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Organize),
        },
        PaletteEntry {
            zh: "从外部 PDF 插入页面到当前位置...",
            en: "Insert Pages from External PDF...",
            shortcut: "",
            cmd: Cmd::OpenExternalInsertModal(false),
        },
        PaletteEntry {
            zh: "用外部 PDF 页面替换当前选中页...",
            en: "Replace Selected Pages from External PDF...",
            shortcut: "",
            cmd: Cmd::OpenExternalInsertModal(true),
        },
        PaletteEntry {
            zh: "插入本地图片作为新页面...",
            en: "Insert Local Images as New Pages...",
            shortcut: "",
            cmd: Cmd::InsertImagePagesDialog,
        },
        PaletteEntry {
            zh: "切换到交互式表单：填写表单",
            en: "Forms: Switch to Fill Form",
            shortcut: "",
            cmd: Cmd::SetFormMode(crate::commands::FormMode::Fill),
        },
        PaletteEntry {
            zh: "切换到交互式表单：设计表单 (Prepare Form)",
            en: "Forms: Switch to Prepare Form Designer",
            shortcut: "",
            cmd: Cmd::SetFormMode(crate::commands::FormMode::Design),
        },
        PaletteEntry {
            zh: "切换到格式转换工作台（PDF 双向转换）",
            en: "Switch to Convert Studio (Bidirectional Conversion)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Convert),
        },
        PaletteEntry {
            zh: "切换到安全与签名工作台（加密 / 权限 / 数字签名 / 验签）",
            en: "Switch to Security & Signatures Studio (Encrypt / Sign / Verify)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Security),
        },
        PaletteEntry {
            zh: "切换到文档对比工作台（双文档并排与热力图 Diff）",
            en: "Switch to Document Diff Studio (Side-by-Side & Visual Heatmap)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Diff),
        },
        PaletteEntry {
            zh: "切换到批处理工作台（多步骤批量文档流水线）",
            en: "Switch to Batch Processing Studio (Multi-Step Pipeline)",
            shortcut: "",
            cmd: Cmd::SetWorkspaceMode(WorkspaceMode::Batch),
        },
        PaletteEntry {
            zh: "运行 ISO 19005 PDF/A 合规预检",
            en: "Run ISO 19005 PDF/A Preflight Audit",
            shortcut: "",
            cmd: Cmd::RunPdfAAudit,
        },
        PaletteEntry {
            zh: "导出当前 PDF 为 PDF/A 归档",
            en: "Export Active PDF to PDF/A Archive",
            shortcut: "",
            cmd: Cmd::ExportActivePdfA,
        },
        PaletteEntry {
            zh: "加密当前 PDF（AES-256 / 权限控制）",
            en: "Encrypt Active PDF (AES-256 / Permissions)",
            shortcut: "",
            cmd: Cmd::EncryptActivePdf,
        },
        PaletteEntry {
            zh: "移除 PDF 加密（需所有者密码）",
            en: "Unlock & Remove PDF Encryption (Owner Password)",
            shortcut: "",
            cmd: Cmd::DecryptActivePdf,
        },
        PaletteEntry {
            zh: "数字签名当前 PDF（PAdES / PKCS#7）",
            en: "Digitally Sign Active PDF (PAdES / PKCS#7)",
            shortcut: "",
            cmd: Cmd::SignActivePdf,
        },
        PaletteEntry {
            zh: "重新验证数字签名",
            en: "Re-verify Digital Signatures",
            shortcut: "",
            cmd: Cmd::VerifyActiveSignatures,
        },
        PaletteEntry {
            zh: "离线生成自签 X.509 签名证书 (.p12)",
            en: "Generate Offline Self-Signed Certificate (.p12)",
            shortcut: "",
            cmd: Cmd::GenerateSelfSignedCert,
        },
        PaletteEntry {
            zh: "导入受信任根 CA 证书到离线信任库",
            en: "Import Trusted CA Certificate to Offline TrustStore",
            shortcut: "",
            cmd: Cmd::ImportTrustCa,
        },
        PaletteEntry {
            zh: "导出当前 PDF（MD / Word / HTML / Excel / 图像）",
            en: "Export Active PDF (MD / DOCX / HTML / XLSX / Images)",
            shortcut: "",
            cmd: Cmd::ExportActivePdf,
        },
        PaletteEntry {
            zh: "从文档创建 PDF（Markdown / Word / HTML / Excel / CSV）",
            en: "Create PDF from Document (MD / DOCX / HTML / XLSX / CSV)",
            shortcut: "",
            cmd: Cmd::CreatePdfFromDocuments,
        },
        PaletteEntry {
            zh: "从图像 / 多页 TIFF / SVG 合成 PDF",
            en: "Create PDF from Images / Multi-page TIFF / SVG",
            shortcut: "",
            cmd: Cmd::CreatePdfFromImages,
        },
        PaletteEntry {
            zh: "应用密文脱敏（永久抹除底层文字与像素）",
            en: "Apply Redactions (Permanent Erasure)",
            shortcut: "",
            cmd: Cmd::PromptApplyRedactions,
        },
        PaletteEntry {
            zh: "查找文档文字",
            en: "Find in Document",
            shortcut: "Ctrl+F",
            cmd: Cmd::ToggleFind,
        },
        PaletteEntry {
            zh: "识别当前页文字（离线 OCR）",
            en: "OCR Current Page (Offline)",
            shortcut: "Ctrl+Shift+O",
            cmd: Cmd::OcrCurrentPage,
        },
        PaletteEntry {
            zh: "后台识别整本扫描 PDF（离线 OCR）",
            en: "OCR Entire Document in Background",
            shortcut: "",
            cmd: Cmd::OcrWholeDocument,
        },
        PaletteEntry {
            zh: "切换视口自动 OCR",
            en: "Toggle Viewport Auto-OCR",
            shortcut: "",
            cmd: Cmd::ToggleAutoOcr,
        },
        PaletteEntry {
            zh: "切换 OCR 置信度检视层",
            en: "Toggle OCR Confidence Overlay",
            shortcut: "",
            cmd: Cmd::ToggleOcrOverlay,
        },
        PaletteEntry {
            zh: "适应页面宽度",
            en: "Fit to Page Width",
            shortcut: "Ctrl+1",
            cmd: Cmd::FitWidth,
        },
        PaletteEntry {
            zh: "适应整页显示",
            en: "Fit Whole Page",
            shortcut: "Ctrl+0",
            cmd: Cmd::FitPage,
        },
        PaletteEntry {
            zh: "实际大小（100%）",
            en: "Actual Size (100%)",
            shortcut: "",
            cmd: Cmd::ZoomReset,
        },
        PaletteEntry {
            zh: "切换单页 / 双页对开视图",
            en: "Toggle Single / Facing Two-Page View",
            shortcut: "",
            cmd: Cmd::ToggleFacingMode,
        },
        PaletteEntry {
            zh: "切换纸张阅读滤镜（白底 / 护眼 / 夜间反色）",
            en: "Cycle Paper Reading Mode (Normal / Sepia / Dark)",
            shortcut: "",
            cmd: Cmd::CycleRenderTheme,
        },
        PaletteEntry {
            zh: "切换界面亮暗主题",
            en: "Toggle UI Light / Dark Theme",
            shortcut: "",
            cmd: Cmd::ToggleUiTheme,
        },
        PaletteEntry {
            zh: "切换界面语言（简体中文 / English）",
            en: "Switch Language (Chinese / English)",
            shortcut: "",
            cmd: Cmd::ToggleLocale,
        },
        PaletteEntry {
            zh: "查看文档属性",
            en: "Document Properties",
            shortcut: "Ctrl+D",
            cmd: Cmd::ShowProperties,
        },
        PaletteEntry {
            zh: "撤销",
            en: "Undo",
            shortcut: "Ctrl+Z",
            cmd: Cmd::Undo,
        },
        PaletteEntry {
            zh: "重做",
            en: "Redo",
            shortcut: "Ctrl+Y",
            cmd: Cmd::Redo,
        },
    ]
}

/// Interactive fuzzy Command Palette modal state.
#[derive(Default)]
pub(crate) struct CommandPalette {
    pub visible: bool,
    pub query: String,
    pub selected: usize,
}

impl CommandPalette {
    /// Open and focus the command palette.
    pub fn open(&mut self) {
        self.visible = true;
        self.query.clear();
        self.selected = 0;
    }

    /// Close the command palette.
    pub fn close(&mut self) {
        self.visible = false;
        self.query.clear();
        self.selected = 0;
    }

    /// Draw the palette modal and return any chosen [`Cmd`].
    pub fn show(&mut self, ctx: &egui::Context, locale: Locale, palette: Palette) -> Option<Cmd> {
        if !self.visible {
            return None;
        }
        let entries = palette_entries();
        let needle = self.query.trim().to_ascii_lowercase();
        let filtered: Vec<&PaletteEntry> = entries
            .iter()
            .filter(|e| {
                needle.is_empty()
                    || e.zh.to_ascii_lowercase().contains(&needle)
                    || e.en.to_ascii_lowercase().contains(&needle)
            })
            .collect();

        if !filtered.is_empty() {
            self.selected = self.selected.min(filtered.len() - 1);
        } else {
            self.selected = 0;
        }

        let mut chosen: Option<Cmd> = None;
        let mut close_now = false;

        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                close_now = true;
            } else if i.consume_key(Modifiers::NONE, Key::ArrowDown) && !filtered.is_empty() {
                self.selected = (self.selected + 1) % filtered.len();
            } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) && !filtered.is_empty() {
                self.selected = (self.selected + filtered.len() - 1) % filtered.len();
            } else if i.consume_key(Modifiers::NONE, Key::Enter)
                && let Some(entry) = filtered.get(self.selected)
            {
                chosen = Some(entry.cmd.clone());
                close_now = true;
            }
        });

        egui::Window::new(locale.pick("命令面板", "Command Palette"))
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 86.0])
            .default_width(500.0)
            .max_width(500.0)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .stroke(egui::Stroke::new(1.2, palette.border))
                    .corner_radius(8u8)
                    .inner_margin(egui::Margin::same(10))
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 48),
                    }),
            )
            .show(ctx, |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text(locale.pick("搜索命令...", "Search commands..."))
                        .desired_width(f32::INFINITY),
                );
                resp.request_focus();
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (idx, entry) in filtered.iter().enumerate() {
                            let is_sel = idx == self.selected;
                            let label = locale.pick(entry.zh, entry.en);
                            let row_resp = ui.horizontal(|ui| {
                                let btn = ui.selectable_label(is_sel, label);
                                if !entry.shortcut.is_empty() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.colored_label(palette.text_muted, entry.shortcut);
                                        },
                                    );
                                }
                                btn
                            });
                            if row_resp.inner.clicked() {
                                chosen = Some(entry.cmd.clone());
                                close_now = true;
                            }
                        }
                        if filtered.is_empty() {
                            ui.colored_label(
                                palette.text_muted,
                                locale.pick("未找到匹配命令", "No matching commands"),
                            );
                        }
                    });
            });

        if close_now {
            self.close();
        }
        chosen
    }
}
