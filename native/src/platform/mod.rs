//! Cross-platform capture, clipboard, window-level, focus, and tray facade.

#[cfg(any(target_os = "linux", test))]
pub mod file_uri;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use cpui::raw_window_handle::RawWindowHandle;

use crate::app::locale::DesktopLocale;
use crate::app::session::{CaptureAuthorization, CaptureMode, PreviousAppToken};
use crate::render::frame_image::FrozenFrame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformWindowKind {
    Overlay,
    Pin,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorMetrics {
    pub display_id: u32,
    pub logical_x: f64,
    pub logical_y: f64,
    pub logical_width: f64,
    pub logical_height: f64,
    pub physical_x: i32,
    pub physical_y: i32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub scale: f32,
}

pub enum CaptureAttempt {
    Frame {
        frame: FrozenFrame,
        backend: &'static str,
        fallback_reason: Option<String>,
        scale: f32,
    },
    SystemPickerPng {
        png: Vec<u8>,
        backend: &'static str,
    },
    /// The float button could not be excluded at OS capture time (e.g. window ID
    /// not matched in SCShareableContent, or older Windows). UI should hide it,
    /// wait briefly for compositor commit, and retry with `allow_exclude = false`.
    NeedsFloatHideFallback,
    Cancelled,
    Denied,
    Unsupported,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformTrayEvent {
    Capture,
    OpenScreenRecordingSettings,
    Quit,
}

pub fn capture_mode() -> CaptureMode {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        CaptureMode::Overlay
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        CaptureMode::SystemPicker
    }
}

pub fn preflight_access() -> CaptureAuthorization {
    #[cfg(target_os = "macos")]
    {
        if macos::preflight_access() {
            CaptureAuthorization::Authorized
        } else {
            CaptureAuthorization::NotDeterminedOrDenied
        }
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        CaptureAuthorization::Authorized
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        CaptureAuthorization::Unsupported
    }
}

pub fn request_access() {
    #[cfg(target_os = "macos")]
    macos::request_access();
}

pub fn open_system_settings() {
    #[cfg(target_os = "macos")]
    macos::open_system_settings();
}

pub fn record_previous_app() -> Option<PreviousAppToken> {
    #[cfg(target_os = "macos")]
    {
        Some(PreviousAppToken {
            pid: macos::frontmost_other_app(),
        })
    }
    #[cfg(target_os = "windows")]
    {
        Some(PreviousAppToken {
            hwnd: windows::foreground_window(),
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

pub fn restore_previous_app(token: Option<PreviousAppToken>) {
    let Some(token) = token else {
        return;
    };
    #[cfg(target_os = "macos")]
    if let Some(pid) = token.pid {
        macos::activate_app(pid);
    }
    #[cfg(target_os = "windows")]
    windows::restore_foreground_window(token.hwnd);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = token;
}

pub fn set_dockless_background_mode() {
    #[cfg(target_os = "macos")]
    macos::set_accessory_activation_policy();
}

pub fn configure_window(handle: RawWindowHandle, kind: PlatformWindowKind) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        macos::configure_window(handle, kind)
    }
    #[cfg(target_os = "windows")]
    {
        windows::configure_window(handle, kind)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (handle, kind);
        None
    }
}

pub fn cursor_position_physical_or_logical() -> Option<(f64, f64)> {
    #[cfg(target_os = "macos")]
    {
        macos::cursor_global_points()
    }
    #[cfg(target_os = "windows")]
    {
        windows::cursor_global_pixels().map(|(x, y)| (x as f64, y as f64))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

pub fn capture_under_cursor(excluded_window_ids: &[u32]) -> CaptureAttempt {
    #[cfg(target_os = "macos")]
    {
        macos::capture_display_under_cursor(excluded_window_ids)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = excluded_window_ids;
        windows::capture_cursor_monitor()
    }
    #[cfg(target_os = "linux")]
    {
        let _ = excluded_window_ids;
        let output = capture_temp_path();
        linux::capture_interactive(&output)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = excluded_window_ids;
        CaptureAttempt::Unsupported
    }
}

pub fn copy_image_to_clipboard(
    width: u32,
    height: u32,
    rgba: &[u8],
    png: &[u8],
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let _ = (width, height, rgba);
        macos::copy_png_to_clipboard(png)
    }
    #[cfg(target_os = "windows")]
    {
        windows::copy_rgba_and_png_to_clipboard(width, height, rgba, png)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (width, height, rgba);
        linux::copy_png_linux(png)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (width, height, rgba, png);
        Err("clipboard unsupported on this platform".to_string())
    }
}

pub fn capture_temp_path() -> PathBuf {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("sniply-{}-{millis}.png", std::process::id()))
}

pub fn remove_capture_temp_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub fn collect_capture_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            remove_capture_temp_file(path);
            return Err(error);
        }
    };
    remove_capture_temp_file(path);
    Ok((!bytes.is_empty()).then_some(bytes))
}

pub fn shortcut_display_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⇧⌘A"
    } else {
        "Ctrl+Shift+A"
    }
}

/// Platform tray helper: custom `NSStatusItem` on macOS (left-click triggers
/// capture, right-click opens menu) and `cpui_desktop::Tray` on Windows/Linux.
pub struct PlatformTray {
    #[cfg(target_os = "macos")]
    inner: macos::MacTray,
    #[cfg(not(target_os = "macos"))]
    inner: cpui_desktop::Tray,
}

impl PlatformTray {
    pub fn install(waker: cpui::Waker, locale: DesktopLocale) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            let inner = macos::MacTray::new(waker, locale)?;
            Ok(Self { inner })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let icon = make_tray_rgba_bitmap();
            let tray =
                cpui_desktop::Tray::new("app.sniply.desktop", &icon).map_err(|e| e.to_string())?;
            tray.wake_with(waker);
            tray.set_tooltip("Sniply");
            tray.set_menu(&build_cpui_tray_menu(locale));
            Ok(Self { inner: tray })
        }
    }

    pub fn update_menu(&self, locale: DesktopLocale) {
        #[cfg(target_os = "macos")]
        self.inner.update_menu(locale);
        #[cfg(not(target_os = "macos"))]
        self.inner.set_menu(&build_cpui_tray_menu(locale));
    }

    pub fn drain_events(&self) -> Vec<PlatformTrayEvent> {
        #[cfg(target_os = "macos")]
        {
            self.inner.drain_events()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inner
                .events()
                .filter_map(|ev| match ev {
                    cpui_desktop::TrayEvent::Clicked => Some(PlatformTrayEvent::Capture),
                    cpui_desktop::TrayEvent::Menu(id) => match id.as_str() {
                        "capture" => Some(PlatformTrayEvent::Capture),
                        "quit" => Some(PlatformTrayEvent::Quit),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn build_cpui_tray_menu(locale: DesktopLocale) -> cpui_desktop::TrayMenu {
    use cpui_desktop::{TrayItem, TrayMenu};
    TrayMenu::new()
        .item(TrayItem::new(
            "capture",
            locale.tray_capture(shortcut_display_label()),
        ))
        .separator()
        .item(TrayItem::new("quit", locale.tray_quit()))
}

/// Crisp 32x32 viewfinder tray icon (black + alpha so macOS template mode tints it).
pub fn make_tray_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; size as usize * size as usize * 4];
    let s = size as i32;
    let pad = (s * 4) / 32;
    let thick = (s * 3) / 32;
    let arm = (s * 8) / 32;

    let mut set_px = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && x < s && y < s {
            let idx = (y as usize * size as usize + x as usize) * 4;
            rgba[idx] = 0;
            rgba[idx + 1] = 0;
            rgba[idx + 2] = 0;
            rgba[idx + 3] = 255;
        }
    };

    for y in pad..(s - pad) {
        for x in pad..(s - pad) {
            let near_left = x < pad + thick;
            let near_right = x >= s - pad - thick;
            let near_top = y < pad + thick;
            let near_bottom = y >= s - pad - thick;
            let in_h_arm = x < pad + arm || x >= s - pad - arm;
            let in_v_arm = y < pad + arm || y >= s - pad - arm;
            if ((near_top || near_bottom) && in_h_arm) || ((near_left || near_right) && in_v_arm) {
                set_px(x, y);
            }
        }
    }
    // Center dot/crosshair
    let c0 = s / 2 - thick / 2;
    let c1 = c0 + thick;
    for y in c0..c1 {
        for x in c0..c1 {
            set_px(x, y);
        }
    }
    rgba
}

#[cfg(not(target_os = "macos"))]
fn make_tray_rgba_bitmap() -> cpui::Bitmap {
    cpui::Bitmap::from_rgba(32, 32, make_tray_icon_rgba(32)).expect("32x32 icon matches size")
}
