//! Steps 1-4 and 6-7: VAD, ASR, diarization, merge, `transcript.json`.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use lm_asr::{SherpaTranscriber, Transcriber};
use lm_capture::{ME, OTHERS, SessionInfo};
use lm_core::Settings;
use lm_core::transcript::{self, TranscriptFile};
use lm_diarize::{Diarizer, SpeakrsDiarizer};

use crate::{Progress, Step};

pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const TRANSCRIPT_TXT: &str = "transcript.txt";

pub fn load_transcript(dir: &Path) -> Result<TranscriptFile> {
    let p = dir.join(TRANSCRIPT_JSON);
    let t = std::fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?;
    Ok(serde_json::from_str(&t)?)
}

pub fn run(settings: &Settings, dir: &Path, progress: Progress) -> Result<TranscriptFile> {
    let temp_wavs = crate::audio::ensure_wavs(dir)?;
    let result = run_inner(settings, dir, progress);
    for p in temp_wavs {
        let _ = std::fs::remove_file(p);
    }
    result
}

fn run_inner(settings: &Settings, dir: &Path, progress: Progress) -> Result<TranscriptFile> {
    if lm_capture::recover_session(dir)? {
        tracing::info!(dir = %dir.display(), "the recording was not closed; repaired");
    }
    let info = SessionInfo::load(dir).ok();
    let lm_id = info
        .as_ref()
        .map(|i| i.lm_id.clone())
        .unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let others = load(&dir.join(format!("{OTHERS}.wav")))?;
    let me = load(&dir.join(format!("{ME}.wav")))?;
    let duration_ms = others.len().max(me.len()) as u64 * 1000 / u64::from(lm_asr::SAMPLE_RATE);
    tracing::info!(minutes = duration_ms as f64 / 60_000.0, "audio loaded");

    progress(Step::Transcribe, 0);
    let threads = settings.processing_speed.asr_threads();
    let t = Instant::now();
    let mut asr = SherpaTranscriber::new(&settings.models_dir, settings.asr_model, &settings.language, threads)?;
    let others_asr = if is_silent(&others) { Vec::new() } else { asr.transcribe(&others)? };
    progress(Step::Transcribe, 50);
    let me_asr = if is_silent(&me) { Vec::new() } else { asr.transcribe(&me)? };
    drop(asr);
    tracing::info!(secs = t.elapsed().as_secs_f64(), others = others_asr.len(), me = me_asr.len(), "transcribed");

    progress(Step::Diarize, 0);
    let t = Instant::now();
    let diar = if others_asr.is_empty() {
        lm_core::types::Diarization::default()
    } else {
        SpeakrsDiarizer::new(&settings.models_dir)?.diarize(&others)?
    };
    tracing::info!(secs = t.elapsed().as_secs_f64(), speakers = diar.speakers.len(), "diarized");

    let others_utts = transcript::assign_speakers(&others_asr, &diar.segments);
    let (me_utts, echo) = transcript::remove_echo(transcript::me_utterances(&me_asr), &others_utts);
    if !echo.is_empty() {
        tracing::info!(removed = echo.len(), "echo filter");
    }
    let file = TranscriptFile {
        version: 1,
        lm_id,
        asr_model: serde_json::to_value(settings.asr_model)?.as_str().unwrap_or_default().to_string(),
        created_at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        duration_ms,
        speakers: diar.speakers,
        utterances: transcript::merge(others_utts, me_utts),
        echo_removed: echo,
    };
    let text = transcript::render_text(&file.utterances, &settings.my_name);
    lm_core::fsutil::atomic_write(&dir.join(TRANSCRIPT_JSON), serde_json::to_string_pretty(&file)?.as_bytes())?;
    lm_core::fsutil::atomic_write(&dir.join(TRANSCRIPT_TXT), text.as_bytes())?;
    Ok(file)
}

fn load(path: &Path) -> Result<Vec<f32>> {
    let (rate, samples) = lm_capture::wav::read_samples(path).with_context(|| format!("cannot read {}", path.display()))?;
    if rate != lm_asr::SAMPLE_RATE {
        anyhow::bail!("{}: sample rate {rate}, expected {}", path.display(), lm_asr::SAMPLE_RATE);
    }
    Ok(samples.iter().map(|s| f32::from(*s) / 32768.0).collect())
}

fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|s| s.abs() < 1e-4)
}
