//! Locations of the app data folder (`~/LocalMinutes` by default).
//!
//! Set the `LOCALMINUTES_HOME` environment variable to use a different root
//! folder (tests and development use this).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Environment variable that overrides the data root folder.
pub const HOME_ENV: &str = "LOCALMINUTES_HOME";

/// All fixed locations below the data root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub root: PathBuf,
    pub settings_file: PathBuf,
    pub index_db: PathBuf,
    pub voiceprints_backup: PathBuf,
    pub logs_dir: PathBuf,
    /// Default audio folder when `audio_location = outside`.
    pub audio_dir: PathBuf,
    /// Notes wait here when the vault is not available (section 16).
    pub pending_dir: PathBuf,
    /// Default folder for downloaded speech models.
    pub models_dir: PathBuf,
}

impl AppPaths {
    /// Paths below an explicit root folder.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            settings_file: root.join("settings.toml"),
            index_db: root.join("index.db"),
            voiceprints_backup: root.join("voiceprints.json"),
            logs_dir: root.join("logs"),
            audio_dir: root.join("audio"),
            pending_dir: root.join("pending"),
            models_dir: root.join("models"),
            root,
        }
    }

    /// Paths from `LOCALMINUTES_HOME`, or `~/LocalMinutes`.
    pub fn resolve() -> Result<Self> {
        if let Some(root) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Ok(Self::with_root(PathBuf::from(root)));
        }
        let home = dirs::home_dir().context("cannot find the home folder")?;
        Ok(Self::with_root(home.join("LocalMinutes")))
    }

    /// Creates every folder that the app needs. Existing folders stay as they are.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [&self.root, &self.logs_dir, &self.audio_dir, &self.pending_dir, &self.models_dir] {
            std::fs::create_dir_all(dir).with_context(|| format!("cannot create folder {}", dir.display()))?;
        }
        Ok(())
    }
}

/// Replaces a leading `~` with the home folder.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_path_buf();
    };
    match dirs::home_dir() {
        Some(home) => home.join(rest),
        None => path.to_path_buf(),
    }
}

/// Replaces the home folder prefix with `~` (for paths in notes).
pub fn contract_tilde(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return Path::new("~").join(rest).to_string_lossy().into_owned();
    }
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_root_layout() {
        let p = AppPaths::with_root("/x/LM");
        assert_eq!(p.settings_file, PathBuf::from("/x/LM/settings.toml"));
        assert_eq!(p.index_db, PathBuf::from("/x/LM/index.db"));
        assert_eq!(p.audio_dir, PathBuf::from("/x/LM/audio"));
    }

    #[test]
    fn ensure_dirs_creates_all() {
        let tmp = tempfile::tempdir().unwrap();
        let p = AppPaths::with_root(tmp.path().join("LM"));
        p.ensure_dirs().unwrap();
        p.ensure_dirs().unwrap(); // second call is a no-op
        for d in [&p.logs_dir, &p.audio_dir, &p.pending_dir, &p.models_dir] {
            assert!(d.is_dir(), "{} missing", d.display());
        }
    }

    #[test]
    fn tilde_round_trip() {
        let home = dirs::home_dir().unwrap();
        let abs = home.join("LocalMinutes/audio/x");
        assert_eq!(contract_tilde(&abs), "~/LocalMinutes/audio/x");
        assert_eq!(expand_tilde(Path::new("~/LocalMinutes/audio/x")), abs);
        assert_eq!(expand_tilde(Path::new("/abs")), PathBuf::from("/abs"));
    }
}
