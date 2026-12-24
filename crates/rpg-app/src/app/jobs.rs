//! Non-blocking background job runner keeping save, redaction, merge, extract,
//! and format conversion completely off the UI frame thread (`CODE_HEALTH.md` §5).

use rpg_model::{DiffReport, DocRevision, JobToken, PdfAAuditReport};
use rpg_pdf::PdfDocument;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Weak, mpsc};
use zeroize::Zeroizing;

/// Decoded & downscaled image payload delivered asynchronously from a background worker.
pub(crate) struct LoadedImagePayload {
    pub raw_bytes: Arc<[u8]>,
    pub orig_w: u32,
    pub orig_h: u32,
    pub preview_w: u32,
    pub preview_h: u32,
    pub preview_rgba: Vec<u8>,
}

/// Reloaded PDF payload delivered after an in-place save or manual disk reload.
pub(crate) struct ReloadedDocOutcome {
    pub doc_weak: Weak<PdfDocument>,
    pub saved_rev: DocRevision,
    pub path: PathBuf,
    pub new_doc: Arc<PdfDocument>,
    pub preloaded_forms: Vec<rpg_model::FormWidget>,
    pub saved_stamp: Option<rpg_io::FileStamp>,
    pub force_reload: bool,
}

/// Which Security Studio password buffers should be wiped ONLY after a worker succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecurityClearKind {
    Encrypt,
    Decrypt,
    Sign,
    CertGen,
}

/// Completion payload sent from a background file/conversion worker back to the UI shell.
#[derive(Default)]
pub(crate) struct JobOutcome {
    pub message: String,
    pub is_save_job: bool,
    pub open_pdf: Option<PathBuf>,
    pub open_pdf_with_password: Option<(PathBuf, Zeroizing<String>)>,
    pub set_p12_path: Option<PathBuf>,
    pub clear_security_passwords: Option<SecurityClearKind>,
    pub clear_dirty: Option<(Weak<PdfDocument>, DocRevision)>,
    pub clear_redactions: Option<(Weak<PdfDocument>, DocRevision)>,
    pub reloaded_doc: Option<ReloadedDocOutcome>,
    pub external_conflict: Option<Weak<PdfDocument>>,
    pub print_temp_cleanup: Option<PathBuf>,
    pub pdfa_audit: Option<(u64, PdfAAuditReport)>,
    pub pdfa_exported: Option<(u64, PathBuf)>,
    pub diff_report: Option<(u64, u64, Arc<DiffReport>)>,
    pub diff_doc_loaded: Option<(bool, String, PathBuf, Arc<PdfDocument>)>,
    pub external_pdf_loaded: Option<(u64, PathBuf, Arc<PdfDocument>)>,
    pub external_pdf_error: Option<(u64, String)>,
    pub edit_image_loaded: Option<(Weak<PdfDocument>, bool, LoadedImagePayload)>,
    pub org_images_loaded: Option<(Weak<PdfDocument>, Vec<LoadedImagePayload>)>,
}

/// Live state of an active background operation for progress UI and cooperative cancellation.
pub(crate) struct ActiveJob {
    pub label: String,
    pub token: JobToken,
    pub rx: mpsc::Receiver<JobOutcome>,
}

/// Single-slot background task runner with panic firewall, cooperative cancellation, and repaint wake.
pub(crate) struct AsyncJobRunner {
    active: Option<ActiveJob>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
}

impl AsyncJobRunner {
    /// Construct a new runner waking `wake_ui` whenever a job completes.
    #[must_use]
    pub fn new(wake_ui: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            active: None,
            wake_ui,
        }
    }

    /// Launch `work` on a dedicated background thread (24 MiB stack) behind a panic firewall.
    pub fn spawn<F>(&mut self, label: impl Into<String>, work: F) -> bool
    where
        F: FnOnce(JobToken) -> JobOutcome + Send + 'static,
    {
        if self.active.is_some() {
            return false;
        }
        let label = label.into();
        let panic_label = label.clone();
        let token = JobToken::new();
        let worker_token = token.clone();
        let wake = Arc::clone(&self.wake_ui);
        let (tx, rx) = mpsc::channel();

        let spawned =
            std::thread::Builder::new()
                .name("rpg-job".into())
                .stack_size(24 * 1024 * 1024)
                .spawn(move || {
                    let outcome = catch_unwind(AssertUnwindSafe(|| work(worker_token)))
                        .unwrap_or_else(|_| JobOutcome {
                            message: format!("{panic_label}: unexpected internal worker error"),
                            ..JobOutcome::default()
                        });
                    let _ = tx.send(outcome);
                    wake();
                });

        if spawned.is_ok() {
            self.active = Some(ActiveJob { label, token, rx });
            true
        } else {
            false
        }
    }

    /// Non-blocking poll invoked once per UI frame; returns finished outcome if ready.
    pub fn poll(&mut self) -> Option<JobOutcome> {
        let active = self.active.as_ref()?;
        match active.rx.try_recv() {
            Ok(outcome) => {
                self.active = None;
                Some(outcome)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                let label = active.label.clone();
                self.active = None;
                Some(JobOutcome {
                    message: format!("{label}: worker terminated unexpectedly"),
                    ..JobOutcome::default()
                })
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }

    /// Human-readable status string of the active job, if any.
    #[must_use]
    pub fn status_label(&self) -> Option<&str> {
        self.active.as_ref().map(|j| j.label.as_str())
    }

    /// Cooperatively cancel the running background job.
    pub fn cancel(&self) {
        if let Some(j) = &self.active {
            j.token.cancel();
        }
    }
}

impl Drop for AsyncJobRunner {
    fn drop(&mut self) {
        self.cancel();
    }
}
