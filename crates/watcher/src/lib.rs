//! Vault watcher: vault changes update the index (section 9.5).
//!
//! Events are debounced for 2 seconds. Files that the app wrote itself (same
//! content hash) are skipped. The callback gets changed and removed notes;
//! `lm_index::sync::Syncer::apply` does the rest.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use notify_debouncer_full::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};

/// Events are collected for this long before the app reacts.
pub const DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(2);

/// Changed and removed note paths of one debounced batch.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Batch {
    pub changed: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

/// Sorts event paths into changed and removed notes. Skips files outside the
/// vault notes (`.obsidian`, `.trash`, non-Markdown) and the app's own writes.
pub fn classify(vault: &Path, paths: impl IntoIterator<Item = PathBuf>) -> Batch {
    let unique: BTreeSet<PathBuf> = paths.into_iter().collect();
    let mut b = Batch::default();
    for p in unique {
        if !lm_vault::scan::is_vault_note(vault, &p) {
            continue;
        }
        match std::fs::read(&p) {
            Ok(data) if lm_vault::is_own_write(&p, &data) => {}
            Ok(_) => b.changed.push(p),
            Err(_) => b.removed.push(p),
        }
    }
    b
}

/// Keeps the watcher alive. Drop it to stop.
pub struct VaultWatcher {
    _debouncer: Debouncer<RecommendedWatcher, RecommendedCache>,
}

/// Watches the vault folder recursively and calls `on_batch` for each batch
/// that has at least one note.
pub fn start(vault: &Path, on_batch: impl Fn(Batch) + Send + 'static) -> Result<VaultWatcher> {
    // FSEvents reports canonical paths (/private/var/...); compare with those.
    let root = vault.canonicalize().with_context(|| format!("cannot open the vault {}", vault.display()))?;
    let root2 = root.clone();
    let mut debouncer = new_debouncer(DEBOUNCE, None, move |result: DebounceEventResult| match result {
        Ok(events) => {
            let batch = classify(&root2, events.into_iter().flat_map(|e| e.event.paths));
            if !batch.changed.is_empty() || !batch.removed.is_empty() {
                on_batch(batch);
            }
        }
        Err(errors) => {
            for e in errors {
                tracing::warn!(error = %e, "vault watcher");
            }
        }
    })?;
    debouncer.watch(&root, RecursiveMode::Recursive)?;
    tracing::info!(vault = %root.display(), "vault watcher started");
    Ok(VaultWatcher { _debouncer: debouncer })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn classify_skips_config_and_own_writes() {
        let dir = tempfile::tempdir().unwrap();
        let v = dir.path();
        std::fs::create_dir_all(v.join(".obsidian")).unwrap();
        std::fs::write(v.join(".obsidian/app.md"), "x").unwrap();
        std::fs::write(v.join("mine.md"), "x").unwrap();
        lm_vault::write_file(&v.join("app.md"), "y").unwrap();
        let b =
            classify(v, [v.join(".obsidian/app.md"), v.join("mine.md"), v.join("app.md"), v.join("gone.md"), v.join("a.png")]);
        assert_eq!(b.changed, vec![v.join("mine.md")]);
        assert_eq!(b.removed, vec![v.join("gone.md")]);
    }

    #[test]
    fn watcher_reports_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = start(&root, move |b| {
            let _ = tx.send(b);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(root.join("note.md"), "hello").unwrap();
        let b = rx.recv_timeout(Duration::from_secs(10)).expect("no event");
        assert_eq!(b.changed, vec![root.join("note.md")]);
    }
}
