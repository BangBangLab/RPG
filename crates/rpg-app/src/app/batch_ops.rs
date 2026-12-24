//! Asynchronous Batch Workflow Studio controllers with live `mpsc::Receiver<BatchEvent>` streaming.

use super::RpgApp;
use rpg_batch::{
    load_recipe_json, run_batch, save_recipe_json, write_batch_report_csv, write_batch_report_json,
};
use rpg_model::{BatchEvent, BatchItemResult, BatchItemStatus, BatchRecipe, JobToken};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

impl RpgApp {
    pub(super) fn batch_add_files_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(files) = rfd::FileDialog::new()
            .add_filter(
                "PDF & Documents",
                &[
                    "pdf", "md", "docx", "html", "xlsx", "csv", "txt", "png", "jpg",
                ],
            )
            .pick_files()
        {
            for f in files {
                if !self.batch_state.inputs.contains(&f) {
                    self.batch_state.inputs.push(f);
                }
            }
        }
    }

    pub(super) fn batch_add_folder_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(dir) = rfd::FileDialog::new().pick_folder()
            && !self.batch_state.inputs.contains(&dir)
        {
            self.batch_state.inputs.push(dir);
        }
    }

    pub(super) fn batch_pick_out_dir_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.batch_state.out_dir = Some(dir);
        }
    }

    pub(super) fn batch_pick_p12_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PKCS#12 Keystore", &["p12", "pfx"])
            .pick_file()
        {
            self.batch_state.p12_path = Some(path);
        }
    }

    pub(super) fn batch_open_output_dir(&mut self) {
        let Some(dir) = self.batch_state.out_dir.clone() else {
            return;
        };
        if !self.interactive {
            return;
        }
        let Ok(canon) = std::fs::canonicalize(&dir) else {
            self.notify(self.locale.pick(
                "输出目录不存在或无法访问",
                "Output directory does not exist or is inaccessible",
            ));
            return;
        };
        if !canon.is_dir() {
            self.notify(
                self.locale
                    .pick("所选输出路径不是文件夹", "Output path is not a directory"),
            );
            return;
        }
        let open_target = super::file_ops::strip_win_verbatim(canon);
        #[cfg(target_os = "linux")]
        let res = std::process::Command::new("xdg-open")
            .arg(&open_target)
            .spawn();
        #[cfg(target_os = "macos")]
        let res = std::process::Command::new("open").arg(&open_target).spawn();
        #[cfg(target_os = "windows")]
        let res = std::process::Command::new("explorer")
            .arg(&open_target)
            .spawn();
        match res {
            Ok(mut child) => {
                let _ = std::thread::Builder::new()
                    .name("rpg-open-dir-reaper".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
            }
            Err(err) => {
                self.notify(format!(
                    "{}: {err}",
                    self.locale
                        .pick("无法打开输出目录", "Failed to open output folder")
                ));
            }
        }
    }

    pub(super) fn batch_retry_failed(&mut self) {
        if self.batch_state.running {
            return;
        }
        let failed: Vec<PathBuf> = self
            .batch_state
            .items
            .iter()
            .filter(|r| matches!(r.status, BatchItemStatus::Failed(_)))
            .map(|r| r.input_path.clone())
            .filter(|p| p.as_os_str() != "<batch>")
            .collect();
        if failed.is_empty() {
            self.notify(
                self.locale
                    .pick("没有可重试的失败项", "No failed items to retry"),
            );
            return;
        }
        self.batch_start_with_inputs(failed);
    }

    pub(super) fn batch_load_recipe_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON Recipe", &["json"])
            .pick_file()
        else {
            return;
        };
        match load_recipe_json(&path) {
            Ok(recipe) => {
                self.batch_state.recipe_name = recipe.name.clone();
                self.batch_state.steps = recipe.steps.clone();
                self.batch_state.mirror_subdirs = recipe.mirror_subdirs;
                self.batch_state.continue_on_error = recipe.continue_on_error;
                self.batch_state.concurrency = recipe.concurrency;
                self.batch_state.dry_run = recipe.dry_run;
                self.notify(format!(
                    "{}: {}",
                    self.locale.pick("已载入批处理配方", "Loaded batch recipe"),
                    recipe.name
                ));
            }
            Err(err) => {
                self.notify(format!(
                    "{}: {err}",
                    self.locale.pick("配方解析失败", "Failed to load recipe")
                ));
            }
        }
    }

    pub(super) fn batch_save_recipe_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON Recipe", &["json"])
            .set_file_name("rpg_batch_recipe.json")
            .save_file()
        else {
            return;
        };
        let recipe = self.build_batch_recipe();
        match save_recipe_json(&recipe, &path) {
            Ok(()) => self.notify(format!(
                "{}: {}",
                self.locale.pick("已保存批处理配方", "Saved batch recipe"),
                path.display()
            )),
            Err(err) => self.notify(format!(
                "{}: {err}",
                self.locale.pick("保存配方失败", "Save recipe failed")
            )),
        }
    }

    pub(super) fn batch_start_run(&mut self) {
        let inputs = self.batch_state.inputs.clone();
        self.batch_start_with_inputs(inputs);
    }

    fn batch_start_with_inputs(&mut self, inputs: Vec<PathBuf>) {
        if self.batch_state.running {
            return;
        }
        let Some(out_dir) = self.batch_state.out_dir.clone() else {
            self.notify(
                self.locale
                    .pick("请先选择输出目录", "Pick an output directory first"),
            );
            return;
        };
        if inputs.is_empty() || self.batch_state.steps.is_empty() {
            return;
        }

        let glob = (!self.batch_state.glob_pattern.trim().is_empty())
            .then(|| self.batch_state.glob_pattern.trim().to_owned());
        let recipe = self.build_batch_recipe();

        let token = JobToken::new();
        let worker_token = token.clone();
        let (tx, rx) = mpsc::channel::<BatchEvent>();
        let wake_ctx = self.ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());

        self.batch_state.running = true;
        self.batch_state.items.clear();
        self.batch_state.total_items = 0;
        self.batch_state.last_summary = None;
        self.batch_token = Some(token);
        self.batch_rx = Some(rx);

        let _ = std::thread::Builder::new()
            .name("rpg-batch-driver".into())
            .stack_size(24 * 1024 * 1024)
            .spawn(move || {
                let res = catch_unwind(AssertUnwindSafe(|| {
                    run_batch(
                        &inputs,
                        &out_dir,
                        glob.as_deref(),
                        &recipe,
                        |evt| {
                            let _ = tx.send(evt);
                            wake();
                        },
                        &worker_token,
                    )
                }));
                let fail_msg = match res {
                    Ok(Ok(_)) => None,
                    Ok(Err(err)) => Some(err.to_string()),
                    Err(_) => Some("unexpected internal batch worker error".to_owned()),
                };
                if let Some(detail) = fail_msg {
                    let _ = tx.send(BatchEvent::ItemFinished {
                        result: BatchItemResult {
                            index: 0,
                            input_path: PathBuf::from("<batch>"),
                            output_paths: Vec::new(),
                            status: BatchItemStatus::Failed(detail.clone()),
                            steps_completed: 0,
                            elapsed_ms: 0,
                            detail,
                        },
                    });
                    wake();
                }
            });
    }

    pub(super) fn batch_cancel_run(&mut self) {
        if let Some(tok) = &self.batch_token {
            tok.cancel();
            self.notify(
                self.locale
                    .pick("正在取消批处理任务...", "Cancelling batch workflow..."),
            );
        }
    }

    pub(super) fn poll_batch_events(&mut self) {
        let mut disconnected = false;
        let mut drained = Vec::new();
        if let Some(rx) = &self.batch_rx {
            loop {
                match rx.try_recv() {
                    Ok(evt) => drained.push(evt),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for evt in drained {
            match evt {
                BatchEvent::Started { total_items } => {
                    self.batch_state.total_items = total_items;
                }
                BatchEvent::ItemStarted { index, input_path } => {
                    self.upsert_batch_row(BatchItemResult {
                        index,
                        input_path,
                        output_paths: Vec::new(),
                        status: BatchItemStatus::Running,
                        steps_completed: 0,
                        elapsed_ms: 0,
                        detail: self.locale.pick("正在处理...", "Processing...").to_owned(),
                    });
                }
                BatchEvent::ItemStepProgress {
                    index,
                    step_index,
                    step_name,
                } => {
                    if let Some(row) = self.batch_state.items.iter_mut().find(|r| r.index == index)
                    {
                        row.steps_completed = step_index;
                        row.detail = format!("Step {}: {step_name}", step_index + 1);
                    }
                }
                BatchEvent::ItemFinished { result } => {
                    self.upsert_batch_row(result);
                }
                BatchEvent::Completed { summary } => {
                    let msg = format!(
                        "{}: {} OK / {} Fail ({} ms)",
                        self.locale.pick("批处理完成", "Batch finished"),
                        summary.succeeded,
                        summary.failed,
                        summary.elapsed_ms
                    );
                    self.batch_state.items = summary.items.clone();
                    self.batch_state.total_items = summary.total_items;
                    self.batch_state.last_summary = Some(summary);
                    self.batch_state.running = false;
                    self.notify(msg);
                }
            }
        }
        if disconnected {
            self.batch_state.running = false;
            self.batch_rx = None;
            self.batch_token = None;
        }
    }

    pub(super) fn batch_export_report(&mut self, as_csv: bool) {
        if !self.interactive {
            return;
        }
        let Some(summary) = &self.batch_state.last_summary else {
            return;
        };
        let (ext, name) = if as_csv {
            ("csv", "CSV")
        } else {
            ("json", "JSON")
        };
        let Some(dest) = rfd::FileDialog::new()
            .add_filter(name, &[ext])
            .set_file_name(format!("batch_report.{ext}"))
            .save_file()
        else {
            return;
        };
        let res = if as_csv {
            write_batch_report_csv(summary, &dest)
        } else {
            write_batch_report_json(summary, &dest)
        };
        match res {
            Ok(()) => self.notify(format!(
                "{}: {}",
                self.locale
                    .pick("已导出批处理报告", "Exported batch report"),
                dest.display()
            )),
            Err(err) => self.notify(format!(
                "{}: {err}",
                self.locale.pick("报告导出失败", "Export report failed")
            )),
        }
    }

    fn build_batch_recipe(&self) -> BatchRecipe {
        let mut r = BatchRecipe::new(
            self.batch_state.recipe_name.clone(),
            self.batch_state.steps.clone(),
        );
        r.mirror_subdirs = self.batch_state.mirror_subdirs;
        r.continue_on_error = self.batch_state.continue_on_error;
        r.concurrency = self.batch_state.concurrency;
        r.dry_run = self.batch_state.dry_run;
        r
    }

    fn upsert_batch_row(&mut self, row: BatchItemResult) {
        if let Some(existing) = self
            .batch_state
            .items
            .iter_mut()
            .find(|r| r.index == row.index)
        {
            *existing = row;
        } else {
            self.batch_state.items.push(row);
            self.batch_state.items.sort_by_key(|r| r.index);
        }
    }

    /// Headless test helper running a real synchronous batch pipeline for visual scenario 13.
    #[cfg(test)]
    pub(crate) fn run_batch_sync_for_test(
        &mut self,
        inputs: Vec<PathBuf>,
        out_dir: PathBuf,
        steps: Vec<rpg_model::BatchStep>,
    ) {
        self.batch_state.inputs = inputs.clone();
        self.batch_state.out_dir = Some(out_dir.clone());
        self.batch_state.steps = steps.clone();
        let recipe = self.build_batch_recipe();
        if let Ok(summary) = run_batch(
            &inputs,
            &out_dir,
            Some("*.pdf"),
            &recipe,
            |_| {},
            &JobToken::new(),
        ) {
            self.batch_state.total_items = summary.total_items;
            self.batch_state.items = summary.items.clone();
            self.batch_state.last_summary = Some(summary);
            self.batch_state.running = false;
        }
    }
}
