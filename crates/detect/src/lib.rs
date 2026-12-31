//! Meeting detection (section 6).
//!
//! Every 3 s the app observes which meeting apps use the microphone. A meeting
//! starts when one app uses the mic for 5 s, and ends when that app does not
//! use the mic for the stop timeout (60 s) or quits.
//!
//! Desktop apps (Teams, Zoom, WhatsApp): the app's processes use the mic.
//! WhatsApp must also use the speaker: it uses the mic alone for voice
//! messages. Browser calls: a browser uses the mic (the app cannot see the tab
//! without extra permissions, so the consent prompt asks the user). Each source
//! except Teams has its own setting.

use std::time::{Duration, Instant};

use lm_core::Result;
use lm_core::types::AppTarget;
pub use lm_core::types::MeetingSignal;

/// Interval between two polls.
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);
/// The start condition must stay true this long before a meeting starts.
pub const START_DEBOUNCE: Duration = Duration::from_secs(5);

pub trait MeetingDetector: Send {
    /// Returns the PIDs of the meeting app when a meeting is active.
    fn poll(&mut self) -> Result<Option<MeetingSignal>>;
}

/// Which apps the detection watches. Teams is always on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    pub browsers: bool,
    pub zoom: bool,
    pub whatsapp: bool,
}

impl Sources {
    pub const ALL: Sources = Sources { browsers: true, zoom: true, whatsapp: true };

    pub fn watches(self, target: AppTarget) -> bool {
        match target {
            AppTarget::Teams => true,
            AppTarget::Zoom => self.zoom,
            AppTarget::WhatsApp => self.whatsapp,
            AppTarget::Meet { .. } => self.browsers,
        }
    }
}

/// What one poll saw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observation {
    /// (target, PIDs, in a call now). "In a call" is the mic, plus the speaker
    /// for WhatsApp (see `AppTarget::call_needs_output`).
    pub apps: Vec<(AppTarget, Vec<u32>, bool)>,
}

impl Observation {
    /// The first watched app in a call, in priority order: Teams, Zoom,
    /// WhatsApp, then the browsers.
    fn mic_user(&self, sources: Sources) -> Option<(AppTarget, Vec<u32>)> {
        AppTarget::all()
            .filter(|t| sources.watches(*t))
            .find_map(|t| self.get(t).filter(|(_, _, call)| *call).map(|(t, p, _)| (*t, p.clone())))
    }

    fn get(&self, target: AppTarget) -> Option<&(AppTarget, Vec<u32>, bool)> {
        self.apps.iter().find(|(t, _, _)| *t == target)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DetectEvent {
    Started {
        target: AppTarget,
        pids: Vec<u32>,
    },
    /// The meeting app changed its processes (for example a Teams restart).
    PidsChanged {
        pids: Vec<u32>,
    },
    Ended {
        target: AppTarget,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Idle,
    Candidate { target: AppTarget, since: Instant },
    Active { target: AppTarget, pids: Vec<u32>, last_mic: Instant },
}

/// The start/stop rules, without any system calls (testable).
#[derive(Debug, Clone)]
pub struct Machine {
    state: State,
    pub stop_timeout: Duration,
    pub sources: Sources,
}

impl Machine {
    pub fn new(stop_timeout: Duration, sources: Sources) -> Self {
        Self { state: State::Idle, stop_timeout, sources }
    }

    pub fn active(&self) -> Option<AppTarget> {
        match &self.state {
            State::Active { target, .. } => Some(*target),
            _ => None,
        }
    }

    pub fn feed(&mut self, now: Instant, obs: &Observation) -> Option<DetectEvent> {
        match self.state.clone() {
            State::Idle => {
                if let Some((target, _)) = obs.mic_user(self.sources) {
                    self.state = State::Candidate { target, since: now };
                }
                None
            }
            State::Candidate { target, since } => match obs.get(target) {
                Some((_, pids, true)) => {
                    if now.duration_since(since) >= START_DEBOUNCE {
                        self.state = State::Active { target, pids: pids.clone(), last_mic: now };
                        return Some(DetectEvent::Started { target, pids: pids.clone() });
                    }
                    None
                }
                _ => {
                    self.state = State::Idle;
                    self.feed(now, obs)
                }
            },
            State::Active { target, pids, last_mic } => {
                let entry = obs.get(target);
                let Some((_, new_pids, mic)) = entry.filter(|(_, p, _)| !p.is_empty()) else {
                    self.state = State::Idle;
                    return Some(DetectEvent::Ended { target, reason: format!("{} quit", target.display_name()) });
                };
                let last_mic = if *mic { now } else { last_mic };
                if now.duration_since(last_mic) >= self.stop_timeout {
                    self.state = State::Idle;
                    return Some(DetectEvent::Ended {
                        target,
                        reason: format!(
                            "{} did not use the microphone for {} s",
                            target.display_name(),
                            self.stop_timeout.as_secs()
                        ),
                    });
                }
                self.state = State::Active { target, pids: new_pids.clone(), last_mic };
                (new_pids != &pids).then(|| DetectEvent::PidsChanged { pids: new_pids.clone() })
            }
        }
    }
}

/// Builds an observation from a `tapcap list` result (macOS).
#[cfg(target_os = "macos")]
pub fn observe(list: &[lm_capture::mac::AudioProcess]) -> Observation {
    let mut apps = Vec::new();
    for target in AppTarget::all() {
        let s = lm_capture::mac::state_in(list, target);
        if !s.pids.is_empty() {
            apps.push((target, s.pids, lm_capture::mac::in_call(list, target)));
        }
    }
    Observation { apps }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lm_core::types::Browser;

    fn obs(teams_mic: Option<bool>, chrome_mic: Option<bool>) -> Observation {
        let mut apps = Vec::new();
        if let Some(m) = teams_mic {
            apps.push((AppTarget::Teams, vec![10, 11], m));
        }
        if let Some(m) = chrome_mic {
            apps.push((AppTarget::Meet { browser: Browser::Chrome }, vec![20], m));
        }
        Observation { apps }
    }

    #[test]
    fn teams_call_starts_after_debounce_and_stops_after_timeout() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut m = Machine::new(Duration::from_secs(60), Sources::ALL);
        assert_eq!(m.feed(at(0), &obs(Some(true), None)), None);
        assert_eq!(m.feed(at(3), &obs(Some(true), None)), None);
        assert_eq!(
            m.feed(at(6), &obs(Some(true), None)),
            Some(DetectEvent::Started { target: AppTarget::Teams, pids: vec![10, 11] })
        );
        // Muted for a while: still the same meeting.
        assert_eq!(m.feed(at(30), &obs(Some(false), None)), None);
        assert_eq!(m.feed(at(60), &obs(Some(true), None)), None);
        assert_eq!(m.feed(at(100), &obs(Some(false), None)), None);
        assert!(matches!(m.feed(at(121), &obs(Some(false), None)), Some(DetectEvent::Ended { .. })));
        assert_eq!(m.active(), None);
    }

    #[test]
    fn short_mic_use_does_not_start_and_quit_ends() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut m = Machine::new(Duration::from_secs(60), Sources::ALL);
        m.feed(at(0), &obs(Some(true), None));
        assert_eq!(m.feed(at(3), &obs(Some(false), None)), None);
        assert_eq!(m.feed(at(9), &obs(Some(false), None)), None);
        m.feed(at(10), &obs(Some(true), None));
        assert!(m.feed(at(15), &obs(Some(true), None)).is_some());
        let e = m.feed(at(18), &obs(None, None));
        assert!(matches!(e, Some(DetectEvent::Ended { reason, .. }) if reason.contains("quit")));
    }

    #[test]
    fn browser_needs_the_setting_and_teams_wins() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut off = Machine::new(Duration::from_secs(60), Sources { browsers: false, ..Sources::ALL });
        off.feed(at(0), &obs(None, Some(true)));
        assert_eq!(off.feed(at(6), &obs(None, Some(true))), None);
        let mut on = Machine::new(Duration::from_secs(60), Sources::ALL);
        on.feed(at(0), &obs(Some(true), Some(true)));
        assert!(matches!(
            on.feed(at(6), &obs(Some(true), Some(true))),
            Some(DetectEvent::Started { target: AppTarget::Teams, .. })
        ));
        let mut meet = Machine::new(Duration::from_secs(60), Sources::ALL);
        meet.feed(at(0), &obs(Some(false), Some(true)));
        assert!(matches!(
            meet.feed(at(6), &obs(Some(false), Some(true))),
            Some(DetectEvent::Started { target: AppTarget::Meet { browser: Browser::Chrome }, .. })
        ));
    }

    /// (target, in a call) pairs; each target gets its own PID.
    fn apps(list: &[(AppTarget, bool)]) -> Observation {
        Observation { apps: list.iter().enumerate().map(|(i, (t, call))| (*t, vec![100 + i as u32], *call)).collect() }
    }

    fn start(sources: Sources, seen: &Observation) -> Option<AppTarget> {
        let t0 = Instant::now();
        let mut m = Machine::new(Duration::from_secs(60), sources);
        m.feed(t0, seen);
        match m.feed(t0 + Duration::from_secs(6), seen) {
            Some(DetectEvent::Started { target, .. }) => Some(target),
            _ => None,
        }
    }

    #[test]
    fn zoom_and_whatsapp_calls_start_when_switched_on() {
        let zoom = apps(&[(AppTarget::Zoom, true)]);
        let whatsapp = apps(&[(AppTarget::WhatsApp, true)]);
        assert_eq!(start(Sources::ALL, &zoom), Some(AppTarget::Zoom));
        assert_eq!(start(Sources::ALL, &whatsapp), Some(AppTarget::WhatsApp));
        assert_eq!(start(Sources { zoom: false, ..Sources::ALL }, &zoom), None);
        assert_eq!(start(Sources { whatsapp: false, ..Sources::ALL }, &whatsapp), None);
        // Open but not in a call (for example a WhatsApp voice message): nothing starts.
        assert_eq!(start(Sources::ALL, &apps(&[(AppTarget::WhatsApp, false)])), None);
    }

    #[test]
    fn priority_is_teams_zoom_whatsapp_then_browsers() {
        let chrome = AppTarget::Meet { browser: Browser::Chrome };
        // The order in the observation does not matter.
        let all = apps(&[(chrome, true), (AppTarget::WhatsApp, true), (AppTarget::Zoom, true), (AppTarget::Teams, true)]);
        assert_eq!(start(Sources::ALL, &all), Some(AppTarget::Teams));
        let no_teams = apps(&[(chrome, true), (AppTarget::WhatsApp, true), (AppTarget::Zoom, true)]);
        assert_eq!(start(Sources::ALL, &no_teams), Some(AppTarget::Zoom));
        assert_eq!(start(Sources { zoom: false, ..Sources::ALL }, &no_teams), Some(AppTarget::WhatsApp));
        assert_eq!(start(Sources { zoom: false, whatsapp: false, browsers: true }, &no_teams), Some(chrome));
    }
}
