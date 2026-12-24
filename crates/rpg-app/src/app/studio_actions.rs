//! Studio, Quick-Export, Batch, and Page-Plan command handlers split from `actions.rs`.

use super::RpgApp;
use crate::chrome::ConvertStudioTab;
use crate::commands::{BatchCmd, Cmd, QuickExportTarget, WorkspaceMode};
use rpg_convert::ExportFormat;
use rpg_edit::{DeletePageCmd, InsertBlankPageCmd, MovePageCmd, RotatePageCmd};

impl RpgApp {
    pub(super) fn apply_studio_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::QuickExport(target) => self.apply_quick_export(target),
            Cmd::ExportActivePdf => self.export_active_pdf_dialog(),
            Cmd::CreatePdfFromDocuments => self.create_pdf_from_documents_dialog(),
            Cmd::CreatePdfFromImages => self.create_pdf_from_images_dialog(),
            Cmd::RunPdfAAudit => {
                self.mode = WorkspaceMode::Convert;
                self.convert_state.active_tab = ConvertStudioTab::PdfA;
                self.run_pdfa_audit_active();
            }
            Cmd::ExportActivePdfA => self.export_active_pdfa_dialog(),
            Cmd::OpenExportedPdfA => self.open_exported_pdfa(),
            Cmd::PickPdfAAttachment => self.pick_pdfa_attachment_dialog(),
            Cmd::DiffPickDocA => self.diff_pick_doc_dialog(true),
            Cmd::DiffPickDocB => self.diff_pick_doc_dialog(false),
            Cmd::DiffSwapDocs => self.diff_swap_docs(),
            Cmd::DiffUseActiveAsA => self.diff_use_active_as_a(),
            Cmd::DiffRunCompare => self.diff_run_compare(),
            Cmd::DiffExportHtml => self.diff_export_report(false),
            Cmd::DiffExportPdf => self.diff_export_report(true),
            Cmd::Batch(bcmd) => self.apply_batch_cmd(bcmd),
            Cmd::EncryptActivePdf => self.encrypt_active_pdf_dialog(),
            Cmd::DecryptActivePdf => self.decrypt_active_pdf_dialog(),
            Cmd::SignActivePdf => self.sign_active_pdf_dialog(),
            Cmd::VerifyActiveSignatures => self.request_active_sig_verification(true),
            Cmd::GenerateSelfSignedCert => self.generate_self_signed_cert_dialog(),
            Cmd::ImportTrustCa => self.import_trust_ca_dialog(),
            Cmd::PickP12File => self.pick_p12_dialog(),
            _ => {}
        }
    }

    fn apply_quick_export(&mut self, target: QuickExportTarget) {
        self.mode = WorkspaceMode::Convert;
        match target {
            QuickExportTarget::Markdown => {
                self.convert_state.active_tab = ConvertStudioTab::Convert;
                self.convert_state.export_format = ExportFormat::Markdown;
            }
            QuickExportTarget::Docx => {
                self.convert_state.active_tab = ConvertStudioTab::Convert;
                self.convert_state.export_format = ExportFormat::Docx;
            }
            QuickExportTarget::Xlsx => {
                self.convert_state.active_tab = ConvertStudioTab::Convert;
                self.convert_state.export_format = ExportFormat::Xlsx;
            }
            QuickExportTarget::Images => {
                self.convert_state.active_tab = ConvertStudioTab::Convert;
                self.convert_state.export_format = ExportFormat::Png;
            }
            QuickExportTarget::PdfA => {
                self.convert_state.active_tab = ConvertStudioTab::PdfA;
            }
        }
    }

    fn apply_batch_cmd(&mut self, bcmd: BatchCmd) {
        match bcmd {
            BatchCmd::AddFiles => self.batch_add_files_dialog(),
            BatchCmd::AddFolder => self.batch_add_folder_dialog(),
            BatchCmd::PickOutputDir => self.batch_pick_out_dir_dialog(),
            BatchCmd::OpenOutputDir => self.batch_open_output_dir(),
            BatchCmd::PickP12 => self.batch_pick_p12_dialog(),
            BatchCmd::LoadRecipe => self.batch_load_recipe_dialog(),
            BatchCmd::SaveRecipe => self.batch_save_recipe_dialog(),
            BatchCmd::Run => self.batch_start_run(),
            BatchCmd::RetryFailed => self.batch_retry_failed(),
            BatchCmd::Cancel => self.batch_cancel_run(),
            BatchCmd::ExportCsv => self.batch_export_report(true),
            BatchCmd::ExportJson => self.batch_export_report(false),
        }
    }

    pub(super) fn apply_organizer_cmd(&mut self, cmd: Cmd) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护文档禁止重组或旋转页面",
                "Page assembly is restricted by PDF permissions",
            ));
            return;
        }
        let total = tab.doc.page_count();
        match cmd {
            Cmd::RotatePage(pos, delta) => {
                tab.history.execute(
                    Box::new(RotatePageCmd::new(pos, total, delta)),
                    &mut tab.overlay,
                );
            }
            Cmd::MovePage(from, to) => {
                tab.history.execute(
                    Box::new(MovePageCmd::new(from, to, total)),
                    &mut tab.overlay,
                );
                tab.org_selected.clear();
                tab.org_selected.insert(to);
            }
            Cmd::DeletePage(pos) => {
                tab.history
                    .execute(Box::new(DeletePageCmd::new(pos, total)), &mut tab.overlay);
                let remaining = tab
                    .overlay
                    .page_plan()
                    .map_or(total, |p| p.len())
                    .saturating_sub(1);
                tab.org_selected.clear();
                tab.org_selected.insert(pos.min(remaining));
            }
            Cmd::InsertBlankPage(pos) => {
                let (w, h) = tab
                    .doc
                    .page_metrics(tab.current_page)
                    .map_or((595.28, 841.89), |pm| (pm.width_pt, pm.height_pt));
                tab.history.execute(
                    Box::new(InsertBlankPageCmd::new(pos, total, w, h)),
                    &mut tab.overlay,
                );
                tab.org_selected.clear();
                tab.org_selected.insert(pos);
            }
            _ => {}
        }
    }
}
