//! User preferences with 800ms debounced non-blocking background atomic JSON persistence.

use crate::i18n::Locale;
use crate::theme::{AccentTheme, UiTheme};
use rpg_io::{FileStamp, atomic_write};
use rpg_render::RenderTheme;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MAX_RECENT_FILES: usize = 16;
const DEBOUNCE_MS: u64 = 800;

/// Serialized user preferences persisted across launches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct UserPrefs {
    pub ui_theme: UiTheme,
    pub accent_theme: AccentTheme,
    pub paper_theme: PaperThemePref,
    pub locale: LocalePref,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub recent_files: Vec<PathBuf>,
}

/// Serde mirror of `rpg_render::RenderTheme`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum PaperThemePref {
    #[default]
    Normal,
    Sepia,
    DarkInvert,
}

impl From<RenderTheme> for PaperThemePref {
    fn from(value: RenderTheme) -> Self {
        match value {
            RenderTheme::Normal => Self::Normal,
            RenderTheme::Sepia => Self::Sepia,
            RenderTheme::DarkInvert => Self::DarkInvert,
        }
    }
}

impl From<PaperThemePref> for RenderTheme {
    fn from(value: PaperThemePref) -> Self {
        match value {
            PaperThemePref::Normal => Self::Normal,
            PaperThemePref::Sepia => Self::Sepia,
            PaperThemePref::DarkInvert => Self::DarkInvert,
        }
    }
}

/// Serde mirror of `Locale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum LocalePref {
    #[default]
    Zh,
    En,
}

impl From<Locale> for LocalePref {
    fn from(value: Locale) -> Self {
        match value {
            Locale::ZhCn => Self::Zh,
            Locale::En => Self::En,
        }
    }
}

impl From<LocalePref> for Locale {
    fn from(value: LocalePref) -> Self {
        match value {
            LocalePref::Zh => Self::ZhCn,
            LocalePref::En => Self::En,
        }
    }
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            ui_theme: UiTheme::Light,
            accent_theme: AccentTheme::Crimson,
            paper_theme: PaperThemePref::Normal,
            locale: LocalePref::from(Locale::detect()),
            sidebar_open: true,
            sidebar_width: 248.0,
            recent_files: Vec::new(),
        }
    }
}

impl UserPrefs {
    /// Load persisted preferences from `path`, falling back to safe defaults on I/O or JSON error.
    #[must_use]
    pub(crate) fn load_from(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let mut prefs: Self = serde_json::from_slice(&bytes).unwrap_or_default();
        prefs.sanitize();
        prefs
    }

    /// Record a recently opened PDF path at the front (deduplicated, capped at 16).
    pub(crate) fn push_recent(&mut self, path: PathBuf) {
        if path.as_os_str().is_empty() {
            return;
        }
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Remove a path (e.g. a deleted file) from the recent files list.
    pub(crate) fn remove_recent(&mut self, path: &Path) -> bool {
        let before = self.recent_files.len();
        self.recent_files.retain(|p| p != path);
        self.recent_files.len() != before
    }

    /// Clamp numeric fields, drop non-finite widths, and deduplicate recent paths.
    pub(crate) fn sanitize(&mut self) {
        if !self.sidebar_width.is_finite() {
            self.sidebar_width = 248.0;
        }
        self.sidebar_width = self.sidebar_width.clamp(220.0, 360.0);
        let mut seen = HashSet::new();
        self.recent_files
            .retain(|p| !p.as_os_str().is_empty() && seen.insert(p.clone()));
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Persist atomically to `path`.
    pub(crate) fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let stamp = FileStamp::read(path);
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        atomic_write(path, stamp, |w| {
            w.write_all(&json)?;
            Ok(())
        })
        .map_err(std::io::Error::other)?;
        Ok(())
    }
}

struct PrefsWriter {
    tx: Option<mpsc::Sender<(PathBuf, UserPrefs)>>,
    handle: Option<JoinHandle<()>>,
}

impl PrefsWriter {
    fn spawn() -> Self {
        let (tx, rx) = mpsc::channel::<(PathBuf, UserPrefs)>();
        let handle = std::thread::Builder::new()
            .name("rpg-prefs-writer".into())
            .spawn(move || {
                while let Ok(mut latest) = rx.recv() {
                    // Coalesce bursty preference updates to a single atomic write.
                    while let Ok(newer) = rx.try_recv() {
                        latest = newer;
                    }
                    let _ = latest.1.save_to(&latest.0);
                }
            })
            .ok();
        Self {
            tx: handle.as_ref().map(|_| tx),
            handle,
        }
    }

    fn enqueue(&self, path: PathBuf, prefs: UserPrefs) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send((path, prefs)).is_ok())
    }

    fn shutdown(&mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Tracks debounced non-blocking preference persistence (writes 800ms after the last change).
pub(crate) struct PrefsStore {
    pub data: UserPrefs,
    path: Option<PathBuf>,
    dirty_since: Option<Instant>,
    writer: Option<PrefsWriter>,
}

impl PrefsStore {
    /// Create a live store backed by OS config disk path (interactive desktop sessions).
    #[must_use]
    pub(crate) fn load_live() -> Self {
        let path = prefs_file_path();
        let data = path
            .as_deref()
            .map_or_else(UserPrefs::default, UserPrefs::load_from);
        let writer = path.as_ref().map(|_| PrefsWriter::spawn());
        Self {
            data,
            path,
            dirty_since: None,
            writer,
        }
    }

    /// Create an in-memory store (headless test sessions; never touches host config).
    #[must_use]
    pub(crate) fn headless() -> Self {
        Self {
            data: UserPrefs::default(),
            path: None,
            dirty_since: None,
            writer: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_path(path: PathBuf) -> Self {
        let data = UserPrefs::load_from(&path);
        Self {
            data,
            path: Some(path),
            dirty_since: None,
            writer: Some(PrefsWriter::spawn()),
        }
    }

    /// Mark preferences modified so they flush after the 800ms debounce window.
    pub(crate) fn mark_dirty(&mut self) {
        self.data.sanitize();
        if self.path.is_some() {
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Advance the 800ms debounce timer without blocking the UI thread.
    ///
    /// Returns `Some(remaining)` while waiting so callers can schedule a single
    /// `ctx.request_repaint_after(remaining)`, or `None` once clean/dispatched.
    pub(crate) fn tick_flush(&mut self) -> Option<Duration> {
        let since = self.dirty_since?;
        let target = Duration::from_millis(DEBOUNCE_MS);
        let elapsed = since.elapsed();
        if elapsed < target {
            return Some(target.saturating_sub(elapsed));
        }
        self.dirty_since = None;
        if let Some(path) = self.path.clone()
            && let Some(writer) = &self.writer
        {
            let _ = writer.enqueue(path, self.data.clone());
        }
        None
    }

    /// Drain pending background writes and flush synchronously on process shutdown.
    pub(crate) fn flush_now(&mut self) {
        if let Some(mut writer) = self.writer.take() {
            if let (Some(path), true) = (self.path.clone(), self.dirty_since.take().is_some())
                && !writer.enqueue(path.clone(), self.data.clone())
            {
                let _ = self.data.save_to(&path);
            }
            writer.shutdown();
            return;
        }
        if self.dirty_since.take().is_some()
            && let Some(path) = &self.path
        {
            let _ = self.data.save_to(path);
        }
    }
}

impl Drop for PrefsStore {
    fn drop(&mut self) {
        self.flush_now();
    }
}

fn non_empty_abs(val: Option<OsString>) -> Option<PathBuf> {
    val.filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn prefs_file_path_from(
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
    appdata: Option<OsString>,
    userprofile: Option<OsString>,
) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = {
        let _ = (xdg_config_home, home);
        non_empty_abs(appdata)
            .or_else(|| non_empty_abs(userprofile).map(|p| p.join("AppData").join("Roaming")))
    };
    #[cfg(target_os = "macos")]
    let base = {
        let _ = (xdg_config_home, appdata, userprofile);
        non_empty_abs(home).map(|h| h.join("Library").join("Application Support"))
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = {
        let _ = (appdata, userprofile);
        non_empty_abs(xdg_config_home).or_else(|| non_empty_abs(home).map(|h| h.join(".config")))
    };

    base.map(|dir| dir.join("rpg").join("preferences.json"))
}

fn prefs_file_path() -> Option<PathBuf> {
    prefs_file_path_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
        std::env::var_os("APPDATA"),
        std::env::var_os("USERPROFILE"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_prefs_roundtrip_sanitize_and_corrupt_json_fallback() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let path = dir.path().join("prefs.json");
        let mut prefs = UserPrefs {
            ui_theme: UiTheme::Dark,
            accent_theme: AccentTheme::Forest,
            sidebar_width: f32::NAN,
            recent_files: vec![
                PathBuf::new(),
                PathBuf::from("/tmp/a.pdf"),
                PathBuf::from("/tmp/a.pdf"),
            ],
            ..UserPrefs::default()
        };
        for i in 0..24 {
            prefs.push_recent(PathBuf::from(format!("/tmp/doc_{i}.pdf")));
        }
        prefs.sanitize();
        assert_eq!(prefs.sidebar_width, 248.0);
        assert_eq!(prefs.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(prefs.recent_files[0], PathBuf::from("/tmp/doc_23.pdf"));

        prefs.sidebar_width = 50.0;
        prefs.sanitize();
        assert_eq!(prefs.sidebar_width, 220.0);

        assert!(prefs.save_to(&path).is_ok());
        let loaded = UserPrefs::load_from(&path);
        assert_eq!(loaded.ui_theme, UiTheme::Dark);
        assert_eq!(loaded.accent_theme, AccentTheme::Forest);
        assert_eq!(loaded.recent_files, prefs.recent_files);

        // Corrupt JSON falls back cleanly to defaults without panic.
        assert!(std::fs::write(&path, b"{corrupt json").is_ok());
        let fallback = UserPrefs::load_from(&path);
        assert_eq!(fallback.ui_theme, UiTheme::Light);
        assert_eq!(fallback.accent_theme, AccentTheme::Crimson);
    }

    #[test]
    fn prefs_store_headless_isolation_debounce_and_background_flush() {
        let mut headless = PrefsStore::headless();
        headless.data.ui_theme = UiTheme::Dark;
        headless.mark_dirty();
        assert!(headless.tick_flush().is_none());
        headless.flush_now();

        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let path = dir.path().join("nested").join("prefs.json");
        let mut store = PrefsStore::with_path(path.clone());
        store.data.accent_theme = AccentTheme::ClassicBlue;
        store.mark_dirty();
        let wait = store.tick_flush();
        assert!(wait.is_some(), "should return remaining debounce duration");
        assert!(
            !path.exists(),
            "should not write synchronously before debounce"
        );

        store.flush_now();
        assert!(path.exists(), "flush_now must complete persistence");
        let loaded = UserPrefs::load_from(&path);
        assert_eq!(loaded.accent_theme, AccentTheme::ClassicBlue);
    }

    #[test]
    fn prefs_file_path_rejects_empty_and_relative_env_vars() {
        assert_eq!(
            prefs_file_path_from(
                Some(OsString::from("")),
                Some(OsString::from("")),
                Some(OsString::from("")),
                Some(OsString::from("")),
            ),
            None
        );
        assert_eq!(
            prefs_file_path_from(
                Some(OsString::from("relative/cfg")),
                Some(OsString::from("relative/home")),
                Some(OsString::from("relative/appdata")),
                Some(OsString::from("relative/profile")),
            ),
            None
        );
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        assert_eq!(
            prefs_file_path_from(
                Some(OsString::from("relative/xdg")),
                Some(OsString::from("/home/tester")),
                None,
                None,
            ),
            Some(PathBuf::from("/home/tester/.config/rpg/preferences.json"))
        );
    }
}
