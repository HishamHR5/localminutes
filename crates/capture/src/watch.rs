//! Is there sound on each track? The live check during a recording, and the
//! check of the finished recording (for the meeting note).

use std::time::Duration;

use lm_core::types::Browser;

use crate::{ME, OTHERS, SessionInfo};

/// A peak from this value is sound (about -50 dBFS). Digital silence is 0.
pub const SOUND_PEAK: f32 = 0.003_16;
/// Warn when the meeting app gave no sound at all for this long.
pub const NO_SOUND_AFTER: Duration = Duration::from_secs(60);
/// A finished track with less sound than this is an empty track.
const EMPTY_BELOW_MS: f32 = 1_000.0;
/// Shorter recordings get no warning.
const CHECK_FROM_MS: u64 = 30_000;

/// Follows the levels of a running recording.
#[derive(Debug, Clone, Default)]
pub struct SoundWatch {
    pub others_heard: bool,
    pub me_heard: bool,
    warned: bool,
}

impl SoundWatch {
    /// Takes the peaks since the last call. Returns `true` one time: when the
    /// meeting app gave no sound since the start of the recording.
    pub fn feed(&mut self, elapsed: Duration, others: f32, me: f32) -> bool {
        self.others_heard |= others >= SOUND_PEAK;
        self.me_heard |= me >= SOUND_PEAK;
        let warn = !self.others_heard && !self.warned && elapsed >= NO_SOUND_AFTER;
        self.warned |= warn;
        warn
    }

    /// The warning is active: it goes away when sound arrives.
    pub fn no_sound(&self) -> bool {
        self.warned && !self.others_heard
    }
}

fn app_name(info: &SessionInfo) -> &'static str {
    info.browser.map(Browser::display_name).unwrap_or(info.app.display_name())
}

/// The warning for a finished recording with an empty track, or `None`.
pub fn empty_track_warning(info: &SessionInfo) -> Option<String> {
    let empty = |name: &str| {
        info.tracks
            .iter()
            .find(|t| t.name == name)
            .is_some_and(|t| t.duration_ms >= CHECK_FROM_MS && t.active_ratio * (t.duration_ms as f32) < EMPTY_BELOW_MS)
    };
    match (empty(OTHERS), empty(ME)) {
        (true, true) => Some("The recording has no sound. Nothing came from the meeting app or from your microphone.".into()),
        (true, false) => Some(format!(
            "The app got no sound from {}. The transcript has only the sound of your microphone. \
             Words of other people can have your name.",
            app_name(info)
        )),
        (false, true) => Some("The app got no sound from your microphone. The transcript does not have your words.".into()),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TrackSummary;

    #[test]
    fn warns_one_time_and_clears_with_sound() {
        let s = Duration::from_secs;
        let mut w = SoundWatch::default();
        assert!(!w.feed(s(59), 0.0, 0.2) && !w.no_sound());
        assert!(w.feed(s(60), 0.0, 0.0) && w.no_sound());
        assert!(!w.feed(s(61), 0.001, 0.0) && w.no_sound());
        assert!(!w.feed(s(62), 0.1, 0.0) && !w.no_sound());
        assert!(!w.feed(s(600), 0.0, 0.0), "quiet later is not a problem");
        assert!(w.me_heard);
    }

    #[test]
    fn finished_tracks() {
        let track = |name: &str, active_ratio: f32, duration_ms: u64| TrackSummary {
            name: name.into(),
            file: format!("{name}.wav"),
            samples: 0,
            duration_ms,
            gaps: vec![],
            peak: 0.0,
            rms_dbfs: -120.0,
            active_ratio,
        };
        let info = |others: f32, me: f32, ms: u64| SessionInfo {
            lm_id: "x".into(),
            app: lm_core::types::MeetingApp::Teams,
            browser: None,
            title: "t".into(),
            started_at: String::new(),
            ended_at: None,
            sample_rate: 16_000,
            app_pids: vec![],
            tracks: vec![track(OTHERS, others, ms), track(ME, me, ms)],
        };
        let warn = |o, m| empty_track_warning(&info(o, m, 1_020_000));
        assert!(warn(0.0, 0.4).unwrap().contains("no sound from Microsoft Teams"));
        assert!(warn(0.3, 0.0).unwrap().contains("your microphone"));
        assert!(warn(0.0, 0.0).unwrap().contains("has no sound"));
        assert_eq!(warn(0.3, 0.4), None);
        assert_eq!(empty_track_warning(&info(0.0, 0.4, 20_000)), None, "a short test");
        // A session without track data (a recovered recording): no claim.
        assert_eq!(empty_track_warning(&SessionInfo { tracks: vec![], ..info(0.0, 0.0, 0) }), None);
    }
}
