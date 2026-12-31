//! `localminutes record --manual` and `localminutes recover`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use lm_capture::track::TrackSummary;
use lm_capture::{AppAudioCapture, CaptureEvent, Recorder, SessionInfo, SessionMeta};
use lm_core::settings::AudioLocation;
use lm_core::types::{AppTarget, Browser, MeetingApp};
use lm_core::{AppPaths, Settings};

/// `--app` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AppArg {
    /// The meeting app that uses the microphone now.
    Auto,
    /// Microsoft Teams desktop app.
    Teams,
    /// Zoom desktop app.
    Zoom,
    /// WhatsApp desktop app.
    Whatsapp,
    /// A call in a browser (Google Meet or another site).
    Meet,
}

/// `--browser` value (for Google Meet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum BrowserArg {
    /// The browser that uses the microphone now, else the first one that runs (Chrome first).
    Auto,
    Chrome,
    Brave,
    Edge,
    Arc,
    Safari,
    Firefox,
}

impl AppArg {
    fn to_app(self) -> Option<MeetingApp> {
        match self {
            AppArg::Auto => None,
            AppArg::Teams => Some(MeetingApp::Teams),
            AppArg::Zoom => Some(MeetingApp::Zoom),
            AppArg::Whatsapp => Some(MeetingApp::WhatsApp),
            AppArg::Meet => Some(MeetingApp::Meet),
        }
    }
}

impl BrowserArg {
    fn to_browser(self) -> Option<Browser> {
        match self {
            BrowserArg::Auto => None,
            BrowserArg::Chrome => Some(Browser::Chrome),
            BrowserArg::Brave => Some(Browser::Brave),
            BrowserArg::Edge => Some(Browser::Edge),
            BrowserArg::Arc => Some(Browser::Arc),
            BrowserArg::Safari => Some(Browser::Safari),
            BrowserArg::Firefox => Some(Browser::Firefox),
        }
    }
}

pub struct RecordArgs {
    pub manual: bool,
    pub seconds: Option<u64>,
    pub title: Option<String>,
    pub app: AppArg,
    pub browser: BrowserArg,
}

/// Root folder for audio sessions (section 7).
pub fn audio_root(paths: &AppPaths, settings: &Settings) -> Result<PathBuf> {
    match settings.audio_location {
        AudioLocation::Outside => Ok(paths.audio_dir.clone()),
        AudioLocation::Vault => {
            let vault = settings.vault_dir().context("audio_location = vault, but vault_path is not set")?;
            Ok(vault.join("_audio"))
        }
    }
}

pub fn record(paths: &AppPaths, settings: &Settings, args: RecordArgs) -> Result<()> {
    if !args.manual {
        bail!("automatic meeting detection comes in M6. Use: localminutes record --manual");
    }
    if !matches!(args.app, AppArg::Auto | AppArg::Meet) && args.browser != BrowserArg::Auto {
        bail!("--browser is only for --app meet");
    }
    let (target, pids) = select_app(args.app.to_app(), args.browser.to_browser())?;
    eprintln!("App: {}", target.display_name());
    if pids.is_empty() {
        eprintln!(
            "NOTE: {} has no audio process now. The recorder waits for it and records the mic meanwhile.",
            target.display_name()
        );
    }
    if let AppTarget::Meet { browser } = target {
        eprintln!(
            "NOTE: others.wav gets all audio of {}, not only the tab of the call. \
             Close other tabs that play sound.",
            browser.display_name()
        );
    }

    let lm_id = uuid::Uuid::new_v4().to_string();
    let dir = audio_root(paths, settings)?.join(&lm_id);
    let title = args.title.unwrap_or_else(|| format!("Meeting {}", chrono::Local::now().format("%H:%M")));

    // Events from the capture threads. Print each warning once.
    let fatal: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let fatal2 = fatal.clone();
    let seen = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
    let events: lm_capture::EventSink = Arc::new(move |e: CaptureEvent| {
        tracing::info!(event = ?e, "capture");
        let line = match &e {
            CaptureEvent::SourceStarted { track, detail } => format!("[{track}] started: {detail}"),
            CaptureEvent::SourceStopped { track, reason } => format!("[{track}] restarting: {reason}"),
            CaptureEvent::Warning { track, message } => {
                if !seen.lock().unwrap_or_else(|p| p.into_inner()).insert(message.clone()) {
                    return;
                }
                format!("[{track}] WARNING: {message}")
            }
            CaptureEvent::Fatal { message } => {
                *fatal2.lock().unwrap_or_else(|p| p.into_inner()) = Some(message.clone());
                format!("FATAL: {message}")
            }
        };
        eprintln!("\r\x1b[K{line}");
    });

    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    ctrlc::set_handler(move || stop2.store(true, Ordering::SeqCst)).context("cannot install the Ctrl-C handler")?;

    let mut recorder = Recorder::new(SessionMeta { lm_id: lm_id.clone(), target, title: title.clone() }, events);
    recorder.start(&pids, &dir)?;
    eprintln!("Recording \"{title}\" to {}", dir.display());
    eprintln!("Press Ctrl-C to stop.");

    let started = Instant::now();
    let limit = args.seconds.map(Duration::from_secs);
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_secs(1));
        if let Some((others, me)) = recorder.take_levels() {
            let secs = started.elapsed().as_secs();
            eprint!("\r\x1b[K[{:02}:{:02}] others {}  me {}", secs / 60, secs % 60, meter(others), meter(me));
            let _ = std::io::stderr().flush();
        }
        if limit.is_some_and(|l| started.elapsed() >= l) {
            break;
        }
        if fatal.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            break;
        }
    }
    eprintln!("\r\x1b[KStopping…");
    let files = recorder.stop()?;
    let info = SessionInfo::load(&dir)?;
    print_summary(&info, &dir, target);
    if let Some(msg) = fatal.lock().unwrap_or_else(|p| p.into_inner()).take() {
        bail!("recording stopped early: {msg}");
    }
    tracing::info!(others = %files.others_wav.display(), me = %files.me_wav.display(), "files written");
    Ok(())
}

/// Selects the meeting app and returns its audio PIDs now.
fn select_app(app: Option<MeetingApp>, browser: Option<Browser>) -> Result<(AppTarget, Vec<u32>)> {
    #[cfg(target_os = "macos")]
    {
        use lm_capture::mac;
        let tapcap = mac::find_tapcap()?;
        let list = mac::list_audio_processes(&tapcap)?;
        let target = mac::choose_target(&list, app, browser)?;
        Ok((target, mac::state_in(&list, target).pids))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, browser);
        bail!("recording is only implemented on macOS so far")
    }
}

fn meter(peak: f32) -> String {
    let db = if peak > 0.0 { 20.0 * peak.log10() } else { -90.0 };
    let filled = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 12.0).round() as usize;
    format!("{}{} {:>4.0} dB", "#".repeat(filled), ".".repeat(12 - filled), db.max(-90.0))
}

fn print_summary(info: &SessionInfo, dir: &Path, target: AppTarget) {
    println!();
    println!("Session  {}", info.lm_id);
    println!("Folder   {}", dir.display());
    println!();
    println!("{:<8} {:>9} {:>8} {:>10} {:>8} {:>5}", "track", "duration", "peak", "RMS dBFS", "active", "gaps");
    for t in &info.tracks {
        println!(
            "{:<8} {:>8.1}s {:>8.3} {:>10.1} {:>7.0}% {:>5}",
            t.name,
            t.duration_ms as f64 / 1000.0,
            t.peak,
            t.rms_dbfs,
            t.active_ratio * 100.0,
            t.gaps.len()
        );
    }
    for t in &info.tracks {
        for g in &t.gaps {
            println!("  gap in {}: {:.1}s at {:.1}s ({})", t.name, g.len_ms as f64 / 1000.0, g.at_ms as f64 / 1000.0, g.reason);
        }
        warn_if_silent(t, target);
    }
}

fn warn_if_silent(t: &TrackSummary, target: AppTarget) {
    if t.peak == 0.0 {
        if t.name == lm_capture::OTHERS {
            #[cfg(target_os = "macos")]
            let help = lm_capture::mac::PERMISSION_HELP;
            #[cfg(not(target_os = "macos"))]
            let help = "Check the audio capture permission.";
            println!(
                "WARNING: track others is completely silent. This is correct only if {} played \
                 no audio (no call). If you heard other people, macOS has not allowed audio capture. {help}",
                target.display_name()
            );
        } else {
            println!(
                "WARNING: track me is completely silent: the microphone is muted, or your terminal \
                 app has no Microphone permission (System Settings > Privacy & Security > Microphone)."
            );
        }
    } else if t.active_ratio < 0.01 {
        println!("NOTE: track {} has almost no sound (less than 1% of the time).", t.name);
    }
}

/// `localminutes apps`: the meeting apps that have audio processes now.
pub fn apps() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use lm_capture::mac;
        let tapcap = mac::find_tapcap()?;
        let list = mac::list_audio_processes(&tapcap)?;
        let targets = AppTarget::all();
        println!("{:<34} {:>9} {:>11} {:>10}", "app", "processes", "microphone", "plays");
        for t in targets {
            let st = mac::state_in(&list, t);
            if st.pids.is_empty() {
                continue;
            }
            let yes = |b: bool| if b { "in use" } else { "-" };
            println!(
                "{:<34} {:>9} {:>11} {:>10}",
                t.display_name(),
                st.pids.len(),
                yes(st.input_running),
                if st.output_running { "yes" } else { "-" }
            );
        }
        match mac::choose_target(&list, None, None) {
            Ok(t) => println!("\n`record --manual` selects: {}", t.display_name()),
            Err(e) => println!("\n`record --manual` selects nothing now: {e}"),
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        bail!("only implemented on macOS so far")
    }
}

/// `localminutes recover <dir>`: join chunks that a crash left behind.
pub fn recover(dir: &Path) -> Result<()> {
    if lm_capture::recover_session(dir)? {
        println!("Recovered the session in {}", dir.display());
    } else {
        println!("Nothing to recover in {}", dir.display());
    }
    Ok(())
}
