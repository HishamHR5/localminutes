//! One recorded track (`others` or `me`), written as 30-second WAV chunks.
//!
//! All tracks of a session share one start time. When a source starts late or
//! starts again (device change, meeting app restart, sleep), the writer adds silence
//! so that sample N of every track is the same moment in time.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::wav::{WavWriter, read_samples};

/// A run of silence that the writer added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    pub at_ms: u64,
    pub len_ms: u64,
    pub reason: String,
}

/// Result of a finished track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackSummary {
    pub name: String,
    pub file: String,
    pub samples: u64,
    pub duration_ms: u64,
    pub gaps: Vec<Gap>,
    /// Peak sample value as a fraction of full scale (0.0–1.0).
    pub peak: f32,
    /// RMS level of the whole track in dBFS.
    pub rms_dbfs: f32,
    /// Part of the 100 ms blocks that are louder than -50 dBFS.
    pub active_ratio: f32,
}

/// Silence threshold for `active_ratio`, about -50 dBFS.
const ACTIVE_THRESHOLD: f64 = 32768.0 * 0.003_16;

pub struct TrackWriter {
    name: String,
    dir: PathBuf,
    rate: u32,
    t0: Instant,
    chunk_len: u64,
    current: Option<WavWriter>,
    chunk_index: u32,
    total: u64,
    gaps: Vec<Gap>,
    // Statistics
    peak: i32,
    sum_sq: f64,
    block_sum_sq: f64,
    block_len: u64,
    blocks: u64,
    active_blocks: u64,
    recent_peak: i32,
}

impl TrackWriter {
    /// `dir` is the session folder. Chunks go to `dir/chunks/<name>-NNNN.wav`.
    pub fn new(dir: &Path, name: &str, rate: u32, chunk_seconds: u32, t0: Instant) -> Result<Self> {
        std::fs::create_dir_all(chunk_dir(dir)).with_context(|| format!("cannot create {}", chunk_dir(dir).display()))?;
        Ok(Self {
            name: name.to_string(),
            dir: dir.to_path_buf(),
            rate,
            t0,
            chunk_len: u64::from(rate) * u64::from(chunk_seconds),
            current: None,
            chunk_index: 0,
            total: 0,
            gaps: Vec::new(),
            peak: 0,
            sum_sq: 0.0,
            block_sum_sq: 0.0,
            block_len: 0,
            blocks: 0,
            active_blocks: 0,
            recent_peak: 0,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn samples(&self) -> u64 {
        self.total
    }

    fn ms(&self, samples: u64) -> u64 {
        samples * 1000 / u64::from(self.rate)
    }

    /// Adds silence up to the current time, minus a small allowance for
    /// device latency. Call it when a source starts or starts again.
    pub fn pad_to_now(&mut self, reason: &str) -> Result<()> {
        let expected = (self.t0.elapsed().as_secs_f64() * f64::from(self.rate)) as u64;
        let allowance = u64::from(self.rate) / 20; // 50 ms
        let target = expected.saturating_sub(allowance);
        if target > self.total {
            let missing = target - self.total;
            // Do not record tiny start-up delays as gaps.
            if missing > u64::from(self.rate) / 10 {
                self.gaps.push(Gap { at_ms: self.ms(self.total), len_ms: self.ms(missing), reason: reason.to_string() });
            }
            self.write_silence(missing)?;
        }
        Ok(())
    }

    /// Writes samples that arrive now from a live source. When the track is
    /// more than 0.5 s behind the clock (the source sent nothing for a while),
    /// silence fills the time before these samples.
    pub fn write_live(&mut self, samples: &[i16], reason: &str) -> Result<()> {
        let expected_end = (self.t0.elapsed().as_secs_f64() * f64::from(self.rate)) as u64;
        let len = samples.len() as u64;
        if self.total + len + u64::from(self.rate) / 2 < expected_end {
            let allowance = u64::from(self.rate) / 20; // 50 ms of device latency
            let start = expected_end.saturating_sub(len + allowance);
            let missing = start.saturating_sub(self.total);
            self.gaps.push(Gap { at_ms: self.ms(self.total), len_ms: self.ms(missing), reason: reason.to_string() });
            self.write_silence(missing)?;
        }
        self.write(samples)
    }

    fn write_silence(&mut self, mut n: u64) -> Result<()> {
        let zeros = vec![0i16; self.rate as usize];
        while n > 0 {
            let k = n.min(zeros.len() as u64) as usize;
            self.write(&zeros[..k])?;
            n -= k as u64;
        }
        Ok(())
    }

    pub fn write(&mut self, mut samples: &[i16]) -> Result<()> {
        while !samples.is_empty() {
            if self.current.is_none() {
                self.chunk_index += 1;
                let path = chunk_path(&self.dir, &self.name, self.chunk_index);
                self.current = Some(WavWriter::create(&path, self.rate)?);
            }
            let w = self.current.as_mut().expect("chunk is open");
            let room = (self.chunk_len - w.samples()) as usize;
            let (now, rest) = samples.split_at(room.min(samples.len()));
            w.write(now)?;
            let chunk_full = w.samples() >= self.chunk_len;
            self.account(now);
            if chunk_full {
                self.current.take().expect("chunk is open").finish()?;
            }
            samples = rest;
        }
        Ok(())
    }

    fn account(&mut self, samples: &[i16]) {
        let block = u64::from(self.rate) / 10; // 100 ms
        for &s in samples {
            let a = i32::from(s).abs();
            self.peak = self.peak.max(a);
            self.recent_peak = self.recent_peak.max(a);
            let v = f64::from(s);
            self.sum_sq += v * v;
            self.block_sum_sq += v * v;
            self.block_len += 1;
            if self.block_len == block {
                self.blocks += 1;
                if (self.block_sum_sq / block as f64).sqrt() > ACTIVE_THRESHOLD {
                    self.active_blocks += 1;
                }
                self.block_sum_sq = 0.0;
                self.block_len = 0;
            }
        }
        self.total += samples.len() as u64;
    }

    /// Peak since the last call, as a fraction of full scale. Resets the value.
    pub fn take_recent_peak(&mut self) -> f32 {
        let p = self.recent_peak;
        self.recent_peak = 0;
        p as f32 / 32768.0
    }

    /// Makes written data visible to readers of the chunk file.
    pub fn flush(&mut self) -> Result<()> {
        if let Some(w) = self.current.as_mut() {
            w.flush()?;
        }
        Ok(())
    }

    /// Pads to `end_samples`, closes the last chunk, and joins all chunks into
    /// `<dir>/<name>.wav`. The chunk files are deleted after a successful join.
    pub fn finish(mut self, end_samples: u64) -> Result<TrackSummary> {
        if end_samples > self.total {
            let missing = end_samples - self.total;
            if missing > u64::from(self.rate) / 10 {
                self.gaps.push(Gap {
                    at_ms: self.ms(self.total),
                    len_ms: self.ms(missing),
                    reason: "no audio at the end".into(),
                });
            }
            self.write_silence(missing)?;
        }
        if let Some(w) = self.current.take() {
            w.finish()?;
        }
        let file = join_chunks(&self.dir, &self.name, self.rate)?;
        let rms = if self.total > 0 { (self.sum_sq / self.total as f64).sqrt() } else { 0.0 };
        Ok(TrackSummary {
            name: self.name.clone(),
            file: file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            samples: self.total,
            duration_ms: self.ms(self.total),
            gaps: self.gaps.clone(),
            peak: self.peak as f32 / 32768.0,
            rms_dbfs: dbfs(rms),
            active_ratio: if self.blocks > 0 { self.active_blocks as f32 / self.blocks as f32 } else { 0.0 },
        })
    }
}

pub fn dbfs(rms: f64) -> f32 {
    if rms <= 0.0 { -120.0 } else { (20.0 * (rms / 32768.0).log10()).max(-120.0) as f32 }
}

pub fn chunk_dir(dir: &Path) -> PathBuf {
    dir.join("chunks")
}

fn chunk_path(dir: &Path, name: &str, index: u32) -> PathBuf {
    chunk_dir(dir).join(format!("{name}-{index:04}.wav"))
}

/// Chunk files of one track, in order.
pub fn list_chunks(dir: &Path, name: &str) -> Result<Vec<PathBuf>> {
    let cdir = chunk_dir(dir);
    if !cdir.is_dir() {
        return Ok(Vec::new());
    }
    let prefix = format!("{name}-");
    let mut chunks: Vec<PathBuf> = std::fs::read_dir(&cdir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().map(|f| f.to_string_lossy()).is_some_and(|f| f.starts_with(&prefix) && f.ends_with(".wav")))
        .collect();
    chunks.sort();
    Ok(chunks)
}

/// Joins the chunks of a track into `<dir>/<name>.wav` (temp file + rename),
/// then deletes the chunks. Safe to run again after a crash.
pub fn join_chunks(dir: &Path, name: &str, rate: u32) -> Result<PathBuf> {
    let out = dir.join(format!("{name}.wav"));
    let chunks = list_chunks(dir, name)?;
    if chunks.is_empty() && out.exists() {
        return Ok(out);
    }
    let tmp = dir.join(format!(".{name}.wav.joining"));
    let mut w = WavWriter::create(&tmp, rate)?;
    for c in &chunks {
        let (r, samples) = read_samples(c)?;
        if r != 0 && r != rate {
            anyhow::bail!("{} has sample rate {r}, expected {rate}", c.display());
        }
        w.write(&samples)?;
    }
    w.finish()?;
    std::fs::rename(&tmp, &out).with_context(|| format!("cannot rename {} to {}", tmp.display(), out.display()))?;
    for c in &chunks {
        let _ = std::fs::remove_file(c);
    }
    let _ = std::fs::remove_dir(chunk_dir(dir)); // only removes an empty folder
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn chunks_rotate_and_join() {
        let dir = tempfile::tempdir().unwrap();
        // 1-second chunks at 100 Hz to keep the test small.
        let mut t = TrackWriter::new(dir.path(), "me", 100, 1, Instant::now()).unwrap();
        let data: Vec<i16> = (0..250).map(|i| i as i16).collect();
        t.write(&data).unwrap();
        assert_eq!(list_chunks(dir.path(), "me").unwrap().len(), 3);
        let s = t.finish(250).unwrap();
        assert_eq!(s.samples, 250);
        assert!(list_chunks(dir.path(), "me").unwrap().is_empty());
        let (_, joined) = read_samples(&dir.path().join("me.wav")).unwrap();
        assert_eq!(joined, data);
    }

    #[test]
    fn late_start_is_padded() {
        let dir = tempfile::tempdir().unwrap();
        let t0 = Instant::now() - Duration::from_millis(1500);
        let mut t = TrackWriter::new(dir.path(), "others", 16_000, 30, t0).unwrap();
        t.pad_to_now("start").unwrap();
        // 1.5 s minus the 50 ms allowance, a little more because time passes.
        assert!(t.samples() >= 16_000 * 145 / 100, "{}", t.samples());
        assert!(t.samples() < 16_000 * 16 / 10);
        let s = t.finish(0).unwrap();
        assert_eq!(s.gaps.len(), 1);
        assert_eq!(s.gaps[0].reason, "start");
        assert_eq!(s.active_ratio, 0.0);
    }

    #[test]
    fn live_write_after_pause_is_aligned() {
        let dir = tempfile::tempdir().unwrap();
        let t0 = Instant::now() - Duration::from_secs(2);
        let mut t = TrackWriter::new(dir.path(), "others", 1000, 30, t0).unwrap();
        t.write_live(&[100; 100], "pause").unwrap();
        // 2 s of clock: ~1.85 s silence, then the 100 samples end near "now".
        assert!(t.samples() >= 1940 && t.samples() <= 2010, "{}", t.samples());
        // A source that keeps up gets no extra silence.
        let before = t.samples();
        t.write_live(&[100; 10], "pause").unwrap();
        assert_eq!(t.samples(), before + 10);
        let s = t.finish(0).unwrap();
        assert_eq!(s.gaps.len(), 1);
    }

    #[test]
    fn finish_pads_to_common_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = TrackWriter::new(dir.path(), "me", 1000, 30, Instant::now()).unwrap();
        t.write(&[1000; 500]).unwrap();
        let s = t.finish(2000).unwrap();
        assert_eq!(s.samples, 2000);
        assert_eq!(s.gaps.len(), 1);
        assert!((s.active_ratio - 0.25).abs() < 0.01, "{}", s.active_ratio);
    }

    #[test]
    fn crash_recovery_joins_unfinished_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let mut t = TrackWriter::new(dir.path(), "me", 100, 1, Instant::now()).unwrap();
        t.write(&[5; 150]).unwrap();
        t.flush().unwrap();
        drop(t); // simulated crash: second chunk not finished, no join
        assert!(!dir.path().join("me.wav").exists());
        join_chunks(dir.path(), "me", 100).unwrap();
        let (_, s) = read_samples(&dir.path().join("me.wav")).unwrap();
        assert_eq!(s.len(), 150);
    }
}
