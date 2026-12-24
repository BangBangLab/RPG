//! Localized Document Properties modal dialog.

use super::RpgApp;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, bold, dialog_button, font, styled_modal};
use eframe::egui::{self, RichText, Vec2};
use rpg_io::BackingMode;

impl RpgApp {
    pub(super) fn show_properties_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        t: Palette,
    ) {
        if !self.show_properties {
            return;
        }
        if esc_dismiss {
            self.show_properties = false;
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.show_properties = false;
            return;
        };
        let loc = self.locale;
        let resp = styled_modal("rpg_properties_modal", t).show(ctx, |ui| {
            ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            ui.label(
                RichText::new(loc.pick("文档属性", "Document Properties"))
                    .font(bold(17.5))
                    .color(t.ink),
            );
            render_properties_grid(ui, tab, loc, t);
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(ui, t, loc.pick("关闭", "Close"), true, true).clicked() {
                    self.show_properties = false;
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.show_properties = false;
        }
    }
}

fn render_properties_grid(ui: &mut egui::Ui, tab: &DocumentTab, loc: Locale, t: Palette) {
    let meta = tab.doc.metadata().clone();
    let sec = tab.doc.security_info();
    let enc_text = if sec.encrypted {
        format!(
            "{} (R={}, {})",
            sec.algorithm
                .map_or(loc.pick("已加密", "Encrypted"), |a| a.label()),
            sec.revision,
            if sec.unlocked_as_owner {
                loc.pick("所有者权限", "Owner")
            } else {
                loc.pick("受限用户会话", "User")
            }
        )
    } else {
        loc.pick("无", "None").to_owned()
    };
    let backing_text = match tab.doc.backing_mode() {
        BackingMode::Memory => loc.pick("内存加载", "In-Memory"),
        BackingMode::Mmap => loc.pick("只读内存映射", "Read-Only Memory Map"),
        BackingMode::SafePaged => loc.pick("安全分页读盘", "Safe Paged Disk"),
    };
    let yes = loc.pick("允许", "Yes");
    let no = loc.pick("禁止", "No");
    let perm_text = format!(
        "{}:{}  {}:{}  {}:{}  {}:{}  {}:{}  {}:{}",
        loc.pick("打印", "Print"),
        if sec.can_print() { yes } else { no },
        loc.pick("复制", "Copy"),
        if sec.can_copy() { yes } else { no },
        loc.pick("批注", "Annotate"),
        if sec.can_annotate() { yes } else { no },
        loc.pick("表单", "Forms"),
        if sec.can_fill_forms() { yes } else { no },
        loc.pick("组织页", "Assemble"),
        if sec.can_assemble() { yes } else { no },
        loc.pick("修改", "Modify"),
        if sec.can_modify() { yes } else { no },
    );
    let pdfa_text = tab.doc.declared_pdfa_level().map_or_else(
        || loc.pick("无", "None").to_owned(),
        |lvl| lvl.label().to_owned(),
    );

    egui::Grid::new("rpg_doc_props")
        .num_columns(2)
        .spacing([18.0, 7.0])
        .show(ui, |ui| {
            for (k, v) in [
                (loc.pick("PDF 版本", "PDF Version"), meta.pdf_version),
                (loc.pick("PDF/A 合规性", "PDF/A Compliance"), pdfa_text),
                (loc.pick("总页数", "Pages"), meta.page_count.to_string()),
                (
                    loc.pick("文件大小", "File Size"),
                    format!(
                        "{:.2} MiB ({} B)",
                        meta.file_size_bytes as f64 / (1024.0 * 1024.0),
                        meta.file_size_bytes
                    ),
                ),
                (
                    loc.pick("加载方式", "Storage Mode"),
                    backing_text.to_owned(),
                ),
                (loc.pick("加密状态", "Encryption"), enc_text),
                (loc.pick("权限", "Permissions"), perm_text),
            ] {
                ui.label(RichText::new(k).font(bold(12.5)).color(t.minor));
                ui.label(RichText::new(v).font(font(12.5)).color(t.text));
                ui.end_row();
            }
            if let Some(title) = meta.title {
                ui.label(
                    RichText::new(loc.pick("标题", "Title"))
                        .font(bold(12.5))
                        .color(t.minor),
                );
                ui.label(RichText::new(title).font(font(12.5)).color(t.text));
                ui.end_row();
            }
            if let Some(author) = meta.author {
                ui.label(
                    RichText::new(loc.pick("作者", "Author"))
                        .font(bold(12.5))
                        .color(t.minor),
                );
                ui.label(RichText::new(author).font(font(12.5)).color(t.text));
                ui.end_row();
            }
        });
}
