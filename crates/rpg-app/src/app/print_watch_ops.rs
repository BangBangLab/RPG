//! Non-blocking external file-modification watcher and hardened OS print spooler dispatch.

use super::RpgApp;
use super::jobs::JobOutcome;
use rpg_edit::EditError;
use rpg_io::{FileStamp, atomic_write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const STAMP_CHECK_INTERVAL: Duration = Duration::from_secs(2);

pub(in crate::app) struct StampCheckReq {
    pub doc_id: u64,
    pub path: PathBuf,
    pub expected: FileStamp,
    pub last_saved: Option<FileStamp>,
}

pub(in crate::app) struct StampCheckMsg {
    pub doc_id: u64,
    pub changed: bool,
}

/// Spawn a lightweight background worker performing non-blocking `FileStamp::read` checks.
pub(super) fn spawn_stamp_check_worker(
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> (mpsc::Sender<StampCheckReq>, mpsc::Receiver<StampCheckMsg>) {
    let (tx, rx) = mpsc::channel::<StampCheckReq>();
    let (res_tx, res_rx) = mpsc::channel::<StampCheckMsg>();
    let _ = std::thread::Builder::new()
        .name("rpg-fs-stamp".into())
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            while let Ok(mut req) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    req = newer;
                }
                let current = FileStamp::read(&req.path);
                let changed = current != Some(req.expected)
                    && req.last_saved.is_none_or(|saved| current != Some(saved));
                if res_tx
                    .send(StampCheckMsg {
                        doc_id: req.doc_id,
                        changed,
                    })
                    .is_err()
                {
                    break;
                }
                if changed {
                    wake_ui();
                }
            }
        });
    (tx, res_rx)
}

impl RpgApp {
    /// Drain completed non-blocking file-stamp checks and schedule one check every 2s for active tab.
    pub(super) fn poll_external_stamp_checks(&mut self) {
        while let Ok(msg) = self.stamp_rx.try_recv() {
            if msg.changed
                && let Some(tab) = self.tabs.iter_mut().find(|t| t.doc.doc_id() == msg.doc_id)
                && !tab.external_changed
            {
                tab.external_changed = true;
                tab.external_change_dismissed = false;
            }
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.external_changed || tab.last_stamp_check.elapsed() < STAMP_CHECK_INTERVAL {
            return;
        }
        tab.last_stamp_check = Instant::now();
        if let (Some(path), Some(expected)) = (tab.path.clone(), tab.doc.stamp()) {
            let _ = self.stamp_tx.send(StampCheckReq {
                doc_id: tab.doc.doc_id(),
                path,
                expected,
                last_saved: tab.last_saved_stamp,
            });
        }
    }

    /// Print the active PDF via the OS print spooler (`lp`/`lpr` on Unix, PowerShell on Windows).
    pub(super) fn print_active_document(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.flush_form_drafts();
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_print() {
            self.notify(self.locale.pick(
                "受保护文档权限禁止打印",
                "Printing is restricted by PDF permissions",
            ));
            return;
        }
        if !self.interactive {
            self.notify(
                self.locale
                    .pick("已触发系统打印任务", "Print job dispatched"),
            );
            return;
        }
        let doc = Arc::clone(&tab.doc);
        let path = tab.path.clone();
        let overlay_snapshot = tab.overlay.clone();
        let dirty = tab.overlay.is_dirty();
        let locale = self.locale;
        let label = locale
            .pick("正在发送打印任务...", "Sending to printer...")
            .to_owned();
        if !self.jobs.spawn(label, move |_| {
            run_print_job(&doc, path, overlay_snapshot, dirty, locale)
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }
}

fn run_print_job(
    doc: &rpg_pdf::PdfDocument,
    path: Option<PathBuf>,
    mut overlay_snapshot: rpg_edit::DocumentOverlay,
    dirty: bool,
    locale: crate::i18n::Locale,
) -> JobOutcome {
    let mut deferred_cleanup: Option<PathBuf> = None;
    let mut temp_guard: Option<tempfile::TempPath> = None;

    let target_path = if dirty || path.is_none() {
        let tmp = match tempfile::Builder::new()
            .prefix("rpg_print_")
            .suffix(".pdf")
            .tempfile()
        {
            Ok(f) => f.into_temp_path(),
            Err(err) => {
                return JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("创建打印临时文件失败", "Failed to create print file")
                    ),
                    ..JobOutcome::default()
                };
            }
        };
        let write_res = if dirty {
            overlay_snapshot.commit_save(doc, &tmp, None).map(|_| ())
        } else {
            atomic_write(&tmp, None, |w| doc.backing().stream_to(w))
                .map(|_| ())
                .map_err(EditError::from)
        };
        if let Err(err) = write_res {
            return JobOutcome {
                message: format!(
                    "{}: {err}",
                    locale.pick("准备打印副本失败", "Print prep failed")
                ),
                ..JobOutcome::default()
            };
        }
        let p = tmp.to_path_buf();
        temp_guard = Some(tmp);
        p
    } else if let Some(p) = path {
        p
    } else {
        return JobOutcome::default();
    };

    match dispatch_os_print(&target_path) {
        Ok(()) => {
            if cfg!(windows)
                && let Some(tp) = temp_guard.take()
                && let Ok(kept) = tp.keep()
            {
                deferred_cleanup = Some(kept);
            }
            JobOutcome {
                message: locale
                    .pick("已发送到系统默认打印机", "Sent document to system printer")
                    .to_owned(),
                print_temp_cleanup: deferred_cleanup,
                ..JobOutcome::default()
            }
        }
        Err(err) => JobOutcome {
            message: format!("{}: {err}", locale.pick("打印失败", "Print failed")),
            ..JobOutcome::default()
        },
    }
}

fn dispatch_os_print(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Pass file path strictly via environment variable so PowerShell NEVER parses filename characters as code.
        let status = std::process::Command::new("powershell")
            .env("RPG_PRINT_PATH", path)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -Verb Print -FilePath $env:RPG_PRINT_PATH",
            ])
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("exit status {status}"))
        }
    }
    #[cfg(not(windows))]
    {
        let try_lp = std::process::Command::new("lp")
            .arg("--")
            .arg(path)
            .status();
        match try_lp {
            Ok(s) if s.success() => Ok(()),
            _ => {
                let s = std::process::Command::new("lpr")
                    .arg("--")
                    .arg(path)
                    .status()
                    .map_err(|e| format!("lp/lpr unavailable: {e}"))?;
                if s.success() {
                    Ok(())
                } else {
                    Err(format!("lpr exited with {s}"))
                }
            }
        }
    }
}
