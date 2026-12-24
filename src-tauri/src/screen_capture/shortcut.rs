//! System-wide screenshot shortcut: ⇧⌘A on macOS, Ctrl+Shift+A elsewhere.
//!
//! The app is tray-resident, so there is no window to forward the key press to:
//! the capture starts right here. When registration fails (another app holds
//! the chord, or a Wayland session without X11 grabs), the tray menu still
//! starts the same flow.

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use super::{take, ScreenCaptureOutcome, ScreenCaptureState};

fn capture_shortcut_for(apple: bool) -> (Shortcut, &'static str) {
    if apple {
        (
            Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::KeyA),
            "⇧⌘A",
        )
    } else {
        (
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyA),
            "Ctrl+Shift+A",
        )
    }
}

pub(crate) fn capture_shortcut() -> (Shortcut, &'static str) {
    capture_shortcut_for(cfg!(target_os = "macos"))
}

pub(crate) fn install(app: &AppHandle) {
    let (shortcut, _) = capture_shortcut();
    let registered = app
        .global_shortcut()
        .on_shortcut(shortcut, |app, _shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            spawn_capture(app);
        });
    if let Err(error) = registered {
        eprintln!("[shotmark] global screenshot shortcut unavailable, tray only: {error}");
    }
}

/// Starts one capture off the UI thread; the tray shares this path.
pub(crate) fn spawn_capture(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<ScreenCaptureState>();
        match take(&app, &state).await {
            ScreenCaptureOutcome::Failed { code } => {
                #[cfg(target_os = "macos")]
                if code == super::ERROR_DENIED {
                    super::request_capture_authorization_once(&app);
                }
                eprintln!("[shotmark] capture failed: {code}");
            }
            ScreenCaptureOutcome::Captured { copied: false, .. } => {
                eprintln!("[shotmark] capture finished but nothing reached the clipboard");
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_matches_display_for_both_platforms() {
        let (mac, mac_label) = capture_shortcut_for(true);
        assert_eq!(mac_label, "⇧⌘A");
        assert_eq!(mac.mods, Modifiers::SUPER | Modifiers::SHIFT);
        assert_eq!(mac.key, Code::KeyA);

        let (pc, pc_label) = capture_shortcut_for(false);
        assert_eq!(pc_label, "Ctrl+Shift+A");
        assert_eq!(pc.mods, Modifiers::CONTROL | Modifiers::SHIFT);
        assert_eq!(pc.key, Code::KeyA);
    }
}
