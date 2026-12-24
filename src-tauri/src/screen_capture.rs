//! Silent screen capture on the machine in front of the user.
//!
//! macOS and Windows take a capture of the monitor under the pointer and open a
//! QQ-style overlay on it (`overlay.rs`): pick a region, annotate, finish, and
//! the PNG is on the clipboard. Linux keeps the desktop portal's own region
//! picker and copies the result to the clipboard.
//!
//! The app is tray-resident: captures start from the tray or the global
//! shortcut, so nothing here waits for a window to exist.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, State};

use store::CaptureStore;

mod capture_flow;
#[cfg(any(target_os = "linux", test))]
mod file_uri;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod overlay;
pub(crate) mod pin;
#[cfg(any(target_os = "windows", test))]
mod raster;
pub(crate) mod shortcut;
mod store;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) mod windows_clipboard;

/// Lets the desktop's own picker come up before it grabs the screen.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const WINDOW_SETTLE_DELAY: Duration = Duration::from_millis(200);

pub(crate) const ERROR_BUSY: &str = "SCREEN_CAPTURE_BUSY";
pub(crate) const ERROR_DENIED: &str = "SCREEN_CAPTURE_DENIED";
pub(crate) const ERROR_UNSUPPORTED: &str = "SCREEN_CAPTURE_UNSUPPORTED";
pub(crate) const ERROR_FAILED: &str = "SCREEN_CAPTURE_FAILED";
pub(crate) const ERROR_NOT_FOUND: &str = "SCREEN_CAPTURE_NOT_FOUND";

#[derive(Default)]
pub(crate) struct ScreenCaptureState {
    busy: AtomicBool,
    store: CaptureStore,
    overlay: overlay::OverlaySlot,
    pins: pin::PinStore,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ScreenCaptureMode {
    /// Our own full-screen overlay picks the region and annotates.
    Overlay,
    /// The OS picks the region; the image comes straight back.
    SystemPicker,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScreenCaptureCapabilities {
    supported: bool,
    mode: ScreenCaptureMode,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ScreenCaptureAuthorization {
    Authorized,
    /// macOS preflight cannot tell "never asked" from "denied".
    NotDeterminedOrDenied,
    /// Built only on platforms without capture support.
    #[cfg_attr(
        any(target_os = "macos", target_os = "windows", target_os = "linux"),
        allow(dead_code)
    )]
    Unsupported,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum ScreenCaptureOutcome {
    Captured {
        /// Set when a window should read the image back for editing.
        id: Option<String>,
        width: u32,
        height: u32,
        #[serde(rename = "byteLength")]
        byte_length: usize,
        /// The overlay already annotated it.
        annotated: bool,
        /// The finished image is on the system clipboard.
        copied: bool,
    },
    Cancelled,
    Failed {
        code: String,
    },
}

/// Why a platform capture produced no image (cancel is `Ok(None)`, not an error).
enum CaptureError {
    /// No capture backend on this machine (e.g. Linux without a portal or tool).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Unsupported,
    Failed(String),
}

fn failed(code: &str) -> ScreenCaptureOutcome {
    ScreenCaptureOutcome::Failed {
        code: code.to_string(),
    }
}

#[tauri::command]
pub(crate) fn screen_capture_capabilities() -> ScreenCaptureCapabilities {
    ScreenCaptureCapabilities {
        supported: cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux")),
        mode: if cfg!(target_os = "linux") {
            ScreenCaptureMode::SystemPicker
        } else {
            ScreenCaptureMode::Overlay
        },
    }
}

#[tauri::command]
pub(crate) fn screen_capture_authorization_status() -> ScreenCaptureAuthorization {
    authorization_status()
}

#[tauri::command]
pub(crate) fn screen_capture_request_authorization() -> ScreenCaptureAuthorization {
    #[cfg(target_os = "macos")]
    {
        macos::request_access();
    }
    authorization_status()
}

#[tauri::command]
pub(crate) fn screen_capture_open_system_settings() {
    #[cfg(target_os = "macos")]
    {
        macos::open_system_settings();
    }
}

#[cfg(target_os = "macos")]
static PERMISSION_PROMPTED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
fn mark_permission_prompted(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

/// Requests the macOS Screen Recording prompt once per process, only after a
/// user-triggered capture was denied. Never called during startup.
#[cfg(target_os = "macos")]
pub(crate) fn request_capture_authorization_once(app: &AppHandle) {
    if mark_permission_prompted(&PERMISSION_PROMPTED) {
        let _ = app.run_on_main_thread(|| {
            let _ = screen_capture_request_authorization();
        });
    }
}

/// macOS applies a new Screen Recording grant only after relaunch.
#[tauri::command]
pub(crate) fn screen_capture_restart_app(app: AppHandle) {
    app.request_restart();
}

#[tauri::command]
pub(crate) async fn screen_capture_read(
    id: String,
    state: State<'_, ScreenCaptureState>,
) -> Result<tauri::ipc::Response, String> {
    state
        .store
        .take(&id)
        .map(tauri::ipc::Response::new)
        .ok_or_else(|| ERROR_NOT_FOUND.to_string())
}

fn authorization_status() -> ScreenCaptureAuthorization {
    #[cfg(target_os = "macos")]
    {
        if macos::preflight_access() {
            ScreenCaptureAuthorization::Authorized
        } else {
            ScreenCaptureAuthorization::NotDeterminedOrDenied
        }
    }
    // No capture grant exists on Windows or for the Linux portal / tools.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        ScreenCaptureAuthorization::Authorized
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        ScreenCaptureAuthorization::Unsupported
    }
}

/// Runs one capture end to end. Concurrent requests are rejected rather than
/// queued: a second overlay on top of the first has no sensible meaning.
pub(crate) async fn take(
    app: &AppHandle,
    state: &ScreenCaptureState,
) -> ScreenCaptureOutcome {
    if state.busy.swap(true, Ordering::SeqCst) {
        return failed(ERROR_BUSY);
    }
    let outcome = take_inner(app, state).await;
    state.busy.store(false, Ordering::SeqCst);
    outcome
}

async fn take_inner(app: &AppHandle, state: &ScreenCaptureState) -> ScreenCaptureOutcome {
    match authorization_status() {
        ScreenCaptureAuthorization::Authorized => {}
        // Without the grant macOS hands back a wallpaper-only image.
        ScreenCaptureAuthorization::NotDeterminedOrDenied => return failed(ERROR_DENIED),
        ScreenCaptureAuthorization::Unsupported => return failed(ERROR_UNSUPPORTED),
    }

    // The overlay takes focus; once the capture is done the user belongs back
    // in whatever app they came from. A tray-resident tool never raises itself.
    let previous = capture_flow::PreviousApp::record();
    let outcome = capture_flow::capture_and_finish(app, state).await;
    previous.reactivate();
    outcome
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn capture_temp_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "piwin-shotmark-{}-{}.png",
        std::process::id(),
        unix_millis()
    ))
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn remove_capture_temp_file(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("[shotmark] screen capture temp file not removed: {error}");
        }
    }
}

/// The capture tool writes no file when the user cancels, so presence of a
/// non-empty file is the success signal (exit codes are not relied on).
/// The temp file is always removed.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn collect_capture_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            remove_capture_temp_file(path);
            return Err(error);
        }
    };
    remove_capture_temp_file(path);
    Ok(if bytes.is_empty() { None } else { Some(bytes) })
}

/// Width and height from the PNG IHDR chunk.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes
    }

    fn scratch_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("shotmark-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn missing_or_empty_file_means_cancelled() {
        let missing = scratch_path("missing.png");
        assert_eq!(collect_capture_file(&missing).unwrap(), None);

        let empty = scratch_path("empty.png");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(collect_capture_file(&empty).unwrap(), None);
        assert!(!empty.exists());
    }

    #[test]
    fn captured_file_is_read_then_removed() {
        let path = scratch_path("shot.png");
        std::fs::write(&path, png_header(10, 20)).unwrap();
        let bytes = collect_capture_file(&path).unwrap().unwrap();
        assert_eq!(png_dimensions(&bytes), Some((10, 20)));
        assert!(!path.exists());
    }

    #[test]
    fn rejects_non_png_bytes() {
        assert_eq!(png_dimensions(b"not a png at all, definitely not"), None);
        assert_eq!(png_dimensions(&png_header(0, 20)), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn permission_prompt_gate_is_once_per_process() {
        let prompted = AtomicBool::new(false);
        assert!(mark_permission_prompted(&prompted));
        assert!(!mark_permission_prompted(&prompted));
    }

    #[test]
    fn outcome_serializes_to_the_frontend_shape() {
        let captured = serde_json::to_value(ScreenCaptureOutcome::Captured {
            id: None,
            width: 3,
            height: 4,
            byte_length: 5,
            annotated: true,
            copied: true,
        })
        .unwrap();
        assert_eq!(
            captured,
            serde_json::json!({
                "status": "captured",
                "id": null,
                "width": 3,
                "height": 4,
                "byteLength": 5,
                "annotated": true,
                "copied": true
            })
        );
        assert_eq!(
            serde_json::to_value(ScreenCaptureOutcome::Cancelled).unwrap(),
            serde_json::json!({ "status": "cancelled" })
        );
        assert_eq!(
            serde_json::to_value(ScreenCaptureAuthorization::NotDeterminedOrDenied).unwrap(),
            serde_json::json!("not-determined-or-denied")
        );
        assert_eq!(
            serde_json::to_value(screen_capture_capabilities()).unwrap()["mode"],
            serde_json::json!(if cfg!(target_os = "linux") { "system-picker" } else { "overlay" })
        );
    }
}
