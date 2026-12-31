//! Shared code for LocalMinutes: settings, paths, safety checks, shared types.

pub mod fsutil;
pub mod logging;
pub mod models;
pub mod net;
pub mod paths;
pub mod priority;
pub mod settings;
pub mod summary;
pub mod transcript;
pub mod types;

pub use paths::AppPaths;
pub use settings::Settings;

/// Result type of the core traits.
pub type Result<T> = anyhow::Result<T>;

/// First-start setup: create the folders and the settings file.
/// Returns the settings and `true` when the settings file was new.
pub fn bootstrap(paths: &AppPaths) -> Result<(Settings, bool)> {
    paths.ensure_dirs()?;
    Settings::load_or_create(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_creates_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let p = AppPaths::with_root(tmp.path().join("LocalMinutes"));
        let (_, created) = bootstrap(&p).unwrap();
        assert!(created);
        assert!(p.settings_file.is_file());
        assert!(p.logs_dir.is_dir() && p.audio_dir.is_dir() && p.pending_dir.is_dir());
        let (_, created) = bootstrap(&p).unwrap();
        assert!(!created);
    }
}
