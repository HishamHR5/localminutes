//! Minimal 16-bit PCM mono WAV writer and reader.
//!
//! The reader takes the data size from the file length, not from the header.
//! A chunk that was not closed (crash, power loss) is still readable.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};

pub const HEADER_LEN: u64 = 44;

fn header(sample_rate: u32, data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    h[32..34].copy_from_slice(&2u16.to_le_bytes()); // block align
    h[34..36].copy_from_slice(&16u16.to_le_bytes()); // bits per sample
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// Writes a 16-bit mono WAV file. Call [`WavWriter::finish`] to write the sizes.
pub struct WavWriter {
    file: BufWriter<File>,
    sample_rate: u32,
    samples: u64,
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32) -> Result<Self> {
        let f = File::create(path).with_context(|| format!("cannot create {}", path.display()))?;
        let mut file = BufWriter::new(f);
        file.write_all(&header(sample_rate, 0))?;
        Ok(Self { file, sample_rate, samples: 0 })
    }

    pub fn write(&mut self, samples: &[i16]) -> Result<()> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.samples += samples.len() as u64;
        Ok(())
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Writes buffered data to the OS (not necessarily to the disk).
    pub fn flush(&mut self) -> Result<()> {
        self.file.flush()?;
        Ok(())
    }

    /// Writes the header sizes and syncs the file to disk.
    pub fn finish(mut self) -> Result<u64> {
        self.file.flush()?;
        let data_bytes = u32::try_from(self.samples * 2).context("WAV data is larger than 4 GiB")?;
        let mut f = self.file.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.sample_rate, data_bytes))?;
        f.sync_all()?;
        Ok(self.samples)
    }
}

/// Reads the sample rate and all samples of a 16-bit mono WAV file that this
/// module wrote. The data length comes from the file length.
pub fn read_samples(path: &Path) -> Result<(u32, Vec<i16>)> {
    let mut f = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut h = [0u8; 44];
    let len = f.metadata()?.len();
    if len < HEADER_LEN {
        return Ok((0, Vec::new()));
    }
    f.read_exact(&mut h)?;
    if &h[0..4] != b"RIFF" || &h[8..16] != b"WAVEfmt " || &h[36..40] != b"data" {
        // Not our own layout (for example a file from afconvert): walk the chunks.
        return read_riff(path);
    }
    if u16::from_le_bytes([h[22], h[23]]) != 1 || u16::from_le_bytes([h[34], h[35]]) != 16 {
        bail!("{} is not 16-bit mono", path.display());
    }
    let rate = u32::from_le_bytes([h[24], h[25], h[26], h[27]]);
    let data_len = ((len - HEADER_LEN) / 2 * 2) as usize; // drop a torn last byte
    let mut bytes = vec![0u8; data_len];
    f.read_exact(&mut bytes)?;
    let samples = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    Ok((rate, samples))
}

/// Reads a standard 16-bit mono PCM WAV file with any chunk layout.
fn read_riff(path: &Path) -> Result<(u32, Vec<i16>)> {
    let data = std::fs::read(path)?;
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        bail!("{} is not a WAV file", path.display());
    }
    let mut pos = 12;
    let mut rate = None;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        let body = &data[pos + 8..(pos + 8 + size).min(data.len())];
        if id == b"fmt " && body.len() >= 16 {
            let format = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            // 0xFFFE = WAVE_FORMAT_EXTENSIBLE; its sub-format GUID starts with the format code.
            let pcm = format == 1 || (format == 0xFFFE && body.len() >= 26 && body[24..26] == [1, 0]);
            if !pcm || channels != 1 || bits != 16 {
                bail!("{} is not 16-bit mono PCM", path.display());
            }
            rate = Some(u32::from_le_bytes([body[4], body[5], body[6], body[7]]));
        } else if id == b"data" {
            let rate = rate.with_context(|| format!("{}: data before fmt", path.display()))?;
            let samples = body.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            return Ok((rate, samples));
        }
        pos += 8 + size + (size & 1);
    }
    bail!("{} has no data chunk", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_with_extra_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.wav");
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        b.extend_from_slice(b"fmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0");
        b.extend_from_slice(b"FLLR\x03\0\0\0abc\0");
        b.extend_from_slice(b"data\x04\0\0\0\x01\0\xff\xff");
        std::fs::write(&p, b).unwrap();
        assert_eq!(read_samples(&p).unwrap(), (16_000, vec![1, -1]));
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 16_000).unwrap();
        w.write(&[1, -2, 3]).unwrap();
        w.write(&[i16::MAX, i16::MIN]).unwrap();
        assert_eq!(w.finish().unwrap(), 5);
        let (rate, s) = read_samples(&p).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(s, vec![1, -2, 3, i16::MAX, i16::MIN]);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 44 + 10);
    }

    #[test]
    fn unfinished_file_is_readable() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 16_000).unwrap();
        w.write(&[7; 100]).unwrap();
        w.flush().unwrap();
        drop(w); // no finish: header sizes stay 0, like after a crash
        let (_, s) = read_samples(&p).unwrap();
        assert_eq!(s.len(), 100);
    }
}
