//! A second file of your track for the player: `me.play.m4a`.
//!
//! A meeting app levels the voices of the other people. Nothing levels the
//! microphone, so your voice can be 25 dB weaker. This file has the same times
//! as `me`, but your lines are as loud as the other voices. The sound between
//! your lines stays as it is, so the noise of the room does not get louder.
//! The recording (`me.wav` or `me.m4a`) never changes: a re-process reads it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use lm_capture::ME;
use lm_capture::wav::{WavWriter, read_samples};
use lm_core::transcript::SpeakerRef;

use crate::audio::{decode, encode, track_file};
use crate::transcribe::{TRANSCRIPT_JSON, load_transcript};

const FILE: &str = "me.play.m4a";
/// Speech level after the change (dBFS). The voices from Teams have about this level.
const TARGET_DB: f32 = -18.0;
/// More gain than this makes mostly noise.
const MAX_GAIN_DB: f32 = 30.0;
/// One line gets at most this much more than the usual gain of the recording.
const LINE_RANGE_DB: f32 = 6.0;
/// The highest sample value after the change (-2 dBFS), so that a knock on the desk is not painful.
const CEILING: f32 = 0.794;
/// The gain starts before a line and stops after it.
const BEFORE_MS: u64 = 250;
const AFTER_MS: u64 = 350;
/// Gain steps.
const FRAME_MS: u64 = 20;
/// Limiter steps.
const LIMIT_MS: u64 = 5;

/// One file at a time: two requests for the same meeting do not write together.
static ONE: Mutex<()> = Mutex::new(());

/// The file of your track for the player. Makes it when it is missing or old.
/// Gives the recording itself when you did not speak, and `None` without a track.
pub fn voice_file(dir: &Path) -> Result<Option<PathBuf>> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(source) = track_file(dir, ME) else { return Ok(None) };
    let out = dir.join(FILE);
    if is_newer(&out, &[&source, &dir.join(TRANSCRIPT_JSON)]) {
        return Ok(Some(out));
    }
    let Ok(transcript) = load_transcript(dir) else { return Ok(Some(source)) };
    let lines: Vec<(u64, u64)> =
        transcript.utterances.iter().filter(|u| u.speaker == SpeakerRef::Me).map(|u| (u.start_ms, u.end_ms)).collect();
    if lines.is_empty() {
        return Ok(Some(source));
    }
    // The names start with `me`, so that the audio retention also deletes a rest after a crash.
    let (wav, m4a) = (dir.join("me.play.tmp.wav"), dir.join("me.play.tmp.m4a"));
    let made = (|| {
        decode(&source, &wav)?;
        let (rate, samples) = read_samples(&wav)?;
        let mut w = WavWriter::create(&wav, rate)?;
        w.write(&level(&samples, rate, &lines))?;
        w.finish()?;
        encode(&wav, &m4a)?;
        std::fs::rename(&m4a, &out).context("cannot save the playback file")
    })();
    let _ = std::fs::remove_file(&wav);
    let _ = std::fs::remove_file(&m4a);
    made.map(|()| Some(out))
}

fn is_newer(file: &Path, sources: &[&Path]) -> bool {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    time(file).is_some_and(|t| sources.iter().all(|s| time(s).is_none_or(|s| s <= t)))
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-6).log10()
}

/// The speech level of a line (dBFS): the loud frames, without the pauses.
fn speech_db(line: &[i16], frame: usize) -> Option<f32> {
    let mut rms: Vec<f32> = line
        .chunks_exact(frame)
        .map(|c| (c.iter().map(|&s| (f32::from(s) / 32768.0).powi(2)).sum::<f32>() / frame as f32).sqrt())
        .collect();
    rms.sort_by(f32::total_cmp);
    rms.get(rms.len() * 9 / 10).map(|&r| db(r))
}

/// Makes the `lines` (start and end in ms) as loud as [`TARGET_DB`].
fn level(samples: &[i16], rate: u32, lines: &[(u64, u64)]) -> Vec<i16> {
    let at = |ms: u64| ((ms * u64::from(rate) / 1000) as usize).min(samples.len());
    let frame = at_least_one(u64::from(rate) * FRAME_MS / 1000);
    let gains: Vec<(u64, u64, f32)> =
        lines.iter().filter_map(|&(s, e)| Some((s, e, TARGET_DB - speech_db(samples.get(at(s)..at(e))?, frame)?))).collect();
    let mut sorted: Vec<f32> = gains.iter().map(|g| g.2).collect();
    sorted.sort_by(f32::total_cmp);
    let Some(&usual) = sorted.get(sorted.len() / 2) else { return samples.to_vec() };

    // The gain of each frame in dB, with soft edges of about 100 ms.
    let mut env = vec![0.0f32; samples.len() / frame + 2];
    for (s, e, g) in gains {
        let g = g.min(usual + LINE_RANGE_DB).clamp(0.0, MAX_GAIN_DB);
        let last = env.len() - 1;
        for v in &mut env[at(s.saturating_sub(BEFORE_MS)) / frame..=(at(e + AFTER_MS) / frame).min(last)] {
            *v = v.max(g);
        }
    }
    let env: Vec<f32> = (0..env.len())
        .map(|i| {
            let w = &env[i.saturating_sub(2)..(i + 3).min(env.len())];
            10f32.powf(w.iter().sum::<f32>() / w.len() as f32 / 20.0)
        })
        .collect();
    let mut out: Vec<f32> = samples.iter().enumerate().map(|(i, &s)| f32::from(s) / 32768.0 * between(&env, i, frame)).collect();
    limit(&mut out, at_least_one(u64::from(rate) * LIMIT_MS / 1000));
    out.iter().map(|&s| (s * 32768.0).round() as i16).collect()
}

fn at_least_one(n: u64) -> usize {
    n.max(1) as usize
}

/// The value at sample `i`, on a straight line between the centers of two frames.
fn between(v: &[f32], i: usize, frame: usize) -> f32 {
    let x = (i as f32 + 0.5) / frame as f32 - 0.5;
    let k = x.max(0.0) as usize;
    let (a, b) = (v[k.min(v.len() - 1)], v[(k + 1).min(v.len() - 1)]);
    a + (b - a) * (x - k as f32).clamp(0.0, 1.0)
}

/// Turns loud peaks down to [`CEILING`]. It starts one step before the peak and goes back slowly.
fn limit(samples: &mut [f32], step: usize) {
    /// Back to the full level in about 100 ms.
    const RELEASE: f32 = 0.05;
    let need: Vec<f32> =
        samples.chunks(step).map(|c| (CEILING / c.iter().fold(0.0f32, |m, s| m.max(s.abs())).max(1e-6)).min(1.0)).collect();
    if need.iter().all(|&n| n >= 1.0) {
        return;
    }
    let mut last = 1.0f32;
    let turn: Vec<f32> = (0..need.len())
        .map(|i| {
            let around = need[i.saturating_sub(1)..(i + 2).min(need.len())].iter().fold(1.0f32, |m, &n| m.min(n));
            last = around.min(last + RELEASE);
            last
        })
        .collect();
    for (i, s) in samples.iter_mut().enumerate() {
        *s *= between(&turn, i, step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 16_000;

    /// A tone with the level `db` for `ms`.
    fn tone(db: f32, ms: usize) -> Vec<i16> {
        let a = 10f32.powf(db / 20.0) * std::f32::consts::SQRT_2 * 32768.0;
        (0..ms * 16).map(|i| (a * (i as f32 * 0.35).sin()) as i16).collect()
    }

    fn loud(s: &[i16], from_ms: usize, to_ms: usize) -> f32 {
        speech_db(&s[from_ms * 16..to_ms * 16], 320).unwrap()
    }

    #[test]
    fn a_weak_line_gets_louder_and_the_noise_does_not() {
        let s = [tone(-60.0, 2000), tone(-41.0, 2000), tone(-60.0, 2000)].concat();
        let out = level(&s, RATE, &[(2000, 4000)]);
        assert_eq!(out.len(), s.len(), "the times stay");
        assert!((loud(&out, 2200, 3800) + 18.0).abs() < 1.0, "{}", loud(&out, 2200, 3800));
        assert!((loud(&out, 0, 1500) + 60.0).abs() < 1.0 && (loud(&out, 4600, 6000) + 60.0).abs() < 1.0);
    }

    #[test]
    fn a_good_level_stays() {
        let s = tone(-15.0, 3000);
        assert_eq!(level(&s, RATE, &[(0, 3000)]), s);
        assert_eq!(level(&s, RATE, &[]), s);
        // Lines at the end or after the end of the audio.
        assert_eq!(level(&s, RATE, &[(2999, 3000), (9000, 9500)]).len(), s.len());
        assert!(level(&[], RATE, &[(0, 1000)]).is_empty());
    }

    #[test]
    fn a_knock_stays_below_the_ceiling() {
        let mut s = tone(-41.0, 3000);
        s[24_000..24_030].fill(20_000);
        let out = level(&s, RATE, &[(0, 3000)]);
        assert!(out.iter().all(|&v| f32::from(v).abs() / 32768.0 <= CEILING + 0.001));
        assert!((loud(&out, 2000, 2900) + 18.0).abs() < 1.0, "the voice is loud again after the knock");
    }

    #[test]
    fn a_loud_line_between_weak_lines_stays() {
        let s = [tone(-41.0, 2000), tone(-18.0, 2000), tone(-41.0, 2000)].concat();
        let out = level(&s, RATE, &[(0, 1500), (2500, 3500), (4500, 6000)]);
        assert!((loud(&out, 2700, 3300) + 18.0).abs() < 1.0, "{}", loud(&out, 2700, 3300));
        assert!((loud(&out, 200, 1300) + 18.0).abs() < 1.0);
    }

    #[test]
    fn a_very_weak_line_does_not_become_noise() {
        let s = [tone(-40.0, 3000), tone(-60.0, 1000)].concat();
        let out = level(&s, RATE, &[(0, 1000), (1000, 3000), (3200, 4000)]);
        assert!(loud(&out, 3300, 3900) < -31.0, "{}", loud(&out, 3300, 3900));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn makes_the_file_one_time_and_keeps_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert_eq!(voice_file(d).unwrap(), None);
        let mut w = WavWriter::create(&d.join("me.wav"), RATE).unwrap();
        w.write(&tone(-41.0, 2000)).unwrap();
        w.finish().unwrap();
        let recording = std::fs::read(d.join("me.wav")).unwrap();
        assert_eq!(voice_file(d).unwrap(), Some(d.join("me.wav")), "no transcript yet");

        let t = serde_json::json!({"version": 1, "lm_id": "x", "asr_model": "m", "created_at": "", "duration_ms": 2000,
            "speakers": [], "echo_removed": [],
            "utterances": [{"start_ms": 0, "end_ms": 2000, "speaker": {"kind": "me"}, "text": "Hello."}]});
        std::fs::write(d.join(TRANSCRIPT_JSON), t.to_string()).unwrap();
        let play = voice_file(d).unwrap().unwrap();
        assert_eq!(play, d.join(FILE));
        let made = std::fs::metadata(&play).unwrap().modified().unwrap();
        voice_file(d).unwrap();
        assert_eq!(std::fs::metadata(&play).unwrap().modified().unwrap(), made, "not made again");
        assert_eq!(std::fs::read(d.join("me.wav")).unwrap(), recording);
        assert_eq!(std::fs::read_dir(d).unwrap().count(), 3, "no temp files");

        let back = d.join("back.wav");
        decode(&play, &back).unwrap();
        let (_, s) = read_samples(&back).unwrap();
        assert!((loud(&s, 300, 1700) + 18.0).abs() < 1.5);
    }
}
