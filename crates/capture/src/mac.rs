//! macOS app audio: runs the `tapcap` Swift sidecar (Core Audio process tap).
//!
//! A supervisor thread starts `tapcap record`, reads raw 16-bit mono PCM from
//! its stdout and writes it to the `others` track. It starts the sidecar again
//! when the app's audio PIDs change, when the output device changes, or when
//! no data arrives.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use lm_core::types::{AppTarget, Browser, MeetingApp};
use serde::Deserialize;

use crate::track::TrackWriter;
use crate::{CaptureEvent, EventSink, lock};

const TRACK: &str = "others";
/// Environment variable with the path of the `tapcap` binary.
pub const TAPCAP_ENV: &str = "LOCALMINUTES_TAPCAP";
/// How often the supervisor looks for new or ended app processes.
const PID_CHECK: Duration = Duration::from_secs(3);
/// Start the sidecar again when the app plays audio but no data arrives for this long.
/// (The tap sends nothing while the tapped processes play nothing. That is normal.)
const STALL_TIMEOUT: Duration = Duration::from_secs(5);

/// Bundle ID prefixes (lower case) and `.app` path parts that identify the
/// processes of a target. Helper processes share the prefix of their app.
fn process_matchers(target: AppTarget) -> (&'static [&'static str], &'static [&'static str]) {
    match target {
        // Teams (new client) plays call audio from its WebView helpers.
        AppTarget::Teams => (&["com.microsoft.teams2"], &["/Microsoft Teams.app/"]),
        // Zoom: main app `us.zoom.xos` and its helpers. The path also catches
        // helpers with another ID. Check with `localminutes apps` during a call.
        AppTarget::Zoom => (&["us.zoom."], &["/zoom.us.app/"]),
        // WhatsApp: the current Mac app (`net.whatsapp.WhatsApp`) and the old
        // Electron app (`desktop.WhatsApp`).
        AppTarget::WhatsApp => (&["net.whatsapp.", "desktop.whatsapp"], &["/WhatsApp.app/"]),
        AppTarget::Meet { browser } => match browser {
            Browser::Chrome => (&["com.google.chrome"], &["/Google Chrome.app/"]),
            Browser::Brave => (&["com.brave.browser"], &["/Brave Browser.app/"]),
            Browser::Edge => (&["com.microsoft.edgemac"], &["/Microsoft Edge.app/"]),
            Browser::Arc => (&["company.thebrowser."], &["/Arc.app/"]),
            // Safari plays web audio from the WebKit GPU process. Other apps
            // that use WebKit share that process.
            Browser::Safari => (&["com.apple.safari", "com.apple.webkit.gpu"], &["/Safari.app/"]),
            Browser::Firefox => (&["org.mozilla.firefox", "org.mozilla.plugincontainer"], &["/Firefox.app/"]),
        },
    }
}

/// One entry of `tapcap list`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AudioProcess {
    pub object_id: u32,
    pub pid: i32,
    pub bundle_id: String,
    #[serde(default)]
    pub path: Option<String>,
    pub running_input: bool,
    pub running_output: bool,
}

impl AudioProcess {
    /// The process is part of the target app (or of its browser, for Meet).
    pub fn belongs_to(&self, target: AppTarget) -> bool {
        let (prefixes, app_paths) = process_matchers(target);
        let id = self.bundle_id.to_ascii_lowercase();
        self.pid > 0
            && (prefixes.iter().any(|p| id.starts_with(p))
                || self.path.as_deref().is_some_and(|path| app_paths.iter().any(|a| path.contains(a))))
    }
}

/// Finds the `tapcap` binary: `$LOCALMINUTES_TAPCAP`, next to the running
/// executable, or the development build in the source tree.
pub fn find_tapcap() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(TAPCAP_ENV).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
        bail!("{TAPCAP_ENV} points to {}, which does not exist", p.display());
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("tapcap"));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sidecars/mac-tapcap/.build/release/tapcap"));
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .context("cannot find the tapcap sidecar. Build it with: swift build -c release --package-path sidecars/mac-tapcap")
}

/// Runs `tapcap list`.
pub fn list_audio_processes(tapcap: &Path) -> Result<Vec<AudioProcess>> {
    let out = Command::new(tapcap)
        .arg("list")
        .stderr(Stdio::null())
        .output()
        .with_context(|| format!("cannot run {}", tapcap.display()))?;
    if !out.status.success() {
        bail!("tapcap list failed with {}", out.status);
    }
    serde_json::from_slice(&out.stdout).context("tapcap list returned invalid JSON")
}

/// The icon of the app that owns one of the processes: a PNG in base64.
/// `None` when no process has an app (for example the web process of Safari).
pub fn app_icon(tapcap: &Path, pids: &[u32]) -> Option<String> {
    pids.iter().find_map(|pid| {
        let out = Command::new(tapcap)
            .args(["icon", "--pid", &pid.to_string()])
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let text = String::from_utf8(out.stdout).ok()?;
        let text = text.trim();
        // The text goes into a page as an image address: accept only base64.
        let valid = text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
        (valid && !text.is_empty()).then(|| text.to_string())
    })
}

/// The audio processes of the meeting app now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppAudioState {
    /// PIDs with a Core Audio process object, sorted.
    pub pids: Vec<u32>,
    /// One of them plays audio now.
    pub output_running: bool,
    /// One of them uses the microphone now (used by meeting detection).
    pub input_running: bool,
}

/// State of the target's processes in a `tapcap list` result.
pub fn state_in(list: &[AudioProcess], target: AppTarget) -> AppAudioState {
    let own: Vec<&AudioProcess> = list.iter().filter(|p| p.belongs_to(target)).collect();
    let mut pids: Vec<u32> = own.iter().map(|p| p.pid as u32).collect();
    pids.sort_unstable();
    pids.dedup();
    AppAudioState {
        pids,
        output_running: own.iter().any(|p| p.running_output),
        input_running: own.iter().any(|p| p.running_input),
    }
}

/// State of the target's processes now.
pub fn audio_state(tapcap: &Path, target: AppTarget) -> Result<AppAudioState> {
    Ok(state_in(&list_audio_processes(tapcap)?, target))
}

/// `true` when the target is in a call now: it uses the microphone, and for
/// apps that need it (WhatsApp) also the speaker. See [`AppTarget::call_needs_output`].
pub fn in_call(list: &[AudioProcess], target: AppTarget) -> bool {
    let s = state_in(list, target);
    s.input_running && (s.output_running || !target.call_needs_output())
}

/// Selects what to record. `app` and `browser` are the user's choice (`None` = automatic).
///
/// Automatic choice: the one meeting app that is in a call now (see [`in_call`]).
/// For a browser call with no browser given, the browser that uses the
/// microphone, else the first running browser in [`Browser::ALL`] order (Chrome first).
pub fn choose_target(list: &[AudioProcess], app: Option<MeetingApp>, browser: Option<Browser>) -> Result<AppTarget> {
    let meet = |browser| AppTarget::Meet { browser };
    match (app, browser) {
        (Some(MeetingApp::Meet) | None, Some(b)) => Ok(meet(b)),
        (Some(MeetingApp::Meet), None) => {
            let b = Browser::ALL
                .into_iter()
                .find(|b| in_call(list, meet(*b)))
                .or_else(|| Browser::ALL.into_iter().find(|b| !state_in(list, meet(*b)).pids.is_empty()))
                .unwrap_or(Browser::Chrome);
            Ok(meet(b))
        }
        (Some(app), _) => Ok(AppTarget::DESKTOP.into_iter().find(|t| t.app() == app).expect("every desktop app has a target")),
        (None, None) => {
            let calls: Vec<AppTarget> = AppTarget::all().filter(|t| in_call(list, *t)).collect();
            match calls.as_slice() {
                [one] => Ok(*one),
                [] => bail!(
                    "no meeting app uses the microphone now. Join the call first, or select the app: \
                     --app teams, zoom, whatsapp or meet"
                ),
                many => bail!(
                    "{} use the microphone now. Select one with --app teams, zoom, whatsapp or meet",
                    many.iter().map(|t| t.display_name()).collect::<Vec<_>>().join(" and ")
                ),
            }
        }
    }
}

/// Returns the current state of the app's audio processes. Called every few seconds.
pub type PidResolver = Box<dyn Fn() -> Result<AppAudioState> + Send>;

pub struct TapcapSource {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl TapcapSource {
    /// `app_name` is used in messages, for example "Google Meet in Google Chrome".
    pub fn start(
        tapcap: PathBuf,
        app_name: String,
        initial_pids: Vec<u32>,
        resolver: PidResolver,
        track: Arc<Mutex<TrackWriter>>,
        events: EventSink,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let worker = std::thread::Builder::new()
            .name("lm-tapcap".into())
            .spawn(move || supervise(&tapcap, &app_name, initial_pids, resolver, track, stop2, events))
            .expect("cannot start the tapcap thread");
        Self { stop, worker: Some(worker) }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn supervise(
    tapcap: &Path,
    app: &str,
    initial_pids: Vec<u32>,
    resolver: PidResolver,
    track: Arc<Mutex<TrackWriter>>,
    stop: Arc<AtomicBool>,
    events: EventSink,
) {
    let mut pids: BTreeSet<u32> = initial_pids.into_iter().collect();
    let mut waiting_announced = false;
    while !stop.load(Ordering::SeqCst) {
        if pids.is_empty() {
            if !waiting_announced {
                events(CaptureEvent::Warning { track: TRACK, message: format!("{app} has no audio process yet; waiting") });
                waiting_announced = true;
            }
            sleep_unless_stopped(&stop, PID_CHECK);
            pids = resolve(&resolver, &events);
            continue;
        }
        waiting_announced = false;
        match run_once(tapcap, app, &pids, &resolver, &track, &stop, &events) {
            Ok(Outcome::Stopped) => break,
            Ok(Outcome::Restart { reason, new_pids }) => {
                events(CaptureEvent::SourceStopped { track: TRACK, reason: reason.clone() });
                pids = new_pids.unwrap_or_else(|| resolve(&resolver, &events));
                if reason.contains("no Core Audio process") {
                    sleep_unless_stopped(&stop, PID_CHECK);
                }
            }
            Err(e) => {
                events(CaptureEvent::Warning { track: TRACK, message: format!("tapcap failed: {e:#}") });
                if e.downcast_ref::<std::io::Error>().is_some_and(|io| io.raw_os_error() == Some(libc::ENOSPC)) {
                    events(CaptureEvent::Fatal { message: "the disk is full".into() });
                    break;
                }
                sleep_unless_stopped(&stop, Duration::from_secs(1));
                pids = resolve(&resolver, &events);
            }
        }
    }
}

fn resolve(resolver: &PidResolver, events: &EventSink) -> BTreeSet<u32> {
    match resolver() {
        Ok(state) => state.pids.into_iter().collect(),
        Err(e) => {
            events(CaptureEvent::Warning { track: TRACK, message: format!("cannot list audio processes: {e:#}") });
            BTreeSet::new()
        }
    }
}

enum Outcome {
    Stopped,
    Restart { reason: String, new_pids: Option<BTreeSet<u32>> },
}

/// Exit codes of `tapcap record`.
const EXIT_NO_OBJECTS: i32 = 3;
const EXIT_OUTPUT_CHANGED: i32 = 4;

fn run_once(
    tapcap: &Path,
    app: &str,
    pids: &BTreeSet<u32>,
    resolver: &PidResolver,
    track: &Arc<Mutex<TrackWriter>>,
    stop: &AtomicBool,
    events: &EventSink,
) -> Result<Outcome> {
    let pid_list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut child = Command::new(tapcap)
        .args(["record", "--pids", &pid_list, "--rate", &crate::SAMPLE_RATE.to_string(), "--out", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot start {}", tapcap.display()))?;

    // stdout: PCM blocks of 100 ms.
    let (tx, rx) = mpsc::sync_channel::<Vec<i16>>(64);
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut buf = vec![0u8; (crate::SAMPLE_RATE as usize / 10) * 2];
        let mut carry: Option<u8> = None;
        loop {
            let n = match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut bytes: Vec<u8> = carry.take().into_iter().collect();
            bytes.extend_from_slice(&buf[..n]);
            if bytes.len() % 2 == 1 {
                carry = bytes.pop();
            }
            let samples = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            if tx.send(samples).is_err() {
                break;
            }
        }
    });

    // stderr: JSON events.
    let stderr = child.stderr.take().expect("stderr is piped");
    let ev = events.clone();
    let app_name = app.to_string();
    let err_reader = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            handle_event(&line, &app_name, &ev);
        }
    });

    let no_audio = format!("{app} played no audio");
    lock(track).pad_to_now(&format!("{app} audio tap started"))?;
    events(CaptureEvent::SourceStarted { track: TRACK, detail: format!("tapcap pids {pid_list}") });

    let mut last_data = Instant::now();
    let mut last_pid_check = Instant::now();
    let mut output_running = false;
    let outcome = loop {
        if stop.load(Ordering::SeqCst) {
            break Outcome::Stopped;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(samples) => {
                last_data = Instant::now();
                lock(track).write_live(&samples, &no_audio)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let status = child.wait()?;
                let reason = match status.code() {
                    Some(EXIT_NO_OBJECTS) => "no Core Audio process object for the PIDs".to_string(),
                    Some(EXIT_OUTPUT_CHANGED) => "output device changed".to_string(),
                    _ => format!("tapcap exited ({status})"),
                };
                break Outcome::Restart { reason, new_pids: None };
            }
        }
        if output_running && last_data.elapsed() > STALL_TIMEOUT {
            break Outcome::Restart {
                reason: format!("{app} plays audio, but the tap sends no data (sleep or device problem)"),
                new_pids: None,
            };
        }
        if last_pid_check.elapsed() > PID_CHECK {
            last_pid_check = Instant::now();
            if let Ok(state) = resolver() {
                output_running = state.output_running;
                let now: BTreeSet<u32> = state.pids.into_iter().collect();
                if !now.is_empty() && &now != pids {
                    break Outcome::Restart { reason: format!("{app} audio processes changed"), new_pids: Some(now) };
                }
            }
        }
    };

    terminate(&mut child);
    // Write the samples that are still in the pipe.
    while let Ok(samples) = rx.recv_timeout(Duration::from_millis(100)) {
        lock(track).write_live(&samples, &no_audio)?;
    }
    let _ = reader.join();
    let _ = err_reader.join();
    Ok(outcome)
}

/// SIGTERM, then SIGKILL after 2 seconds. tapcap removes its tap and
/// aggregate device on SIGTERM.
fn terminate(child: &mut Child) {
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    // SAFETY: plain kill(2) on our own child PID.
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[derive(Deserialize)]
struct SidecarEvent {
    event: String,
    #[serde(default)]
    message: Option<String>,
}

fn handle_event(line: &str, app: &str, events: &EventSink) {
    let Ok(e) = serde_json::from_str::<SidecarEvent>(line) else {
        tracing::debug!(line, "tapcap stderr");
        return;
    };
    tracing::debug!(line, "tapcap event");
    match e.event.as_str() {
        "silence_while_playing" => events(CaptureEvent::Warning {
            track: TRACK,
            message: format!(
                "{app} plays audio, but the tap records only silence: macOS has not allowed \
                 audio capture. {PERMISSION_HELP}"
            ),
        }),
        "error" | "warning" => {
            events(CaptureEvent::Warning { track: TRACK, message: format!("tapcap: {}", e.message.unwrap_or_default()) })
        }
        _ => {}
    }
}

/// How to allow audio capture on macOS.
pub const PERMISSION_HELP: &str = "Open System Settings > Privacy & Security > \
Screen & System Audio Recording. Under \"System Audio Recording Only\", add and turn on the app \
that runs LocalMinutes (your terminal app for the CLI, LocalMinutes for the tray app). \
Then start the recording again.";

fn sleep_unless_stopped(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, bundle_id: &str, input: bool, path: Option<&str>) -> AudioProcess {
        AudioProcess {
            object_id: pid as u32,
            pid,
            bundle_id: bundle_id.into(),
            path: path.map(Into::into),
            running_input: input,
            running_output: input,
        }
    }

    const CHROME: AppTarget = AppTarget::Meet { browser: Browser::Chrome };

    #[test]
    fn parses_list_and_finds_teams() {
        let json = r#"[
          {"object_id":104,"pid":739,"bundle_id":"com.microsoft.teams2.modulehost","running_input":false,"running_output":false,"path":"/Applications/Microsoft Teams.app/Contents/Helpers/x"},
          {"object_id":108,"pid":720,"bundle_id":"com.microsoft.teams2.helper","running_input":true,"running_output":true},
          {"object_id":122,"pid":5241,"bundle_id":"com.apple.Safari","running_input":false,"running_output":true},
          {"object_id":130,"pid":900,"bundle_id":"","running_input":false,"running_output":false,"path":"/Applications/Microsoft Teams.app/Contents/MacOS/other"}
        ]"#;
        let list: Vec<AudioProcess> = serde_json::from_str(json).unwrap();
        let state = state_in(&list, AppTarget::Teams);
        assert_eq!(state.pids, vec![720, 739, 900]);
        assert!(state.input_running && state.output_running);
    }

    #[test]
    fn finds_browser_processes() {
        let list = vec![
            proc(9927, "com.google.Chrome", false, None),
            proc(9954, "com.google.Chrome.helper", true, None),
            proc(5311, "com.brave.Browser.helper", false, None),
            proc(4147, "com.microsoft.edgemac", false, None),
            proc(720, "com.microsoft.teams2.helper", false, None),
        ];
        assert_eq!(state_in(&list, CHROME).pids, vec![9927, 9954]);
        let brave = AppTarget::Meet { browser: Browser::Brave };
        assert_eq!(state_in(&list, brave).pids, vec![5311]);
        // Edge must not match Teams, and Teams must not match Edge.
        assert_eq!(state_in(&list, AppTarget::Teams).pids, vec![720]);
    }

    #[test]
    fn automatic_choice_follows_the_microphone() {
        let teams_call =
            vec![proc(720, "com.microsoft.teams2.helper", true, None), proc(9954, "com.google.Chrome.helper", false, None)];
        assert_eq!(choose_target(&teams_call, None, None).unwrap(), AppTarget::Teams);

        let meet_call = vec![
            proc(720, "com.microsoft.teams2.helper", false, None),
            proc(5311, "com.brave.Browser.helper", true, None),
            proc(9954, "com.google.Chrome.helper", false, None),
        ];
        let brave = AppTarget::Meet { browser: Browser::Brave };
        assert_eq!(choose_target(&meet_call, None, None).unwrap(), brave);
        assert_eq!(choose_target(&meet_call, Some(MeetingApp::Meet), None).unwrap(), brave);

        let idle = vec![proc(720, "com.microsoft.teams2.helper", false, None)];
        assert!(choose_target(&idle, None, None).is_err());
        assert_eq!(choose_target(&idle, Some(MeetingApp::Teams), None).unwrap(), AppTarget::Teams);
        // Meet with no browser running and no microphone use: Chrome.
        assert_eq!(choose_target(&idle, Some(MeetingApp::Meet), None).unwrap(), CHROME);
        // A browser given alone means Meet.
        assert_eq!(choose_target(&idle, None, Some(Browser::Brave)).unwrap(), brave);

        let both = vec![proc(720, "com.microsoft.teams2.helper", true, None), proc(9954, "com.google.Chrome.helper", true, None)];
        assert!(choose_target(&both, None, None).is_err());
    }

    fn io(pid: i32, bundle_id: &str, input: bool, output: bool, path: Option<&str>) -> AudioProcess {
        AudioProcess { running_output: output, ..proc(pid, bundle_id, input, path) }
    }

    #[test]
    fn finds_zoom_and_whatsapp_processes() {
        let list = vec![
            io(3100, "us.zoom.xos", true, true, Some("/Applications/zoom.us.app/Contents/MacOS/zoom.us")),
            // A helper with another bundle ID: found by its path in the app.
            io(3101, "", false, false, Some("/Applications/zoom.us.app/Contents/Frameworks/CptHost.app/Contents/MacOS/CptHost")),
            io(4200, "net.whatsapp.WhatsApp", false, false, None),
            io(4300, "desktop.WhatsApp", false, false, None),
            io(720, "com.microsoft.teams2.helper", false, false, None),
        ];
        assert_eq!(state_in(&list, AppTarget::Zoom).pids, vec![3100, 3101]);
        assert_eq!(state_in(&list, AppTarget::WhatsApp).pids, vec![4200, 4300]);
        // No app takes the processes of another one.
        assert_eq!(state_in(&list, AppTarget::Teams).pids, vec![720]);
        assert!(state_in(&list, CHROME).pids.is_empty());
    }

    #[test]
    fn whatsapp_voice_message_is_not_a_call() {
        let voice_message = vec![io(4200, "net.whatsapp.WhatsApp", true, false, None)];
        let call = vec![io(4200, "net.whatsapp.WhatsApp", true, true, None)];
        assert!(!in_call(&voice_message, AppTarget::WhatsApp));
        assert!(in_call(&call, AppTarget::WhatsApp));
        assert!(choose_target(&voice_message, None, None).is_err());
        assert_eq!(choose_target(&call, None, None).unwrap(), AppTarget::WhatsApp);
        // Other apps need only the microphone (a muted speaker is still a call).
        let zoom_mic_only = vec![io(3100, "us.zoom.xos", true, false, None)];
        assert!(in_call(&zoom_mic_only, AppTarget::Zoom));
    }

    #[test]
    fn choice_with_zoom_and_whatsapp() {
        let zoom_call =
            vec![io(3100, "us.zoom.xos", true, true, None), io(720, "com.microsoft.teams2.helper", false, true, None)];
        assert_eq!(choose_target(&zoom_call, None, None).unwrap(), AppTarget::Zoom);
        let idle: Vec<AudioProcess> = Vec::new();
        assert_eq!(choose_target(&idle, Some(MeetingApp::Zoom), None).unwrap(), AppTarget::Zoom);
        assert_eq!(choose_target(&idle, Some(MeetingApp::WhatsApp), None).unwrap(), AppTarget::WhatsApp);
        // Two apps in a call: the user must choose; the message names both.
        let two = vec![io(3100, "us.zoom.xos", true, true, None), io(720, "com.microsoft.teams2.helper", true, true, None)];
        let e = choose_target(&two, None, None).unwrap_err().to_string();
        assert!(e.contains("Microsoft Teams and Zoom"), "{e}");
    }
}
