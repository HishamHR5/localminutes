//! Audio files of one recording: WAV while recording, AAC after processing.
//! Conversion uses the macOS tool `/usr/bin/afconvert` (no extra dependency).

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use lm_capture::{ME, OTHERS};

const AFCONVERT: &str = "/usr/bin/afconvert";

pub fn wav_path(dir: &Path, track: &str) -> PathBuf {
    dir.join(format!("{track}.wav"))
}

pub fn m4a_path(dir: &Path, track: &str) -> PathBuf {
    dir.join(format!("{track}.m4a"))
}

/// The file of a track that exists (WAV first).
pub fn track_file(dir: &Path, track: &str) -> Option<PathBuf> {
    [wav_path(dir, track), m4a_path(dir, track)].into_iter().find(|p| p.exists())
}

fn afconvert(args: &[&str]) -> Result<()> {
    let out = Command::new(AFCONVERT).args(args).output().context("cannot run afconvert")?;
    if !out.status.success() {
        bail!("afconvert failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Any audio file to WAV (16 kHz, 16-bit, mono).
pub fn decode(from: &Path, to: &Path) -> Result<()> {
    afconvert(&["-f", "WAVE", "-d", "LEI16@16000", "-c", "1", &from.to_string_lossy(), &to.to_string_lossy()])
}

/// WAV to AAC (`.m4a`, 32 kbit/s mono).
pub fn encode(from: &Path, to: &Path) -> Result<()> {
    afconvert(&["-f", "m4af", "-d", "aac", "-b", "32000", &from.to_string_lossy(), &to.to_string_lossy()])
}

/// Makes sure that both WAV files exist: decodes compressed tracks again
/// (for a re-process). The decoded WAV files are temporary.
pub fn ensure_wavs(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut temp = Vec::new();
    for track in [OTHERS, ME] {
        let (wav, m4a) = (wav_path(dir, track), m4a_path(dir, track));
        if !wav.exists() && m4a.exists() {
            let tmp = dir.join(format!(".{track}.decoded.wav"));
            decode(&m4a, &tmp)?;
            std::fs::rename(&tmp, &wav)?;
            temp.push(wav);
        }
    }
    Ok(temp)
}

/// Converts both WAV files to AAC (`.m4a`, 32 kbit/s mono), then deletes the WAV files.
pub fn compress(dir: &Path) -> Result<()> {
    for track in [OTHERS, ME] {
        let (wav, m4a) = (wav_path(dir, track), m4a_path(dir, track));
        if !wav.exists() {
            continue;
        }
        let tmp = dir.join(format!(".{track}.tmp.m4a"));
        encode(&wav, &tmp)?;
        if std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0) == 0 {
            let _ = std::fs::remove_file(&tmp);
            bail!("afconvert wrote an empty file for {track}");
        }
        std::fs::rename(&tmp, &m4a)?;
        std::fs::remove_file(&wav)?;
    }
    Ok(())
}

/// `~/...` when the path is below the home folder (for the note frontmatter).
pub fn display_path(p: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = p.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    p.display().to_string()
}
