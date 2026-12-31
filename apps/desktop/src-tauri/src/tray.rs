//! Menu-bar / tray icon and its menu (section 13).
//!
//! The icon state shows as text next to the icon: `● 12:34` (recording),
//! `?` (waiting for consent), `45%` (processing), `!` (error).

use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

use lm_core::types::RecordingState;

use crate::engine;
use crate::jobs::Job;
use crate::state::AppState;

pub const TRAY_ID: &str = "main";
const SETTINGS_WINDOW: &str = "settings";
pub const REVIEW_WINDOW: &str = "main";
pub const CONSENT_WINDOW: &str = "consent";

mod id {
    pub const STATUS: &str = "status";
    pub const START: &str = "start_recording";
    pub const STOP: &str = "stop_recording";
    pub const OPEN_LAST: &str = "open_last_meeting";
    pub const REVIEW: &str = "open_review";
    pub const OPEN_VAULT: &str = "open_vault";
    pub const REPROCESS: &str = "reprocess_last";
    pub const SETTINGS: &str = "settings";
    pub const QUIT: &str = "quit";
}

/// The tray icon is a template image: macOS colors it for light and dark menu bars.
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray-template.png");

/// The menu items that change with the state.
pub struct TrayItems {
    status: MenuItem<tauri::Wry>,
    start: MenuItem<tauri::Wry>,
    stop: MenuItem<tauri::Wry>,
    open_last: MenuItem<tauri::Wry>,
    reprocess: MenuItem<tauri::Wry>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str, enabled: bool| MenuItem::with_id(app, id, text, enabled, None::<&str>);
    let items = TrayItems {
        status: item(id::STATUS, "LocalMinutes: idle", false)?,
        start: item(id::START, "Start recording", true)?,
        stop: item(id::STOP, "Stop recording", false)?,
        open_last: item(id::OPEN_LAST, "Open last meeting note", true)?,
        reprocess: item(id::REPROCESS, "Re-process last meeting", true)?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &items.status,
            &PredefinedMenuItem::separator(app)?,
            &items.start,
            &items.stop,
            &PredefinedMenuItem::separator(app)?,
            &item(id::REVIEW, "Open LocalMinutes", true)?,
            &items.open_last,
            &item(id::OPEN_VAULT, "Open vault folder", true)?,
            &items.reprocess,
            &PredefinedMenuItem::separator(app)?,
            &item(id::SETTINGS, "Settings…", true)?,
            &item(id::QUIT, "Quit LocalMinutes", true)?,
        ],
    )?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(Image::from_bytes(TRAY_ICON)?)
        .tooltip("LocalMinutes")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(on_menu_event)
        .build(app)?;
    app.manage(items);
    refresh(app);
    Ok(())
}

fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// Updates the icon text and the menu for the current state.
pub fn refresh(app: &AppHandle) {
    let state = app.state::<AppState>();
    let rec = state.recording_state();
    let processing = state.status_processing();
    let (title, status): (Option<String>, String) = match &rec {
        RecordingState::Idle => {
            let s = state.status();
            if s.vault_problem.is_some() {
                (Some("!".into()), "LocalMinutes: no access to the notes folder (open LocalMinutes)".into())
            } else if !s.missing_models.is_empty() {
                (None, "LocalMinutes: idle · no speech model (open Models)".into())
            } else if s.summary_problem.is_some() {
                (None, "LocalMinutes: idle · summaries are not ready (open Models)".into())
            } else {
                (None, "LocalMinutes: idle".into())
            }
        }
        RecordingState::WaitingForConsent { .. } => (Some("?".into()), "Meeting detected. Record it?…".into()),
        RecordingState::Recording { title, .. } => {
            let t = clock(state.recording_seconds().unwrap_or(0));
            let extra = processing
                .as_ref()
                .map(|p| {
                    if p.step == "waiting" {
                        " · an earlier meeting waits".to_string()
                    } else {
                        format!(" · processing {}%", p.percent)
                    }
                })
                .unwrap_or_default();
            (Some(format!("● {t}")), format!("Recording: {title} ({t}){extra}"))
        }
        RecordingState::Processing { step, percent, .. } => {
            (Some(format!("{percent}%")), format!("Processing: {step} ({percent}%)"))
        }
        RecordingState::Error { message } => {
            let short: String = message.chars().take(70).collect();
            (Some("!".into()), format!("Error: {short}"))
        }
    };
    let recording = matches!(rec, RecordingState::Recording { .. });
    let waiting = matches!(rec, RecordingState::WaitingForConsent { .. });
    let app2 = app.clone();
    // Menu and tray changes must run on the main thread.
    let _ = app.run_on_main_thread(move || {
        if let Some(tray) = app2.tray_by_id(TRAY_ID) {
            let _ = tray.set_title(title.as_deref());
            let _ = tray.set_tooltip(Some(&status));
        }
        if let Some(items) = app2.try_state::<TrayItems>() {
            let _ = items.status.set_text(&status);
            // Only this state has an action: show the Record / Skip window.
            let _ = items.status.set_enabled(waiting);
            let _ = items.start.set_enabled(!recording);
            let _ = items.stop.set_enabled(recording);
            let _ = items.open_last.set_enabled(true);
            let _ = items.reprocess.set_enabled(true);
        }
    });
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let app = app.clone();
    match event.id().as_ref() {
        id::SETTINGS => {
            if let Err(e) = open_settings(&app) {
                tracing::error!("cannot open the settings window: {e}");
            }
        }
        id::STATUS => {
            if let Err(e) = open_consent(&app, true) {
                tracing::error!("cannot open the consent window: {e}");
            }
        }
        id::OPEN_VAULT => open_vault(&app),
        id::REVIEW => {
            if let Err(e) = open_review(&app, None) {
                tracing::error!("cannot open the review window: {e}");
            }
        }
        id::START => {
            std::thread::spawn(move || {
                if let Err(e) = engine::start_recording(&app, None, false) {
                    engine::report_error(&app, &e);
                }
            });
        }
        id::STOP => {
            std::thread::spawn(move || {
                if let Err(e) = engine::stop_recording(&app, "You stopped the recording") {
                    engine::report_error(&app, &e);
                }
            });
        }
        id::OPEN_LAST => open_last(&app),
        id::REPROCESS => {
            let state = app.state::<AppState>();
            match state.last_meeting() {
                Some((lm_id, _)) => {
                    let _ = state.jobs.send(Job::Reprocess { lm_id });
                }
                None => engine::report_error(&app, &anyhow::anyhow!("There is no processed meeting yet.")),
            }
        }
        id::QUIT => {
            std::thread::spawn(move || {
                engine::shutdown(&app);
                app.exit(0);
            });
        }
        other => tracing::debug!(id = other, "menu item has no action"),
    }
}

fn open_last(app: &AppHandle) {
    match app.state::<AppState>().last_meeting() {
        Some((_, Some(uri))) => {
            if let Err(e) = app.opener().open_url(&uri, None::<&str>) {
                tracing::error!("cannot open {uri}: {e}");
            }
        }
        _ => engine::report_error(app, &anyhow::anyhow!("There is no meeting note in the vault yet.")),
    }
}

/// Shows a window that exists. `set_focus` alone does nothing for a minimized window.
fn bring_to_front(w: &tauri::WebviewWindow) -> tauri::Result<()> {
    w.unminimize()?;
    w.show()?;
    w.set_focus()
}

/// Shows the settings window. Creates it if it does not exist.
pub fn open_settings(app: &AppHandle) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(SETTINGS_WINDOW) {
        bring_to_front(&w)?;
        return Ok(());
    }
    let builder = WebviewWindowBuilder::new(app, SETTINGS_WINDOW, WebviewUrl::App("settings".into()));
    app_title_bar(builder, 16.0, 15.0)
        .title("LocalMinutes settings")
        // Command + plus, minus, 0: page zoom from 20 % to 1000 % (WCAG 1.4.4, text resize).
        .zoom_hotkeys_enabled(true)
        .inner_size(700.0, 800.0)
        .min_inner_size(520.0, 480.0)
        .center()
        .focused(true)
        .build()?;
    Ok(())
}

/// Hides the grey title bar on macOS. The page draws its own top strip (with
/// `data-tauri-drag-region`) and the window buttons sit in it, `x` and `y`
/// points from the top-left corner. The title stays for the Window menu and
/// Mission Control.
fn app_title_bar<'a, R: tauri::Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    x: f64,
    y: f64,
) -> WebviewWindowBuilder<'a, R, M> {
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(x, y));
    #[cfg(not(target_os = "macos"))]
    let _ = (x, y);
    builder
}

/// Runs `f` on the main thread after the current callback returns.
///
/// Event and plugin callbacks (deep links, notification clicks) run while
/// Tauri holds its listener lock. A window built there waits for the same
/// lock and the app hangs. A short-lived thread puts the work in the queue
/// of the main thread instead.
pub fn on_main_thread_later(app: &AppHandle, f: impl FnOnce(&AppHandle) + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        let h = app.clone();
        if let Err(e) = app.run_on_main_thread(move || f(&h)) {
            tracing::error!("cannot reach the main thread: {e}");
        }
    });
}

/// Shows the main window at a page, for example "models".
pub fn open_review_page(app: &AppHandle, page: &'static str) -> tauri::Result<()> {
    use tauri::Emitter;
    if let Some(w) = app.get_webview_window(REVIEW_WINDOW) {
        bring_to_front(&w)?;
        w.emit(lm_core::types::events::NAVIGATE, page)?;
        return Ok(());
    }
    open_review(app, None)?;
    // A new window loads its page first; then it can follow the event.
    let h = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        if let Some(w) = h.get_webview_window(REVIEW_WINDOW) {
            let _ = w.emit(lm_core::types::events::NAVIGATE, page);
        }
    });
    Ok(())
}

/// Shows the review window (meetings, people, search, ask). With a target, it
/// opens that meeting and plays from that time. Call on the main thread.
pub fn open_review(app: &AppHandle, target: Option<&lm_core::types::OpenMeeting>) -> tauri::Result<()> {
    use tauri::Emitter;
    if let Some(w) = app.get_webview_window(REVIEW_WINDOW) {
        bring_to_front(&w)?;
        if let Some(t) = target {
            w.emit(lm_core::types::events::OPEN_MEETING, t.clone())?;
        }
        return Ok(());
    }
    let path = match target {
        Some(t) => match t.at_ms {
            Some(ms) => format!("meetings/{}?t={ms}", t.lm_id),
            None => format!("meetings/{}?names=1", t.lm_id),
        },
        None => "meetings".into(),
    };
    let builder = WebviewWindowBuilder::new(app, REVIEW_WINDOW, WebviewUrl::App(path.into()));
    app_title_bar(builder, 16.0, 15.0)
        .title("LocalMinutes")
        // Command + plus, minus, 0: page zoom from 20 % to 1000 % (WCAG 1.4.4, text resize).
        .zoom_hotkeys_enabled(true)
        .inner_size(1120.0, 760.0)
        .min_inner_size(760.0, 520.0)
        .center()
        .focused(true)
        .build()?;
    Ok(())
}

const CONSENT_WIDTH: f64 = 384.0;
const CONSENT_HEIGHT: f64 = 136.0;

/// The place of the Record / Skip window: at the top, in the center of the
/// screen that has the pointer. The top right corner belongs to notifications.
fn consent_position(app: &AppHandle) -> Option<(f64, f64)> {
    let primary = app.primary_monitor().ok()??;
    // Tauri gives the pointer in the scale of the main screen.
    let pointer = app.cursor_position().ok()?.to_logical::<f64>(primary.scale_factor());
    let has_pointer = |m: &tauri::Monitor| {
        let at = m.position().to_logical::<f64>(m.scale_factor());
        let size = m.size().to_logical::<f64>(m.scale_factor());
        (at.x..at.x + size.width).contains(&pointer.x) && (at.y..at.y + size.height).contains(&pointer.y)
    };
    let screen = app.available_monitors().ok()?.into_iter().find(has_pointer).unwrap_or(primary);
    let area = screen.work_area();
    let at = area.position.to_logical::<f64>(screen.scale_factor());
    let size = area.size.to_logical::<f64>(screen.scale_factor());
    Some((at.x + (size.width - CONSENT_WIDTH) / 2.0, at.y + 12.0))
}

/// Shows the small Record / Skip window. Call on the main thread.
///
/// `focus` is `false` when the app opens it by itself: the user can be in the
/// middle of a sentence, and a key must not answer the question.
pub fn open_consent(app: &AppHandle, focus: bool) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(CONSENT_WINDOW) {
        return if focus { bring_to_front(&w) } else { Ok(()) };
    }
    let mut builder = WebviewWindowBuilder::new(app, CONSENT_WINDOW, WebviewUrl::App("consent".into()))
        .title("LocalMinutes: record this meeting?")
        .inner_size(CONSENT_WIDTH, CONSENT_HEIGHT)
        .resizable(false)
        // Without these three, macOS shows no window buttons.
        .closable(false)
        .minimizable(false)
        .maximizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        // The first click presses the button, also when another app is active.
        .accept_first_mouse(true)
        .focused(focus);
    #[cfg(target_os = "macos")]
    {
        builder = builder.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    builder = match consent_position(app) {
        Some((x, y)) => builder.position(x, y),
        None => builder.center(),
    };
    builder.build()?;
    Ok(())
}

fn open_vault(app: &AppHandle) {
    let settings = app.state::<AppState>().settings();
    let Some(vault) = settings.vault_dir().filter(|v| v.is_dir()) else {
        tracing::info!("no vault folder set; opening settings");
        let _ = open_settings(app);
        return;
    };
    if let Err(e) = app.opener().open_path(vault.to_string_lossy(), None::<&str>) {
        tracing::error!("cannot open the vault folder: {e}");
    }
}
