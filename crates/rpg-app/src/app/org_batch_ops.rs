//! Multi-page Organizer batch actions: block move/reorder, duplication, selection
//! inversion, Split PDF dialog execution, and batch CropBox application.

use super::RpgApp;
use super::jobs::JobOutcome;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use rpg_edit::{
    CropPagesCmd, DuplicatePagesCmd, MovePagesCmd, compute_duplicate_page_range,
    compute_moved_page_range,
};
use rpg_model::{PageIndex, PagePlan, PagePlanEntry, PageRect, PageTransform, PdfRect, Rotation};
use rpg_pdf::{sanitize_split_prefix, split_page_plan};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Display `(width_pt, height_pt)` of the first selected Organizer entry, honoring
/// both native `/Rotate` and planned `extra_rotation` across all 4 entry variants.
pub(super) fn selected_entry_display_size(tab: &DocumentTab) -> (f32, f32) {
    let first = tab.org_selected.iter().next().copied().unwrap_or(0);
    if let Some(plan) = tab.overlay.page_plan()
        && let Some(entry) = plan.entries().get(first)
    {
        return entry_display_size(tab, entry);
    }
    let page = PageIndex(first.min(tab.doc.page_count().saturating_sub(1)) as u32);
    tab.doc.page_metrics(page).map_or((595.28, 841.89), |pm| {
        PageTransform::new(pm.media_box, pm.rotation).display_size()
    })
}

fn entry_display_size(tab: &DocumentTab, entry: &PagePlanEntry) -> (f32, f32) {
    if let Some((tf, _)) = entry_media_transform(tab, entry) {
        return tf.display_size();
    }
    match entry {
        PagePlanEntry::Blank {
            width_pt,
            height_pt,
        }
        | PagePlanEntry::InsertedImage {
            width_pt,
            height_pt,
            ..
        } => (*width_pt, *height_pt),
        _ => (595.28, 841.89),
    }
}

fn entry_media_transform(
    tab: &DocumentTab,
    entry: &PagePlanEntry,
) -> Option<(PageTransform, Option<PdfRect>)> {
    match entry {
        PagePlanEntry::Source {
            source_page,
            extra_rotation,
            crop_override,
        } => {
            let pm = tab.doc.page_metrics(*source_page).ok()?;
            let total_rot = Rotation::from_pdf_degrees(
                i32::from(pm.rotation.degrees()) + i32::from(extra_rotation.degrees()),
            );
            Some((PageTransform::new(pm.media_box, total_rot), *crop_override))
        }
        PagePlanEntry::ExternalPdfPage {
            source_path,
            source_page,
            extra_rotation,
            crop_override,
            ..
        } => {
            let pm = tab
                .ext_pdf_docs
                .get(source_path)?
                .page_metrics(*source_page)
                .ok()?;
            let total_rot = Rotation::from_pdf_degrees(
                i32::from(pm.rotation.degrees()) + i32::from(extra_rotation.degrees()),
            );
            Some((PageTransform::new(pm.media_box, total_rot), *crop_override))
        }
        _ => None,
    }
}

impl RpgApp {
    pub(super) fn move_selected_org_pages(&mut self, drop_target: usize) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止移动页面",
                "Reordering pages is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        let total = tab.doc.page_count();
        let plan_len = tab.overlay.page_plan().map_or(total, PagePlan::len);
        let indices: Vec<usize> = tab.org_selected.iter().copied().collect();
        if indices.is_empty() || indices.len() >= plan_len {
            return;
        }
        let new_range = compute_moved_page_range(plan_len, &indices, drop_target);
        if indices.len() == new_range.len() && indices.iter().copied().eq(new_range.clone()) {
            return;
        }
        tab.history.execute(
            Box::new(MovePagesCmd::new(indices, drop_target, total)),
            &mut tab.overlay,
        );
        tab.org_selected.clear();
        for i in new_range {
            tab.org_selected.insert(i);
        }
    }

    pub(super) fn duplicate_selected_org_pages(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止复制页面",
                "Duplicating pages is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        let total = tab.doc.page_count();
        let plan_len = tab.overlay.page_plan().map_or(total, PagePlan::len);
        let indices: Vec<usize> = if tab.org_selected.is_empty() {
            vec![0]
        } else {
            tab.org_selected.iter().copied().collect()
        };
        let range = compute_duplicate_page_range(plan_len, &indices);
        if range.is_empty() {
            return;
        }
        tab.history.execute(
            Box::new(DuplicatePagesCmd::new(indices, total)),
            &mut tab.overlay,
        );
        tab.org_selected.clear();
        for i in range.clone() {
            tab.org_selected.insert(i);
        }
        self.notify(match self.locale {
            Locale::ZhCn => format!("已复制 {} 页", range.len()),
            Locale::En => format!("Duplicated {} page(s)", range.len()),
        });
    }

    pub(super) fn invert_org_selection(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let plan_len = tab
            .overlay
            .page_plan()
            .map_or(tab.doc.page_count(), PagePlan::len);
        let mut inverted = BTreeSet::new();
        for i in 0..plan_len {
            if !tab.org_selected.contains(&i) {
                inverted.insert(i);
            }
        }
        if !inverted.is_empty() {
            tab.org_selected = inverted;
        }
    }

    pub(super) fn open_split_modal(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止拆分",
                "Splitting is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        let plan_len = tab
            .overlay
            .page_plan()
            .map_or(tab.doc.page_count(), PagePlan::len);
        let stem = tab
            .title
            .trim_end_matches(".pdf")
            .trim_end_matches(".PDF")
            .to_owned();
        self.split_modal.open_for(&stem, plan_len);
    }

    pub(super) fn confirm_split_pdf(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let total = tab.doc.page_count();
        let base_plan = tab
            .overlay
            .page_plan()
            .cloned()
            .unwrap_or_else(|| PagePlan::identity(total));
        let ranges = match self
            .split_modal
            .resolve_ranges(base_plan.len(), self.locale)
        {
            Ok(r) => r,
            Err(err) => {
                self.split_modal.error = Some(err);
                return;
            }
        };
        let prefix = match sanitize_split_prefix(&self.split_modal.prefix) {
            Ok(p) => p,
            Err(_) => {
                self.split_modal.error = Some(
                    self.locale
                        .pick(
                            "输出前缀不能为空，且不能包含路径分隔符或 ..",
                            "Output prefix must be non-empty and cannot contain path separators or ..",
                        )
                        .to_owned(),
                );
                return;
            }
        };
        let Some(out_dir) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        let doc = Arc::clone(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在拆分 PDF...", "Splitting PDF...")
            .to_owned();
        if self.jobs.spawn(label, move |_| {
            match split_page_plan(&doc, &base_plan, &ranges, &out_dir, &prefix) {
                Ok(files) => JobOutcome {
                    message: format!(
                        "{}: {} {} -> {}",
                        locale.pick("拆分完成", "Split complete"),
                        files.len(),
                        locale.pick("个文件", "file(s)"),
                        out_dir.display()
                    ),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("拆分失败", "Split failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.split_modal.cancel();
        } else {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn open_crop_modal(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护文档禁止裁剪页面",
                "Cropping pages is restricted by PDF permissions",
            ));
            return;
        }
        let first = tab.org_selected.iter().next().copied().unwrap_or(0);
        let existing_margins = tab
            .overlay
            .page_plan()
            .and_then(|plan| plan.entries().get(first))
            .and_then(|entry| entry_media_transform(tab, entry))
            .and_then(|(tf, crop_opt)| {
                let crop = crop_opt?;
                let (dw, dh) = tf.display_size();
                let pr = tf.pdf_rect_to_page(crop);
                Some((
                    pr.y0.max(0.0),
                    (dh - pr.y1).max(0.0),
                    pr.x0.max(0.0),
                    (dw - pr.x1).max(0.0),
                ))
            })
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        self.crop_modal.open_with(existing_margins);
    }

    pub(super) fn apply_org_crop(&mut self, reset: bool) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_assemble() {
            return;
        }
        let total = tab.doc.page_count();
        let entries = tab.overlay.page_plan().map_or_else(
            || PagePlan::identity(total).entries().to_vec(),
            |p| p.entries().to_vec(),
        );
        let targets: Vec<usize> = if tab.org_selected.is_empty() {
            vec![0]
        } else {
            tab.org_selected.iter().copied().collect()
        };
        let (top, bottom, left, right) = (
            self.crop_modal.top_pt,
            self.crop_modal.bottom_pt,
            self.crop_modal.left_pt,
            self.crop_modal.right_pt,
        );
        if !reset
            && !(top.is_finite()
                && bottom.is_finite()
                && left.is_finite()
                && right.is_finite()
                && top >= 0.0
                && bottom >= 0.0
                && left >= 0.0
                && right >= 0.0)
        {
            return;
        }
        let mut updates = Vec::with_capacity(targets.len());
        for idx in targets {
            let Some(entry) = entries.get(idx) else {
                continue;
            };
            let Some((tf, _)) = entry_media_transform(tab, entry) else {
                continue;
            };
            if reset || (top <= 0.01 && bottom <= 0.01 && left <= 0.01 && right <= 0.01) {
                updates.push((idx, None));
            } else {
                let (dw, dh) = tf.display_size();
                let rem_w = dw - left - right;
                let rem_h = dh - top - bottom;
                if rem_w >= 72.0 && rem_h >= 72.0 {
                    let visual_crop = PageRect::new(left, top, dw - right, dh - bottom);
                    updates.push((idx, Some(tf.page_rect_to_pdf(visual_crop))));
                }
            }
        }
        if updates.is_empty() {
            self.notify(self.locale.pick(
                "所选页面无可裁剪的 PDF 页或剩余尺寸不足 72 pt",
                "No croppable PDF pages selected (or remaining area < 72 pt)",
            ));
        } else {
            let n = updates.len();
            tab.history.execute(
                Box::new(CropPagesCmd::new(updates, total)),
                &mut tab.overlay,
            );
            self.notify(if reset {
                self.locale
                    .pick("已重置页面裁剪", "Reset page crop")
                    .to_owned()
            } else {
                match self.locale {
                    Locale::ZhCn => format!("已裁剪 {n} 页边距"),
                    Locale::En => format!("Cropped {n} page(s)"),
                }
            });
        }
        self.crop_modal.cancel();
    }
}
