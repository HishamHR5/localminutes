//! Model files: what to download and where it goes (constraint 2).
//!
//! Only `localminutes download-models` (or the "Download models" button)
//! downloads. Every other code path only checks that the files exist.

use std::path::{Path, PathBuf};

/// One file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    /// HTTPS URL with a fixed version (release tag or commit).
    pub url: String,
    /// Lower-case hex SHA-256 of the downloaded file.
    pub sha256: String,
    pub size: u64,
    /// Destination, relative to the models folder.
    pub dest: String,
    /// The file is a `.tar.bz2` archive. Unpack it into the models folder,
    /// then delete it.
    pub unpack: bool,
}

/// A model that the app needs.
#[derive(Debug, Clone)]
pub struct ModelSpec {
    pub name: &'static str,
    pub files: Vec<RemoteFile>,
    /// Files (relative to the models folder) that must exist after the download.
    pub installed: Vec<String>,
    /// The folder or file (relative to the models folder) that holds the
    /// whole model. Deleting the model removes it. One path part only.
    pub root: String,
}

impl ModelSpec {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Installed files that do not exist in `models_dir`.
    pub fn missing(&self, models_dir: &Path) -> Vec<PathBuf> {
        self.installed.iter().map(|p| models_dir.join(p)).filter(|p| !p.is_file()).collect()
    }

    pub fn is_installed(&self, models_dir: &Path) -> bool {
        self.missing(models_dir).is_empty()
    }
}

/// Error text when a model is missing. Tells the user what to do.
pub fn missing_error(spec: &ModelSpec, models_dir: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "the {} model is not installed in {}. Download it on the Models page of the app, \
         or run: localminutes download-models",
        spec.name,
        models_dir.display()
    )
}

/// Files of a model on Hugging Face, at a fixed revision: `(file, sha256, size)`.
/// They go to `<folder>/<file>` in the models folder.
pub fn hugging_face(repo: &str, revision: &str, folder: &str, files: &[(&str, &str, u64)]) -> (Vec<RemoteFile>, Vec<String>) {
    let remote: Vec<RemoteFile> = files
        .iter()
        .map(|(file, sha256, size)| RemoteFile {
            url: format!("https://huggingface.co/{repo}/resolve/{revision}/{file}"),
            sha256: (*sha256).into(),
            size: *size,
            dest: format!("{folder}/{file}"),
            unpack: false,
        })
        .collect();
    let installed = remote.iter().map(|f| f.dest.clone()).collect();
    (remote, installed)
}
