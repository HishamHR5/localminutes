//! Audio capture (section 7).
//!
//! A recording session writes two tracks into one folder:
//! - `others.wav`: the meeting app's output audio (the other participants)
//! - `me.wav`: the local microphone
//!
//! Both tracks are 16 kHz mono and share one timeline. While recording, audio
//! goes to 30-second chunk files in `chunks/`. At stop, the chunks are joined.
//! `session.json` describes the session (times, gaps, levels).

pub mod mic;
pub mod resample;
pub mod track;
pub mod watch;
pub mod wav;

#[cfg(target_os = "macos")]
pub mod mac;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use anyhow::{Context, bail};
use lm_core::Result;
pub use lm_core::types::CapturedFiles;
use lm_core::types::{AppTarget, Browser, MeetingApp};
use serde::{Deserialize, Serialize};

use crate::mic::MicCapture;
use crate::track::{TrackSummary, TrackWriter, join_chunks, list_chunks};

/// Length of one WAV chunk on disk. A crash loses this much audio at most.
pub const CHUNK_SECONDS: u32 = 30;
/// Sample rate of the recorded tracks.
pub const SAMPLE_RATE: u32 = 16_000;
pub const OTHERS: &str = "others";
pub const ME: &str = "me";
pub const SESSION_FILE: &str = "session.json";

pub trait AppAudioCapture: Send {
    fn start(&mut self, pids: &[u32], out_dir: &Path) -> Result<()>;
    fn stop(&mut self) -> Result<CapturedFiles>;
}

/// Something that happened in a capture source. Not an error by itself.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureEvent {
    SourceStarted {
        track: &'static str,
        detail: String,
    },
    SourceStopped {
        track: &'static str,
        reason: String,
    },
    Warning {
        track: &'static str,
        message: String,
    },
    /// Recording cannot go on (for example, the disk is full). Stop the session.
    Fatal {
        message: String,
    },
}

pub type EventSink = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

/// Description of a session, written to `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub lm_id: String,
    pub app: MeetingApp,
    /// The browser that ran the meeting (Meet only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<Browser>,
    pub title: String,
    /// RFC 3339 local time.
    pub started_at: String,
    pub ended_at: Option<String>,
    pub sample_rate: u32,
    pub app_pids: Vec<u32>,
    #[serde(default)]
    pub tracks: Vec<TrackSummary>,
}

impl SessionInfo {
    pub fn load(dir: &Path) -> Result<Self> {
        let p = dir.join(SESSION_FILE);
        let text = std::fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        lm_core::fsutil::atomic_write(&dir.join(SESSION_FILE), text.as_bytes())
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The platform part that records the meeting app's audio.
enum AppSource {
    #[cfg(target_os = "macos")]
    Tapcap(mac::TapcapSource),
}

impl AppSource {
    fn stop(self) {
        match self {
            #[cfg(target_os = "macos")]
            AppSource::Tapcap(s) => s.stop(),
        }
    }
}

struct Running {
    dir: PathBuf,
    info: SessionInfo,
    others: Arc<Mutex<TrackWriter>>,
    me: Arc<Mutex<TrackWriter>>,
    app: Option<AppSource>,
    mic: Option<MicCapture>,
}

/// Records the meeting app's audio and the microphone into one session folder.
pub struct Recorder {
    events: EventSink,
    meta: SessionMeta,
    running: Option<Running>,
}

/// Values for `session.json` that the capture code does not know.
#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub lm_id: String,
    pub target: AppTarget,
    pub title: String,
}

impl Recorder {
    pub fn new(meta: SessionMeta, events: EventSink) -> Self {
        Self { events, meta, running: None }
    }

    /// Peak level of each track since the last call (0.0–1.0): `(others, me)`.
    pub fn take_levels(&self) -> Option<(f32, f32)> {
        let r = self.running.as_ref()?;
        Some((lock(&r.others).take_recent_peak(), lock(&r.me).take_recent_peak()))
    }

    /// Seconds recorded so far (track `others`).
    pub fn seconds(&self) -> Option<f64> {
        let r = self.running.as_ref()?;
        Some(lock(&r.others).samples() as f64 / f64::from(SAMPLE_RATE))
    }

    fn start_app_source(&self, pids: &[u32], track: Arc<Mutex<TrackWriter>>) -> Result<AppSource> {
        #[cfg(target_os = "macos")]
        {
            let tapcap = mac::find_tapcap()?;
            let resolver_bin = tapcap.clone();
            let target = self.meta.target;
            let resolver: mac::PidResolver = Box::new(move || mac::audio_state(&resolver_bin, target));
            Ok(AppSource::Tapcap(mac::TapcapSource::start(
                tapcap,
                target.display_name(),
                pids.to_vec(),
                resolver,
                track,
                self.events.clone(),
            )))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (pids, track);
            bail!("app audio capture is not implemented on this platform yet")
        }
    }
}

impl AppAudioCapture for Recorder {
    fn start(&mut self, pids: &[u32], out_dir: &Path) -> Result<()> {
        if self.running.is_some() {
            bail!("a recording is already running");
        }
        std::fs::create_dir_all(out_dir).with_context(|| format!("cannot create {}", out_dir.display()))?;
        let t0 = Instant::now();
        let info = SessionInfo {
            lm_id: self.meta.lm_id.clone(),
            app: self.meta.target.app(),
            browser: match self.meta.target {
                AppTarget::Meet { browser } => Some(browser),
                AppTarget::Teams | AppTarget::Zoom | AppTarget::WhatsApp => None,
            },
            title: self.meta.title.clone(),
            started_at: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            ended_at: None,
            sample_rate: SAMPLE_RATE,
            app_pids: pids.to_vec(),
            tracks: Vec::new(),
        };
        info.save(out_dir)?;
        let others = Arc::new(Mutex::new(TrackWriter::new(out_dir, OTHERS, SAMPLE_RATE, CHUNK_SECONDS, t0)?));
        let me = Arc::new(Mutex::new(TrackWriter::new(out_dir, ME, SAMPLE_RATE, CHUNK_SECONDS, t0)?));
        let app = self.start_app_source(pids, others.clone())?;
        let mic = MicCapture::start(me.clone(), SAMPLE_RATE, self.events.clone());
        self.running = Some(Running { dir: out_dir.to_path_buf(), info, others, me, app: Some(app), mic: Some(mic) });
        tracing::info!(dir = %out_dir.display(), pids = ?pids, "recording started");
        Ok(())
    }

    fn stop(&mut self) -> Result<CapturedFiles> {
        let mut r = self.running.take().context("no recording is running")?;
        if let Some(a) = r.app.take() {
            a.stop();
        }
        if let Some(m) = r.mic.take() {
            m.stop();
        }
        // Both tracks end at the same moment.
        let end = lock(&r.others).samples().max(lock(&r.me).samples());
        let others = take_writer(r.others)?.finish(end)?;
        let me = take_writer(r.me)?.finish(end)?;
        r.info.ended_at = Some(chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
        r.info.tracks = vec![others, me];
        r.info.save(&r.dir)?;
        tracing::info!(dir = %r.dir.display(), seconds = end / u64::from(SAMPLE_RATE), "recording stopped");
        Ok(CapturedFiles { others_wav: r.dir.join(format!("{OTHERS}.wav")), me_wav: r.dir.join(format!("{ME}.wav")) })
    }
}

fn take_writer(w: Arc<Mutex<TrackWriter>>) -> Result<TrackWriter> {
    let m = Arc::try_unwrap(w).map_err(|_| anyhow::anyhow!("a capture thread still holds the track"))?;
    Ok(m.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// Finishes a session that a crash left open: joins leftover chunks and sets
/// `ended_at`. Returns `false` when there was nothing to do.
pub fn recover_session(dir: &Path) -> Result<bool> {
    let mut changed = false;
    for name in [OTHERS, ME] {
        if !list_chunks(dir, name)?.is_empty() {
            join_chunks(dir, name, SAMPLE_RATE)?;
            changed = true;
        }
    }
    // Both tracks must exist and have the same length (one timeline).
    // A track with no data (for example, the meeting app played nothing) gets silence.
    let lengths: Vec<(&str, u64)> = [OTHERS, ME]
        .into_iter()
        .map(|n| {
            let p = dir.join(format!("{n}.wav"));
            let len = std::fs::metadata(&p).map(|m| m.len().saturating_sub(wav::HEADER_LEN) / 2).unwrap_or(0);
            (n, len)
        })
        .collect();
    let longest = lengths.iter().map(|(_, l)| *l).max().unwrap_or(0);
    if longest > 0 {
        for (name, len) in lengths {
            let p = dir.join(format!("{name}.wav"));
            if len < longest || !p.exists() {
                let mut samples = if p.exists() { wav::read_samples(&p)?.1 } else { Vec::new() };
                samples.resize(longest as usize, 0);
                let tmp = dir.join(format!(".{name}.wav.padding"));
                let mut w = wav::WavWriter::create(&tmp, SAMPLE_RATE)?;
                w.write(&samples)?;
                w.finish()?;
                std::fs::rename(&tmp, &p)?;
                changed = true;
            }
        }
    }
    if let Ok(mut info) = SessionInfo::load(dir)
        && info.ended_at.is_none()
    {
        info.ended_at = Some(chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
        info.save(dir)?;
        changed = true;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn recover_creates_missing_track_and_equal_lengths() {
        let dir = tempfile::tempdir().unwrap();
        let mut me = TrackWriter::new(dir.path(), ME, SAMPLE_RATE, CHUNK_SECONDS, Instant::now()).unwrap();
        me.write(&[3; 4000]).unwrap();
        me.flush().unwrap();
        drop(me); // crash: no join, no others data at all
        SessionInfo {
            lm_id: "x".into(),
            app: MeetingApp::Teams,
            browser: None,
            title: "t".into(),
            started_at: "2026-12-15T10:00:00+00:00".into(),
            ended_at: None,
            sample_rate: SAMPLE_RATE,
            app_pids: vec![],
            tracks: vec![],
        }
        .save(dir.path())
        .unwrap();

        assert!(recover_session(dir.path()).unwrap());
        let (_, me) = wav::read_samples(&dir.path().join("me.wav")).unwrap();
        let (_, others) = wav::read_samples(&dir.path().join("others.wav")).unwrap();
        assert_eq!(me.len(), 4000);
        assert_eq!(others.len(), 4000);
        assert!(others.iter().all(|s| *s == 0));
        assert!(SessionInfo::load(dir.path()).unwrap().ended_at.is_some());
        // A second run has nothing to do.
        assert!(!recover_session(dir.path()).unwrap());
    }
}
