//! LocalMinutes tray app.

mod commands;
mod engine;
mod jobs;
mod models;
mod notify;
mod review;
mod state;
mod tray;
mod vaultsync;

use lm_core::AppPaths;
use tauri::{Manager, RunEvent};

use crate::state::AppState;

pub fn run() {
    let paths = match AppPaths::resolve() {
        Ok(p) => p,
        Err(e) => fatal(&format!("cannot find the data folder: {e:#}")),
    };
    let (settings, created) = match lm_core::bootstrap(&paths) {
        Ok(v) => v,
        Err(e) => fatal(&format!("cannot set up {}: {e:#}", paths.root.display())),
    };
    // Keep the guard alive for the whole process so the last log lines are written.
    let _log_guard = match lm_core::logging::init(&paths, "app", cfg!(debug_assertions)) {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("logging is off: {e:#}");
            None
        }
    };
    tracing::info!(version = env!("CARGO_PKG_VERSION"), root = %paths.root.display(), "starting");
    // `--settings` opens the settings window at start (also: open -a LocalMinutes --args --settings).
    let first_start = created || settings.needs_setup() || std::env::args().any(|a| a == "--settings");
    let (jobs_tx, jobs_rx) = std::sync::mpsc::channel();

    let app = tauri::Builder::default()
        // Must be the first plugin: a second start of the app only shows the
        // window of the copy that runs (local Unix socket, no network).
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tracing::info!("the app was opened again");
            tray::on_main_thread_later(app, show_main_window);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_deep_link::init())
        .manage(AppState::new(paths, settings, jobs_tx))
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::set_settings,
            commands::start_recording,
            commands::stop_recording,
            commands::get_consent,
            commands::answer_consent,
            commands::reprocess_meeting,
            models::list_speech_models,
            models::download_speech_model,
            models::delete_speech_model,
            models::delete_speech_shared_parts,
            models::select_speech_model,
            models::list_summary_models,
            models::download_summary_model,
            models::delete_summary_model,
            models::select_summary_model,
            models::open_own_models_folder,
            models::current_download,
            models::cancel_download,
            models::open_models_page,
            commands::rebuild_index,
            commands::open_in_obsidian,
            commands::create_notes_folder,
            commands::open_settings_window,
            review::list_meetings,
            review::get_meeting,
            review::delete_meeting,
            review::rename_meeting,
            review::get_transcript,
            review::get_voice_audio,
            review::list_people,
            review::rename_person,
            review::merge_people,
            review::search,
            review::list_action_items,
            review::set_action_done,
            review::edit_action,
            review::delete_action,
            review::restore_action,
            review::ask,
            review::save_answer,
            review::open_obsidian_link,
            review::open_review_window,
        ])
        .setup(move |app| {
            // A normal app: a Dock icon and an app menu, plus the menu-bar icon.
            // A click on the Dock icon shows the main window (RunEvent::Reopen).
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Regular);
            let handle = app.handle().clone();
            tray::build(&handle)?;
            notify::init(&handle);
            vaultsync::restart(&handle);
            {
                // `localminutes://open?meeting=…&t=…` links from the transcript notes.
                use tauri_plugin_deep_link::DeepLinkExt;
                let h = handle.clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        review::handle_url(&h, &url);
                    }
                });
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    for url in urls {
                        review::handle_url(&handle, &url);
                    }
                }
            }
            let h = handle.clone();
            std::thread::Builder::new().name("jobs".into()).spawn(move || jobs::run_worker(h, jobs_rx))?;
            jobs::start_background(&handle);
            let h = handle.clone();
            std::thread::Builder::new().name("detect".into()).spawn(move || engine::detection_loop(h))?;
            let h = handle.clone();
            std::thread::Builder::new().name("ticker".into()).spawn(move || engine::ticker(h))?;
            // No model is downloaded at the first start. Tell the user once
            // per start when a speech or summary model is missing.
            let h = handle.clone();
            std::thread::Builder::new().name("model-check".into()).spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(4));
                models::notify_if_missing(&h);
            })?;
            if first_start {
                tray::open_settings(&handle)?;
            } else {
                // The user opened the app: show the main window (meetings,
                // Start and Stop). The app keeps running in the menu bar.
                show_main_window(&handle);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| fatal(&format!("cannot start the app: {e}")));

    app.run(|app, event| {
        // Closing a window must not quit the tray app.
        // `code` is `None` when the exit comes from the last window closing,
        // and `Some` when the user chooses Quit (`app.exit(0)`).
        if let RunEvent::ExitRequested { api, code: None, .. } = &event {
            api.prevent_exit();
        }
        // A click on the app in Finder or Launchpad while it runs.
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            show_main_window(app);
            return;
        }
        if let RunEvent::Exit = event {
            // A Cmd-Q or a system shutdown: finish the audio files first.
            if app.state::<AppState>().is_recording() {
                engine::shutdown(app);
            }
            // A helper that works now stops too: its guard sees that the app ended.
            lm_llm::stop_all();
            tracing::info!("exit");
        }
    });
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Err(e) = tray::open_review(app, None) {
        tracing::error!("cannot open the main window: {e}");
    }
}

fn fatal(msg: &str) -> ! {
    eprintln!("LocalMinutes: {msg}");
    tracing::error!("{msg}");
    std::process::exit(1);
}
