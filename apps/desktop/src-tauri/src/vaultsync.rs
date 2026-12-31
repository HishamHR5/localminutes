//! The vault watcher in the app (section 9.5): changes in Obsidian go to the index.
//!
//! macOS asks the user before the app can read the Desktop, the Documents
//! folder or a cloud folder. It holds the first call until the user answers.
//! So the vault opens on its own thread: the window, the menu and the meeting
//! detection work during that time.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use lm_core::types::events;
use lm_pipeline::Ctx;
use tauri::{AppHandle, Emitter, Manager};

use crate::jobs::Job;
use crate::state::{AppState, lock};
use crate::tray;

/// Without access, the app tries again after this time.
const RETRY_EVERY: Duration = Duration::from_secs(5);
/// A vault that opens faster than this gives no message.
const SHOW_WAIT_AFTER: Duration = Duration::from_secs(1);

#[derive(Default)]
enum Access {
    /// Open, or no vault in the settings.
    #[default]
    Ready,
    Opening(Instant),
    Failed(String),
}

/// The connection to the vault folder.
#[derive(Default)]
pub struct VaultLink {
    /// Counts the restarts: a thread of an older vault stops.
    run: u64,
    access: Access,
    watcher: Option<lm_watcher::VaultWatcher>,
}

impl VaultLink {
    /// What the user must do, or `None` when the vault is open.
    pub fn problem(&self) -> Option<String> {
        match &self.access {
            Access::Ready => None,
            Access::Opening(since) if since.elapsed() < SHOW_WAIT_AFTER => None,
            Access::Opening(_) => Some(
                "macOS asks if LocalMinutes can open your notes folder. Click Allow in that message. \
                 If you do not see it, open System Settings → Privacy & Security → Files and Folders."
                    .into(),
            ),
            Access::Failed(text) => Some(text.clone()),
        }
    }
}

fn failure_text(root: &Path, e: &anyhow::Error) -> String {
    let kind = e.chain().find_map(|c| c.downcast_ref::<std::io::Error>()).map(std::io::Error::kind);
    match kind {
        Some(std::io::ErrorKind::PermissionDenied) => {
            "LocalMinutes has no access to your notes folder. Open System Settings → Privacy & Security → \
             Files and Folders, and turn on the folder for LocalMinutes."
                .into()
        }
        Some(std::io::ErrorKind::NotFound) => format!(
            "The notes folder {} is not there. Connect the disk, or select a different folder in Settings.",
            root.display()
        ),
        _ => format!("LocalMinutes cannot open the notes folder: {e:#}"),
    }
}

/// Starts (or restarts) the watcher for the vault in the settings. Returns at once.
pub fn restart(app: &AppHandle) {
    let state = app.state::<AppState>();
    let root = state.settings().vault_dir();
    let (run, old) = {
        let mut link = lock(&state.vault);
        link.run += 1;
        link.access = if root.is_some() { Access::Opening(Instant::now()) } else { Access::Ready };
        (link.run, link.watcher.take())
    };
    drop(old);
    let Some(root) = root else {
        tracing::info!("no vault folder: the watcher is off");
        return;
    };
    let h = app.clone();
    let opener = std::thread::Builder::new().name("vault".into()).spawn(move || open_loop(&h, &root, run));
    if let Err(e) = opener {
        tracing::error!(error = %e, "cannot start the vault thread");
    }
    // The menu bar shows a wait that takes longer.
    let h = app.clone();
    let _ = std::thread::Builder::new().name("vault-wait".into()).spawn(move || {
        std::thread::sleep(SHOW_WAIT_AFTER + Duration::from_millis(100));
        let waits = lock(&h.state::<AppState>().vault).problem().is_some();
        if waits {
            tracing::info!("the vault is not open yet: macOS can wait for the user's answer");
            tray::refresh(&h);
        }
    });
}

/// Opens the vault. Tries again until it is open or the settings change.
fn open_loop(app: &AppHandle, root: &Path, run: u64) {
    let state = app.state::<AppState>();
    let mut failed = false;
    loop {
        let result = lm_vault::check_readable(root).and_then(|()| watch(app, root));
        {
            let mut link = lock(&state.vault);
            if link.run != run {
                return;
            }
            match result {
                Ok(w) => {
                    link.watcher = Some(w);
                    link.access = Access::Ready;
                }
                Err(e) => {
                    let text = failure_text(root, &e);
                    if !matches!(&link.access, Access::Failed(old) if *old == text) {
                        tracing::warn!(error = %format!("{e:#}"), "cannot open the vault; the app tries again");
                    }
                    link.access = Access::Failed(text);
                }
            }
        }
        tray::refresh(app);
        if lock(&state.vault).watcher.is_some() {
            tracing::info!(vault = %root.display(), "watching the vault");
            if failed {
                // The sync and the retry at the start had no vault.
                let _ = state.jobs.send(Job::FullSync);
                let _ = state.jobs.send(Job::RetryPending);
            }
            return;
        }
        failed = true;
        std::thread::sleep(RETRY_EVERY);
        if lock(&state.vault).run != run {
            return;
        }
    }
}

fn watch(app: &AppHandle, root: &Path) -> Result<lm_watcher::VaultWatcher> {
    let handle = app.clone();
    lm_watcher::start(root, move |batch| {
        let state = handle.state::<AppState>();
        let settings = state.settings();
        match lm_pipeline::service::sync_changes(
            &Ctx { settings: &settings, paths: &state.paths },
            &batch.changed,
            &batch.removed,
        ) {
            Ok(r) => {
                tracing::info!(
                    changed = batch.changed.len(),
                    removed = batch.removed.len(),
                    meetings = r.meetings_indexed.len(),
                    people = r.people_updated.len(),
                    merges = r.merges.len(),
                    "vault changes indexed"
                );
                let _ = handle.emit(events::VAULT_CHANGED, ());
            }
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "vault changes not indexed"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_vault_gives_no_message() {
        let mut link = VaultLink::default();
        assert_eq!(link.problem(), None);
        link.access = Access::Opening(Instant::now());
        assert_eq!(link.problem(), None);
        link.access = Access::Opening(Instant::now() - Duration::from_secs(3));
        assert!(link.problem().unwrap().contains("Click Allow"));
    }

    #[cfg(unix)]
    #[test]
    fn the_message_tells_what_to_do() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let set = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        set(0o000);
        let e = lm_vault::check_readable(dir.path()).unwrap_err();
        set(0o700);
        assert!(failure_text(dir.path(), &e).contains("Files and Folders"));
        assert!(lm_vault::check_readable(dir.path()).is_ok());
        let gone = dir.path().join("gone");
        let e = lm_vault::check_readable(&gone).unwrap_err();
        assert!(failure_text(&gone, &e).contains("is not there"));
    }
}
