//! Speaker diarization (section 8, step 3) with speakrs (CoreML backend).
//!
//! The `online` feature of speakrs is off, so this crate contains no download
//! code. `localminutes download-models` puts the files in `models/speakrs/`.

mod manifest;

use std::path::Path;

use anyhow::Context;
use lm_core::Result;
use lm_core::models::{ModelSpec, RemoteFile, missing_error};
pub use lm_core::types::{DiarSegment, Diarization, LocalSpeaker};
use speakrs::{ExecutionMode, OwnedDiarizationPipeline};

pub const MODELS_SUBDIR: &str = "speakrs";
const MODE: ExecutionMode = ExecutionMode::CoreMl;

pub trait Diarizer: Send {
    /// `samples`: 16 kHz mono. Returns speaker turns and one embedding per speaker.
    fn diarize(&mut self, samples: &[f32]) -> Result<Diarization>;
}

/// The speakrs model files for CoreML, from a fixed Hugging Face commit.
pub fn spec() -> ModelSpec {
    let files: Vec<RemoteFile> = manifest::FILES
        .iter()
        .map(|(path, sha256, size)| RemoteFile {
            url: format!("https://huggingface.co/{}/resolve/{}/{path}", manifest::REPO, manifest::REVISION),
            sha256: (*sha256).into(),
            size: *size,
            dest: format!("{MODELS_SUBDIR}/{path}"),
            unpack: false,
        })
        .collect();
    let installed = files.iter().map(|f| f.dest.clone()).collect();
    ModelSpec { name: "speakrs diarization (CoreML)", files, installed, root: MODELS_SUBDIR.into() }
}

pub struct SpeakrsDiarizer {
    pipeline: OwnedDiarizationPipeline,
}

impl SpeakrsDiarizer {
    pub fn new(models_dir: &Path) -> Result<Self> {
        let spec = spec();
        if !spec.is_installed(models_dir) {
            return Err(missing_error(&spec, models_dir));
        }
        let pipeline = OwnedDiarizationPipeline::from_dir(models_dir.join(MODELS_SUBDIR), MODE)
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("cannot load the diarization models")?;
        Ok(Self { pipeline })
    }
}

impl Diarizer for SpeakrsDiarizer {
    fn diarize(&mut self, samples: &[f32]) -> Result<Diarization> {
        let result = self.pipeline.run(samples).map_err(|e| anyhow::anyhow!("{e}")).context("diarization failed")?;
        let mut labels: Vec<String> = Vec::new();
        let mut id = |label: &str| -> u32 {
            match labels.iter().position(|l| l == label) {
                Some(i) => i as u32,
                None => {
                    labels.push(label.to_string());
                    (labels.len() - 1) as u32
                }
            }
        };
        // Exclusive segments: at most one speaker at a time, which is what a
        // transcript needs.
        let segments = result
            .exclusive_segments
            .iter()
            .map(|s| DiarSegment { start_ms: secs_to_ms(s.start), end_ms: secs_to_ms(s.end), local_speaker: id(&s.speaker) })
            .collect();
        let speakers = result
            .speaker_centroids()
            .into_iter()
            .map(|c| LocalSpeaker {
                local_speaker: id(&c.label),
                embedding: c.embedding,
                speech_ms: secs_to_ms(c.speech_seconds),
            })
            .collect();
        Ok(Diarization { segments, speakers })
    }
}

fn secs_to_ms(s: f64) -> u64 {
    (s.max(0.0) * 1000.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_matches_speakrs() {
        let mut want = speakrs::models::required_model_files(MODE);
        let mut have: Vec<String> = manifest::FILES.iter().map(|f| f.0.to_string()).collect();
        want.sort();
        have.sort();
        assert_eq!(have, want, "regenerate src/manifest.rs for this speakrs version");
    }
}
