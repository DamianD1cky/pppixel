use std::path::Path;
use std::sync::mpsc::{self, Receiver};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use pppixel_core::{EngineError, EngineResult, ErrorStage};

/// Lightweight filesystem notification watcher paired with `ProjectStore::scan_changes` SHA-256
/// diffing (zero wall-clock debounce).
pub struct HotReloadWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<notify::Result<Event>>,
}

impl HotReloadWatcher {
    pub fn watch(project_root: &Path) -> EngineResult<Self> {
        let (tx, rx) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(move |res| {
                let _ = tx.send(res);
            })
            .map_err(|err| EngineError::Validation {
                stage: ErrorStage::Store,
                message: format!("failed to create notify watcher: {err}"),
            })?;
        watcher
            .watch(project_root, RecursiveMode::Recursive)
            .map_err(|err| EngineError::Validation {
                stage: ErrorStage::Store,
                message: format!("failed to watch '{}': {err}", project_root.display()),
            })?;
        Ok(Self {
            _watcher: watcher,
            rx,
        })
    }

    /// Drains all pending filesystem notifications, returning `(saw_valid_event, watcher_errors)`
    /// so watcher failures are never silently dropped.
    pub fn drain_pending(&self) -> (bool, Vec<String>) {
        let mut saw_any = false;
        let mut errors = Vec::new();
        while let Ok(res) = self.rx.try_recv() {
            match res {
                Ok(_) => saw_any = true,
                Err(err) => errors.push(err.to_string()),
            }
        }
        (saw_any, errors)
    }
}
