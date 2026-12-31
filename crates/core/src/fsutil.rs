//! File helpers. All writes of user-visible files go through [`atomic_write`].

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

/// Writes `data` to a temp file in the same folder, then renames it over `path`.
///
/// A reader (Obsidian, the watcher) sees the old file or the new file, never a
/// half-written file.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create folder {}", dir.display()))?;
    let file_name = path.file_name().with_context(|| format!("no file name in {}", path.display()))?.to_string_lossy();
    // A leading dot keeps the temp file out of the Obsidian file list.
    let tmp = dir.join(format!(".{file_name}.lm-tmp-{}", std::process::id()));
    let result = (|| -> Result<()> {
        let mut f = std::fs::File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path).with_context(|| format!("cannot rename {} to {}", tmp.display(), path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("sub/a.md");
        atomic_write(&f, b"one").unwrap();
        atomic_write(&f, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
        let leftovers: Vec<_> = std::fs::read_dir(f.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("lm-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
