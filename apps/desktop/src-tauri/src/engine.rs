//! Recording control: manual start/stop, meeting detection (section 6) and
//! the consent prompt (hard constraint 5).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use lm_capture::{AppAudioCapture, CaptureEvent, Recorder, SessionMeta};
use lm_core::types::{AppTarget, ConsentRequest, RecordingLevels, events};
use tauri::{AppHandle, Emitter, Manager};

use crate::jobs::Job;
use crate::notify;
use crate::state::{Active, AppState, PendingConsent, Session, lock};
use crate::tray;

fn default_title() -> String {
    format!("Meeting {}", chrono::Local::now().format("%H:%M"))
}

fn changed(app: &AppHandle) {
    let _ = app.emit(events::RECORDING_STATE_CHANGED, app.state::<AppState>().recording_state());
    tray::refresh(app);
}

/// Selects the app for a manual recording: the meeting app that uses the
/// microphone now, else Teams (the recorder waits for its audio).
#[cfg(target_os = "macos")]
fn manual_target() -> Result<(AppTarget, Vec<u32>)> {
    use lm_capture::mac;
    let tapcap = mac::find_tapcap()?;
    let list = mac::list_audio_processes(&tapcap)?;
    let target = mac::choose_target(&list, None, None).unwrap_or(AppTarget::Teams);
    Ok((target, mac::state_in(&list, target).pids))
}

#[cfg(not(target_os = "macos"))]
fn manual_target() -> Result<(AppTarget, Vec<u32>)> {
    bail!("recording is only implemented on macOS so far")
}

/// Starts a recording. `target` comes from detection; `None` = manual start.
pub fn start_recording(app: &AppHandle, target: Option<(AppTarget, Vec<u32>)>, auto: bool) -> Result<String> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    if settings.needs_setup() {
        bail!("Set your name and the vault folder in Settings before the first recording.");
    }
    if state.is_recording() {
        bail!("A recording is already running.");
    }
    let (target, pids) = match target {
        Some(t) => t,
        None => manual_target()?,
    };
    let lm_id = uuid::Uuid::new_v4().to_string();
    let dir = lm_pipeline::audio_root(&state.paths, &settings)?.join(&lm_id);
    let title = default_title();

    let fatal: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let events = {
        let fatal = fatal.clone();
        let app = app.clone();
        let warned = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
        Arc::new(move |e: CaptureEvent| {
            tracing::info!(event = ?e, "capture");
            match e {
                CaptureEvent::Fatal { message } => *lock(&fatal) = Some(message),
                CaptureEvent::Warning { track, message } if lock(&warned).insert(message.clone()) => {
                    notify::show(&app, &format!("LocalMinutes: problem with the {track} track"), &message, None);
                }
                _ => {}
            }
        }) as lm_capture::EventSink
    };
    let mut recorder = Recorder::new(SessionMeta { lm_id: lm_id.clone(), target, title: title.clone() }, events);
    recorder.start(&pids, &dir).with_context(|| format!("cannot start the recording of {}", target.display_name()))?;
    let started_at = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    *lock(&state.session) = Session::Recording(Box::new(Active {
        recorder,
        lm_id: lm_id.clone(),
        title: title.clone(),
        dir,
        target,
        started: Instant::now(),
        started_at,
        auto,
        sound: Default::default(),
        fatal,
    }));
    *lock(&state.error) = None;
    tracing::info!(lm_id, app = %target.display_name(), auto, "recording started");
    let mut body = format!("{} is recorded on this Mac. Tell the other participants.", target.display_name());
    if target.is_browser() {
        body.push_str(" All audio of the browser is recorded: close other tabs that play sound.");
    }
    notify::show(app, &format!("Recording: {title}"), &body, None);
    changed(app);
    Ok(lm_id)
}

/// Stops the running recording and queues the processing. Blocks while the
/// audio files are finished (a few seconds): do not call on the main thread.
pub fn stop_recording(app: &AppHandle, reason: &str) -> Result<Option<String>> {
    let state = app.state::<AppState>();
    let active = {
        let mut s = lock(&state.session);
        match std::mem::take(&mut *s) {
            Session::Recording(a) => a,
            other => {
                *s = other;
                return Ok(None);
            }
        }
    };
    let Active { mut recorder, lm_id, title, dir, .. } = *active;
    tracing::info!(lm_id, reason, "recording stops");
    changed(app);
    let result = recorder.stop();
    let _ = state.jobs.send(Job::Process { dir });
    result.context("the recording did not stop cleanly; the app tries to recover the audio")?;
    notify::show(app, &format!("Recording stopped: {title}"), &format!("{reason}. Processing starts now."), None);
    Ok(Some(lm_id))
}

/// Time without an answer after which a notification repeats the question.
const CONSENT_REMINDER: Duration = Duration::from_secs(10);

/// Shows the consent prompt for a detected meeting.
fn request_consent(app: &AppHandle, target: AppTarget, pids: Vec<u32>) {
    let state = app.state::<AppState>();
    #[cfg(target_os = "macos")]
    let icon = lm_capture::mac::find_tapcap().ok().and_then(|t| lm_capture::mac::app_icon(&t, &pids));
    #[cfg(not(target_os = "macos"))]
    let icon = None;
    let asked = Instant::now();
    let pending = PendingConsent { target, pids, title: default_title(), icon, asked };
    let req = pending.request();
    *lock(&state.session) = Session::Consent(pending);
    let _ = app.emit(events::CONSENT_REQUESTED, req);
    let h = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = tray::open_consent(&h, false) {
            tracing::error!("cannot open the consent window: {e}");
            remind_consent(&h, target);
        }
    });
    changed(app);
    // The window does not show above an app in full screen. A notification does.
    let h = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(CONSENT_REMINDER);
        let waits = matches!(&*lock(&h.state::<AppState>().session), Session::Consent(c) if c.asked == asked);
        if waits {
            remind_consent(&h, target);
        }
    });
}

/// Repeats the question as a notification. A click on it shows the window.
fn remind_consent(app: &AppHandle, target: AppTarget) {
    let what =
        if target.is_browser() { "A call in the browser".to_string() } else { format!("A {} call", target.display_name()) };
    notify::show(
        app,
        &format!("{what} uses the microphone"),
        "Record it? Click to answer. The app records nothing without your answer.",
        Some(notify::CONSENT_LINK.into()),
    );
}

pub fn consent_request(app: &AppHandle) -> Option<ConsentRequest> {
    match &*lock(&app.state::<AppState>().session) {
        Session::Consent(c) => Some(c.request()),
        _ => None,
    }
}

/// The user's answer in the consent window.
pub fn answer_consent(app: &AppHandle, record: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let pending = {
        let mut s = lock(&state.session);
        match std::mem::take(&mut *s) {
            Session::Consent(c) => c,
            other => {
                *s = other;
                close_consent(app);
                return Ok(());
            }
        }
    };
    close_consent(app);
    if record {
        // The window is closed now: show an error as a notification.
        if let Err(e) = start_recording(app, Some((pending.target, pending.pids)), true) {
            report_error(app, &e);
        }
    } else {
        tracing::info!("the user skipped the meeting");
        changed(app);
    }
    Ok(())
}

fn close_consent(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(tray::CONSENT_WINDOW) {
        let _ = w.close();
    }
}

/// The detection loop (section 6). Runs on its own thread for the app's life.
#[cfg(target_os = "macos")]
pub fn detection_loop(app: AppHandle) {
    use lm_capture::mac;
    use lm_detect::{DetectEvent, Machine, POLL_INTERVAL, Sources, observe};

    let sources = |s: &lm_core::settings::Settings| Sources {
        browsers: s.detect_browser_meetings,
        zoom: s.detect_zoom,
        whatsapp: s.detect_whatsapp,
    };
    let mut machine = Machine::new(Duration::from_secs(60), Sources::ALL);
    let mut tapcap: Option<std::path::PathBuf> = None;
    let mut last_error = String::new();
    loop {
        std::thread::sleep(POLL_INTERVAL);
        let state = app.state::<AppState>();
        let s = state.settings();
        if !s.auto_record {
            machine = Machine::new(Duration::from_secs(u64::from(s.stop_timeout_secs)), sources(&s));
            continue;
        }
        machine.stop_timeout = Duration::from_secs(u64::from(s.stop_timeout_secs));
        machine.sources = sources(&s);
        let list = tapcap.clone().map(Ok).unwrap_or_else(mac::find_tapcap).and_then(|t| {
            tapcap = Some(t.clone());
            mac::list_audio_processes(&t)
        });
        let list = match list {
            Ok(l) => l,
            Err(e) => {
                let msg = format!("{e:#}");
                if msg != last_error {
                    tracing::error!(error = %msg, "meeting detection cannot read the audio processes");
                    last_error = msg;
                }
                tapcap = None;
                continue;
            }
        };
        let Some(event) = machine.feed(Instant::now(), &observe(&list)) else { continue };
        tracing::info!(?event, "meeting detection");
        match event {
            DetectEvent::Started { target, pids } => {
                let busy = !matches!(&*lock(&state.session), Session::Idle);
                if busy {
                    continue;
                }
                if s.needs_setup() {
                    notify::show(
                        &app,
                        "Meeting detected",
                        "LocalMinutes is not set up yet: open Settings from the menu bar.",
                        None,
                    );
                    continue;
                }
                // Browser and WhatsApp calls always ask (see `AppTarget::always_asks`).
                if s.ask_before_recording || target.always_asks() {
                    request_consent(&app, target, pids);
                } else if let Err(e) = start_recording(&app, Some((target, pids)), true) {
                    report_error(&app, &e);
                }
            }
            DetectEvent::PidsChanged { .. } => {}
            DetectEvent::Ended { target, reason } => {
                let action = match &*lock(&state.session) {
                    Session::Consent(c) if c.target == target => 1,
                    Session::Recording(a) if a.auto && a.target == target => 2,
                    _ => 0,
                };
                if action == 1 {
                    *lock(&state.session) = Session::Idle;
                    close_consent_on_main(&app);
                    changed(&app);
                } else if action == 2
                    && let Err(e) = stop_recording(&app, &format!("The meeting ended ({reason})"))
                {
                    report_error(&app, &e);
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn detection_loop(_app: AppHandle) {
    tracing::warn!("meeting detection is only implemented on macOS so far");
}

fn close_consent_on_main(app: &AppHandle) {
    let h = app.clone();
    let _ = app.run_on_main_thread(move || close_consent(&h));
}

/// Times each second that the sound levels go to the window.
const LEVELS_PER_SECOND: u32 = 5;

/// Sends the sound levels to the window. Warns one time when the meeting app
/// gives no sound.
fn send_levels(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (levels, name, warn) = {
        let mut s = lock(&state.session);
        let Session::Recording(a) = &mut *s else { return };
        let Some((others, me)) = a.recorder.take_levels() else { return };
        let warn = a.sound.feed(a.started.elapsed(), others, me);
        let name = a.target.display_name();
        let levels = RecordingLevels {
            others,
            me,
            others_heard: a.sound.others_heard,
            me_heard: a.sound.me_heard,
            warning: a.sound.no_sound().then(|| format!("No sound from {name} yet.")),
        };
        (levels, name, warn)
    };
    let _ = app.emit(events::RECORDING_LEVELS, levels);
    if warn {
        tracing::warn!(app = %name, "no sound from the meeting app since the start of the recording");
        notify::show(
            app,
            &format!("No sound from {name}"),
            "The recording has only your microphone. If other people speak now, stop the recording and start it again.",
            None,
        );
    }
}

/// The sound levels, and every second: the tray timer, and a stop when a
/// capture thread failed.
pub fn ticker(app: AppHandle) {
    let mut n = 0;
    loop {
        std::thread::sleep(Duration::from_secs(1) / LEVELS_PER_SECOND);
        send_levels(&app);
        n = (n + 1) % LEVELS_PER_SECOND;
        if n != 0 {
            continue;
        }
        let state = app.state::<AppState>();
        let fatal = match &*lock(&state.session) {
            Session::Recording(a) => lock(&a.fatal).clone(),
            _ => continue,
        };
        if let Some(msg) = fatal {
            tracing::error!(error = %msg, "recording failed");
            *lock(&state.error) = Some(msg.clone());
            if let Err(e) = stop_recording(&app, &format!("The recording stopped: {msg}")) {
                report_error(&app, &e);
            }
            notify::show(&app, "LocalMinutes: the recording stopped", &msg, None);
        }
        tray::refresh(&app);
    }
}

pub fn report_error(app: &AppHandle, e: &anyhow::Error) {
    let msg = format!("{e:#}");
    tracing::error!(error = %msg, "error");
    *lock(&app.state::<AppState>().error) = Some(msg.clone());
    let _ = app.emit(events::ERROR, lm_core::types::ErrorEvent { message: msg.clone() });
    notify::show(app, "LocalMinutes: error", &msg, None);
    tray::refresh(app);
}

/// Called before the app quits: finish the audio files of a running recording.
pub fn shutdown(app: &AppHandle) {
    if app.state::<AppState>().is_recording()
        && let Err(e) = stop_recording(app, "The app quit")
    {
        tracing::error!(error = %format!("{e:#}"), "stop at quit failed");
    }
}
