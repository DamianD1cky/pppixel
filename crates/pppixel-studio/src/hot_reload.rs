
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotReloadKind {
    StyleDna,
    Scene,
    Vox,
    Luau,
    Wgsl,
}

impl HotReloadKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::StyleDna => "style.dna.json",
            Self::Scene => "scene.json",
            Self::Vox => ".vox",
            Self::Luau => ".luau",
            Self::Wgsl => ".wgsl",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HotReloadEvent {
    pub kind: HotReloadKind,
    pub path: PathBuf,
    pub detected_at: Instant,
}

/// Classifies a changed disk path into one of the 5 live hot-reloadable PPPixel asset categories.
/// Ignores atomic-write temporary files (`.pppixel.tmp.*` or hidden dotfiles).
pub fn classify_hot_reload_path(path: &Path) -> Option<HotReloadKind> {
    let fname = path.file_name()?.to_str()?;
    if fname.starts_with('.') || fname.contains(".pppixel.tmp.") || fname.ends_with('~') {
        return None;
    }
    let lower = fname.to_ascii_lowercase();
    if lower == "style.dna.json" || lower.ends_with(".dna.json") {
        return Some(HotReloadKind::StyleDna);
    }
    if lower.ends_with(".scene.json") {
        return Some(HotReloadKind::Scene);
    }
    if lower.ends_with(".vox") {
        return Some(HotReloadKind::Vox);
    }
    if lower.ends_with(".luau") || lower.ends_with(".lua") {
        return Some(HotReloadKind::Luau);
    }
    if lower.ends_with(".wgsl") {
        return Some(HotReloadKind::Wgsl);
    }
    None
}

/// Watches a project directory recursively via `notify::RecommendedWatcher` for zero-recompile
/// hot reload across `.vox`, `style.dna.json`, `.scene.json`, `.luau`, and `.wgsl` files.
pub struct DiskHotReloader {
    _watcher: RecommendedWatcher,
    rx: Receiver<HotReloadEvent>,
    watched_root: PathBuf,
}

impl DiskHotReloader {
    pub fn watch_dir(root: &Path) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<HotReloadEvent>();
        let mut watcher = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                let Ok(ev) = res else {
                    return;
                };
                let relevant = matches!(
                    ev.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
                );
                if !relevant {
                    return;
                }
                let now = Instant::now();
                for path in ev.paths {
                    if let Some(kind) = classify_hot_reload_path(&path) {
                        let _ = tx.send(HotReloadEvent {
                            kind,
                            path,
                            detected_at: now,
                        });
                    }
                }
            },
            Config::default(),
        )
        .map_err(|e| format!("Failed to initialize filesystem watcher: {e}"))?;

        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch '{}': {e}", root.display()))?;

        Ok(Self {
            _watcher: watcher,
            rx,
            watched_root: root.to_path_buf(),
        })
    }

    pub fn watched_root(&self) -> &Path {
        &self.watched_root
    }

    /// Non-blocking drain returning deduplicated hot-reload events (preserving latest timestamp).
    pub fn drain_events(&self) -> Vec<HotReloadEvent> {
        let mut raw = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            raw.push(ev);
        }
        if raw.len() <= 1 {
            return raw;
        }
        let mut seen = HashSet::new();
        let mut deduped = Vec::with_capacity(raw.len());
        for ev in raw.into_iter().rev() {
            if seen.insert(ev.path.clone()) {
                deduped.push(ev);
            }
        }
        deduped.reverse();
        deduped
    }
}
