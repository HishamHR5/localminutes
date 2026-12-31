//! Speech to text (section 8, step 2) with sherpa-onnx.
//!
//! A Silero VAD cuts the track into speech regions (at most 20 s). The ASR
//! model transcribes each region. Token times give word times.

use std::path::{Path, PathBuf};

use anyhow::Context;
use lm_core::Result;
use lm_core::models::{ModelSpec, RemoteFile, hugging_face, missing_error};
use lm_core::settings::AsrModel;
pub use lm_core::types::{AsrSegment, Word};
use sherpa_onnx::{
    OfflineMoonshineModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineSenseVoiceModelConfig,
    OfflineTransducerModelConfig, OfflineWhisperModelConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

pub const SAMPLE_RATE: u32 = 16_000;

pub trait Transcriber: Send {
    /// `samples`: 16 kHz mono, -1.0..1.0. Times in the result are from the start of `samples`.
    fn transcribe(&mut self, samples: &[f32]) -> Result<Vec<AsrSegment>>;
}

const RELEASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models";
const PARAKEET_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
const VAD_FILE: &str = "silero_vad.onnx";

/// The Silero VAD model.
pub fn vad_spec() -> ModelSpec {
    ModelSpec {
        name: "Silero VAD",
        files: vec![RemoteFile {
            url: format!("{RELEASE}/{VAD_FILE}"),
            sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6".into(),
            size: 643_854,
            dest: VAD_FILE.into(),
            unpack: false,
        }],
        installed: vec![VAD_FILE.into()],
        root: VAD_FILE.into(),
    }
}

/// Text about a speech model, for the Models page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsrInfo {
    pub name: &'static str,
    pub languages: &'static str,
    pub note: &'static str,
    pub recommended: bool,
}

pub fn asr_info(model: AsrModel) -> AsrInfo {
    match model {
        AsrModel::ParakeetTdtV3 => AsrInfo {
            name: "Parakeet TDT v3",
            languages: "English and 24 other European languages",
            note: "Fast and exact. The best choice for most meetings.",
            recommended: true,
        },
        AsrModel::ParakeetTdtV2 => AsrInfo {
            name: "Parakeet TDT v2",
            languages: "English only",
            note: "Fast and exact for English meetings.",
            recommended: false,
        },
        AsrModel::WhisperLargeV3Turbo => AsrInfo {
            name: "Whisper large-v3 turbo",
            languages: "99 languages",
            note: "For languages that the other models do not know. Slower.",
            recommended: false,
        },
        AsrModel::SenseVoice => AsrInfo {
            name: "SenseVoice",
            languages: "Chinese, English, Japanese, Korean, Cantonese",
            note: "The smallest model, and fast. For Asian languages. For English, Parakeet is better.",
            recommended: false,
        },
        AsrModel::MoonshineBaseEn => AsrInfo {
            name: "Moonshine base",
            languages: "English only",
            note: "Small and fast. Less exact than Parakeet.",
            recommended: false,
        },
    }
}

/// The ASR model files. All files have a fixed version and a SHA-256.
pub fn asr_spec(model: AsrModel) -> ModelSpec {
    let name = asr_info(model).name;
    let hf = |repo: &str, revision: &str, folder: &str, files: &[(&str, &str, u64)]| {
        let (files, installed) = hugging_face(repo, revision, folder, files);
        ModelSpec { name, files, installed, root: folder.into() }
    };
    match model {
        AsrModel::ParakeetTdtV3 => ModelSpec {
            name,
            files: vec![RemoteFile {
                url: format!("{RELEASE}/{PARAKEET_DIR}.tar.bz2"),
                sha256: PARAKEET_SHA256.into(),
                size: PARAKEET_SIZE,
                dest: format!("{PARAKEET_DIR}.tar.bz2"),
                unpack: true,
            }],
            installed: ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"]
                .iter()
                .map(|f| format!("{PARAKEET_DIR}/{f}"))
                .collect(),
            root: PARAKEET_DIR.into(),
        },
        // SHA-256 values: Hugging Face LFS data for the .onnx files; tokens
        // files hashed after a download at the same revision (2026-12-20).
        AsrModel::ParakeetTdtV2 => hf(
            "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
            "84b478d541cdbf0c296a7ab5f1e20a6f8f998114",
            PARAKEET_V2_DIR,
            &[
                ("encoder.int8.onnx", "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b", 652_282_309),
                ("decoder.int8.onnx", "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41", 7_257_753),
                ("joiner.int8.onnx", "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428", 1_739_080),
                ("tokens.txt", "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d", 9_384),
            ],
        ),
        AsrModel::WhisperLargeV3Turbo => hf(
            "csukuangfj/sherpa-onnx-whisper-turbo",
            "2ca6ff69fc878651b770880507669577ac41c2ff",
            WHISPER_DIR,
            &[
                ("turbo-encoder.int8.onnx", "b02dcdf54f348741e93fe732b67d933c8dcb6735655f710640143081db38878b", 674_716_297),
                ("turbo-decoder.int8.onnx", "20accd02388482eb3a46bd615631adfdc85e1eb2c7db9ea3f02a40ffe6b81547", 361_080_764),
                ("turbo-tokens.txt", "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126", 816_730),
            ],
        ),
        AsrModel::SenseVoice => hf(
            "csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17",
            "2365baeacb507f821a0c8120fcee3d484dba7a07",
            SENSE_VOICE_DIR,
            &[
                ("model.int8.onnx", "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51", 239_233_841),
                ("tokens.txt", "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc", 315_894),
            ],
        ),
        AsrModel::MoonshineBaseEn => hf(
            "csukuangfj/sherpa-onnx-moonshine-base-en-int8",
            "052b0798ad1bf046a140fdd4efcd9426530fa3f5",
            MOONSHINE_DIR,
            &[
                ("preprocess.onnx", "ffa630d395c5ccf76f5d4954be5b882df76aaf6491519ec01fd82ea7a3819fb2", 14_077_290),
                ("encode.int8.onnx", "7e38770f776f2e5583a53b052936005df2ba5c833d7e09c2a5fd796b94bf73e2", 50_311_494),
                ("uncached_decode.int8.onnx", "c01f4b35093bcac20d352d23a75a539e772964579f9d024a90e5e6f09cae9987", 122_120_451),
                ("cached_decode.int8.onnx", "2db74e51cedf64a8b1be3c8192e0bb5e4923af0e90bd9e87f8e8771873f8ea03", 99_983_837),
                ("tokens.txt", "1165c2aeb9f72f457a83be2d459a09054f27490acd9b41bd43794dfd25e296ea", 436_688),
            ],
        ),
    }
}

// From the GitHub release asset digest (asset updated 2026-12-14).
const PARAKEET_SHA256: &str = "a2bc508667e1016024d4a335627c1f3d866a0b9e70a2279fed299b18e756e3d1";
const PARAKEET_SIZE: u64 = 488_251_891;
const PARAKEET_V2_DIR: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";
const WHISPER_DIR: &str = "sherpa-onnx-whisper-turbo";
// Not the newer 2025-09-09 file: that is a Cantonese fine-tune. It writes English
// without punctuation and with many wrong words (tested 2026-12-22).
const SENSE_VOICE_DIR: &str = "sherpa-onnx-sense-voice-int8-2024-07-17";
const MOONSHINE_DIR: &str = "sherpa-onnx-moonshine-base-en-int8";

/// The language setting for models that take one: `None` = automatic.
fn language_for(model: AsrModel, language: &str) -> Option<String> {
    let code = language.trim().to_ascii_lowercase();
    match model {
        AsrModel::WhisperLargeV3Turbo if code != "auto" && !code.is_empty() => Some(code),
        AsrModel::SenseVoice if ["zh", "en", "ja", "ko", "yue"].contains(&code.as_str()) => Some(code),
        AsrModel::SenseVoice => Some("auto".into()),
        _ => None,
    }
}

/// sherpa-onnx transcriber with VAD.
pub struct SherpaTranscriber {
    recognizer: OfflineRecognizer,
    vad_model: PathBuf,
}

impl SherpaTranscriber {
    /// `language`: the `language` setting (`auto` or a code such as `de`).
    pub fn new(models_dir: &Path, model: AsrModel, language: &str, threads: i32) -> Result<Self> {
        for spec in [vad_spec(), asr_spec(model)] {
            if !spec.is_installed(models_dir) {
                return Err(missing_error(&spec, models_dir));
            }
        }
        let mut config = OfflineRecognizerConfig::default();
        let path = |dir: &str, f: &str| Some(models_dir.join(dir).join(f).to_string_lossy().into_owned());
        match model {
            AsrModel::ParakeetTdtV3 | AsrModel::ParakeetTdtV2 => {
                let dir = if model == AsrModel::ParakeetTdtV3 { PARAKEET_DIR } else { PARAKEET_V2_DIR };
                config.model_config.transducer = OfflineTransducerModelConfig {
                    encoder: path(dir, "encoder.int8.onnx"),
                    decoder: path(dir, "decoder.int8.onnx"),
                    joiner: path(dir, "joiner.int8.onnx"),
                };
                config.model_config.tokens = path(dir, "tokens.txt");
                config.model_config.model_type = Some("nemo_transducer".into());
            }
            AsrModel::WhisperLargeV3Turbo => {
                config.model_config.whisper = OfflineWhisperModelConfig {
                    encoder: path(WHISPER_DIR, "turbo-encoder.int8.onnx"),
                    decoder: path(WHISPER_DIR, "turbo-decoder.int8.onnx"),
                    language: language_for(model, language),
                    task: Some("transcribe".into()),
                    ..Default::default()
                };
                config.model_config.tokens = path(WHISPER_DIR, "turbo-tokens.txt");
            }
            AsrModel::SenseVoice => {
                config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
                    model: path(SENSE_VOICE_DIR, "model.int8.onnx"),
                    language: language_for(model, language),
                    use_itn: true,
                };
                config.model_config.tokens = path(SENSE_VOICE_DIR, "tokens.txt");
            }
            AsrModel::MoonshineBaseEn => {
                config.model_config.moonshine = OfflineMoonshineModelConfig {
                    preprocessor: path(MOONSHINE_DIR, "preprocess.onnx"),
                    encoder: path(MOONSHINE_DIR, "encode.int8.onnx"),
                    uncached_decoder: path(MOONSHINE_DIR, "uncached_decode.int8.onnx"),
                    cached_decoder: path(MOONSHINE_DIR, "cached_decode.int8.onnx"),
                    ..Default::default()
                };
                config.model_config.tokens = path(MOONSHINE_DIR, "tokens.txt");
            }
        }
        config.model_config.num_threads = threads;
        config.model_config.provider = Some("cpu".into());
        config.decoding_method = Some("greedy_search".into());
        let recognizer = OfflineRecognizer::create(&config).context("cannot load the ASR model")?;
        Ok(Self { recognizer, vad_model: models_dir.join(VAD_FILE) })
    }

    fn new_vad(&self) -> Result<VoiceActivityDetector> {
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(self.vad_model.to_string_lossy().into_owned()),
                threshold: 0.5,
                min_silence_duration: 0.5,
                min_speech_duration: 0.25,
                window_size: VAD_WINDOW as i32,
                max_speech_duration: 20.0,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        };
        VoiceActivityDetector::create(&config, 60.0).context("cannot load the VAD model")
    }

    fn decode(&self, start_sample: i64, samples: &[f32]) -> Option<AsrSegment> {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.recognizer.decode(&stream);
        let result = stream.get_result()?;
        let text = result.text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        let start_ms = samples_to_ms(start_sample.max(0) as u64);
        let end_ms = start_ms + samples_to_ms(samples.len() as u64);
        let words = match &result.timestamps {
            Some(ts) if ts.len() == result.tokens.len() => {
                words_from_tokens(&result.tokens, ts, result.durations.as_deref(), start_ms, end_ms)
            }
            _ => Vec::new(),
        };
        Some(AsrSegment { start_ms, end_ms, text, words })
    }
}

const VAD_WINDOW: usize = 512;

impl Transcriber for SherpaTranscriber {
    fn transcribe(&mut self, samples: &[f32]) -> Result<Vec<AsrSegment>> {
        let vad = self.new_vad()?;
        let mut out = Vec::new();
        let drain = |vad: &VoiceActivityDetector, out: &mut Vec<AsrSegment>| {
            while !vad.is_empty() {
                if let Some(seg) = vad.front()
                    && let Some(s) = self.decode(seg.start(), seg.samples())
                {
                    out.push(s);
                }
                vad.pop();
            }
        };
        for chunk in samples.chunks(VAD_WINDOW) {
            if chunk.len() == VAD_WINDOW {
                vad.accept_waveform(chunk);
            } else {
                let mut last = chunk.to_vec();
                last.resize(VAD_WINDOW, 0.0);
                vad.accept_waveform(&last);
            }
            drain(&vad, &mut out);
        }
        vad.flush();
        drain(&vad, &mut out);
        tracing::debug!(segments = out.len(), "transcribed");
        Ok(out)
    }
}

fn samples_to_ms(n: u64) -> u64 {
    n * 1000 / u64::from(SAMPLE_RATE)
}

/// Joins BPE tokens into words. A token that starts with a space (or `▁`)
/// starts a new word. `timestamps` are seconds from the segment start.
pub fn words_from_tokens(
    tokens: &[String],
    timestamps: &[f32],
    durations: Option<&[f32]>,
    seg_start_ms: u64,
    seg_end_ms: u64,
) -> Vec<Word> {
    let at = |t: f32| seg_start_ms + (t.max(0.0) * 1000.0).round() as u64;
    let mut words: Vec<Word> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        let starts_word = tok.starts_with(' ') || tok.starts_with('\u{2581}');
        let piece = tok.trim_start_matches([' ', '\u{2581}']);
        let start = at(timestamps[i]);
        let end = match durations.and_then(|d| d.get(i)) {
            Some(d) if *d > 0.0 => at(timestamps[i] + d),
            _ => timestamps.get(i + 1).map_or(seg_end_ms, |t| at(*t)),
        };
        match words.last_mut() {
            Some(w) if !starts_word => {
                w.text.push_str(piece);
                w.end_ms = end.max(w.end_ms);
            }
            _ if piece.is_empty() => {}
            _ => words.push(Word { start_ms: start, end_ms: end.max(start), text: piece.to_string() }),
        }
    }
    for w in &mut words {
        w.end_ms = w.end_ms.min(seg_end_ms);
        w.start_ms = w.start_ms.min(w.end_ms);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_become_words() {
        let toks: Vec<String> = [" Hel", "lo", " world", "."].iter().map(|s| s.to_string()).collect();
        let ts = [0.0, 0.2, 0.5, 0.9];
        let w = words_from_tokens(&toks, &ts, None, 1000, 2200);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].text.as_str(), w[0].start_ms, w[0].end_ms), ("Hello", 1000, 1500));
        assert_eq!((w[1].text.as_str(), w[1].start_ms, w[1].end_ms), ("world.", 1500, 2200));
    }

    #[test]
    fn first_token_without_space_starts_a_word() {
        let toks: Vec<String> = ["Yes", ","].iter().map(|s| s.to_string()).collect();
        let w = words_from_tokens(&toks, &[0.1, 0.3], Some(&[0.2, 0.05]), 0, 1000);
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].text.as_str(), w[0].start_ms, w[0].end_ms), ("Yes,", 100, 350));
    }
}
