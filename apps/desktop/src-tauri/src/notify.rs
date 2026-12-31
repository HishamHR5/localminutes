//! System notifications. A click on a notification with a link opens it
//! (for example the meeting note in Obsidian, section 8 step 11).

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

/// Key in the notification's `extra` data.
const LINK: &str = "link";
/// Value of `LINK` that opens the consent window.
pub const CONSENT_LINK: &str = "localminutes:consent";
/// Value of `LINK` that opens the Models page of the main window.
pub const MODELS_LINK: &str = "localminutes:models";

/// Registers the click handler. Call once at startup.
pub fn init(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.notification().on_action(move |a| {
        if a.action_id() != "tap" {
            return;
        }
        let Some(link) = a.notification().and_then(|n| n.extra().get(LINK)).and_then(|v| v.as_str()) else {
            return;
        };
        if link == MODELS_LINK {
            crate::tray::on_main_thread_later(&handle, |app| {
                if let Err(e) = crate::tray::open_review_page(app, "models") {
                    tracing::error!("cannot open the Models page: {e}");
                }
            });
        } else if link == CONSENT_LINK {
            crate::tray::on_main_thread_later(&handle, |app| {
                if let Err(e) = crate::tray::open_consent(app, true) {
                    tracing::error!("cannot open the consent window: {e}");
                }
            });
        } else if link.starts_with("localminutes://") {
            // For example "name the voices": open the meeting in the app.
            match tauri::Url::parse(link) {
                Ok(url) => crate::review::handle_url(&handle, &url),
                Err(e) => tracing::error!("bad link {link}: {e}"),
            }
        } else if let Err(e) = crate::review::open_note_link(&handle, link) {
            tracing::error!("cannot open {link}: {e}");
        }
    });
}

pub fn show(app: &AppHandle, title: &str, body: &str, link: Option<String>) {
    let mut n = app.notification().builder().title(title).body(body);
    if let Some(l) = link {
        n = n.extra(LINK, l);
    }
    if let Err(e) = n.show() {
        tracing::warn!("cannot show a notification: {e}");
    }
}
