//! Single CPUI `App` controller hosting tray, global shortcuts, capture
//! overlay, and independent pin windows.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::{App, AppControl, Bitmap, Frame, Options, Rect, Shortcut, Ui, Waker, Window};
use cpui_desktop::{Event as HotkeyEvent, GlobalShortcuts};

use crate::app::diagnostics::CaptureEntry;
use crate::app::locale::{load_locale, DesktopLocale};
use crate::app::session::{
    clamp_pin_origin, fit_pin_physical, CaptureAuthorization, CaptureController, CaptureMode,
    FinishAction, PinEntry, PinRegistry, MAX_PIN_MONITOR_FRACTION, OVERLAY_READY_TIMEOUT,
};
use crate::editor::model::{AnnotationHistory, ImageRect};
use crate::platform::{
    self, capture_mode, capture_under_cursor, copy_image_to_clipboard, preflight_access,
    record_previous_app, restore_previous_app, CaptureAttempt, PlatformTray, PlatformTrayEvent,
};
use crate::render::canvas::export_annotated_rgba;
use crate::render::frame_image::{encode_rgba_png, WindowBounds};
use crate::ui::overlay_window::{OverlayEditorState, OverlayUiAction, TAG_OVERLAY_STAGE};
use crate::ui::pin_window::render_pin_ui;

const APP_ID: &str = "app.sniply.desktop";

fn overlay_window() -> Window {
    Window::named("overlay")
}

fn pin_window(id: u64) -> Window {
    Window::named(("pin", id))
}

enum WorkerEvent {
    CaptureResult {
        session_id: u64,
        attempt: CaptureAttempt,
    },
    ExportResult {
        session_id: u64,
        action: FinishAction,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        clipboard_result: Result<(), String>,
        t9: Instant,
        t10: Instant,
    },
    ExportFailed {
        session_id: u64,
        error: String,
    },
    TimeoutCheck,
}

pub struct ShotmarkApp {
    locale: DesktopLocale,
    tray: Option<PlatformTray>,
    shortcuts: Option<GlobalShortcuts>,
    initialized: bool,
    controller: CaptureController,
    overlay: Option<OverlayEditorState>,
    pins: PinRegistry,
    pin_configured: HashSet<u64>,
    pin_windows_to_open: Vec<u64>,
    pin_windows_to_close: Vec<u64>,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
    waker: Option<Waker>,
}

impl Default for ShotmarkApp {
    fn default() -> Self {
        Self::new()
    }
}

impl ShotmarkApp {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            locale: load_locale(),
            tray: None,
            shortcuts: None,
            initialized: false,
            controller: CaptureController::new(),
            overlay: None,
            pins: PinRegistry::default(),
            pin_configured: HashSet::new(),
            pin_windows_to_open: Vec::new(),
            pin_windows_to_close: Vec::new(),
            tx,
            rx,
            waker: None,
        }
    }

    fn start_capture(&mut self, entry: CaptureEntry, app: Option<&mut AppControl<'_>>) {
        let t0 = Instant::now();
        let prev = record_previous_app();
        let Ok(session_id) = self.controller.try_begin(entry, t0, false, prev) else {
            eprintln!("[shotmark] capture skipped: SCREEN_CAPTURE_BUSY");
            return;
        };

        match preflight_access() {
            CaptureAuthorization::Authorized => {}
            CaptureAuthorization::NotDeterminedOrDenied => {
                if !self.controller.permission_prompted_once {
                    self.controller.permission_prompted_once = true;
                    platform::request_access();
                }
                self.cleanup_session(session_id, "denied", false, app);
                return;
            }
            CaptureAuthorization::Unsupported => {
                self.cleanup_session(session_id, "unsupported", false, app);
                return;
            }
        }

        let is_picker = capture_mode() == CaptureMode::SystemPicker;
        if !self.controller.mark_capturing(session_id, is_picker) {
            return;
        }

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let attempt = capture_under_cursor(&[]);
            let _ = tx.send(WorkerEvent::CaptureResult {
                session_id,
                attempt,
            });
            if let Some(w) = waker {
                w.wake();
            }
        });
    }

    fn handle_capture_result(
        &mut self,
        session_id: u64,
        attempt: CaptureAttempt,
        app: &mut AppControl<'_>,
    ) {
        if self.controller.active_session_id() != Some(session_id) {
            return;
        }

        match attempt {
            CaptureAttempt::NeedsFloatHideFallback => {
                // No floating window exists; retry immediately without exclusions.
                let tx = self.tx.clone();
                let waker = app.waker();
                std::thread::spawn(move || {
                    let attempt = capture_under_cursor(&[]);
                    let _ = tx.send(WorkerEvent::CaptureResult {
                        session_id,
                        attempt,
                    });
                    waker.wake();
                });
            }
            CaptureAttempt::Frame {
                frame,
                backend,
                fallback_reason,
                scale,
            } => {
                let bounds = frame.bounds;
                let frame = Arc::new(frame);
                if !self.controller.on_frame_ready(
                    session_id,
                    Arc::clone(&frame),
                    backend,
                    fallback_reason,
                    scale,
                ) {
                    return;
                }
                self.overlay = Some(OverlayEditorState::new(session_id, frame));

                let (px, py, pw, ph) = match bounds {
                    WindowBounds::Logical {
                        x,
                        y,
                        width,
                        height,
                    } => (x as f32, y as f32, width as f32, height as f32),
                    WindowBounds::Physical {
                        x,
                        y,
                        width,
                        height,
                    } => (x as f32, y as f32, width as f32, height as f32),
                };

                app.open_window(
                    overlay_window(),
                    Options::new("Sniply")
                        .decorations(false)
                        .transparent(true)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .resizable(false)
                        .focused(true)
                        .position(px, py)
                        .size(pw, ph),
                );

                // Schedule 8s overlay loading timeout wakeup
                let tx = self.tx.clone();
                let waker = app.waker();
                std::thread::spawn(move || {
                    std::thread::sleep(OVERLAY_READY_TIMEOUT + Duration::from_millis(50));
                    let _ = tx.send(WorkerEvent::TimeoutCheck);
                    waker.wake();
                });
            }
            CaptureAttempt::SystemPickerPng { png, backend } => {
                if let Some(session) = self.controller.active_mut() {
                    session.backend = backend;
                    session.timeline.t4 = Some(Instant::now());
                    session.timeline.t8 = Some(Instant::now());
                    session.timeline.t9 = Some(Instant::now());
                }
                let copy = copy_image_to_clipboard(0, 0, &[], &png);
                if let Err(err) = &copy {
                    eprintln!("[shotmark] Linux clipboard failed: {err}");
                }
                if let Some(session) = self.controller.active_mut() {
                    session.timeline.t10 = Some(Instant::now());
                }
                self.cleanup_session(
                    session_id,
                    if copy.is_ok() {
                        "captured"
                    } else {
                        "copied_false"
                    },
                    false,
                    Some(app),
                );
            }
            CaptureAttempt::Cancelled => {
                self.cleanup_session(session_id, "cancelled", true, Some(app));
            }
            CaptureAttempt::Denied => {
                if !self.controller.permission_prompted_once {
                    self.controller.permission_prompted_once = true;
                    platform::request_access();
                }
                self.cleanup_session(session_id, "denied", false, Some(app));
            }
            CaptureAttempt::Unsupported => {
                self.cleanup_session(session_id, "unsupported", true, Some(app));
            }
            CaptureAttempt::Failed(err) => {
                eprintln!("[shotmark] capture failed: {err}");
                self.cleanup_session(session_id, "failed", true, Some(app));
            }
        }
    }

    fn begin_export(
        &mut self,
        session_id: u64,
        action: FinishAction,
        selection: ImageRect,
        history: AnnotationHistory,
    ) {
        if !self.controller.try_begin_export(session_id) {
            return;
        }
        let Some(overlay) = self.overlay.as_ref() else {
            return;
        };
        let frame = Arc::clone(&overlay.frame);
        let mosaic_grid = overlay.mosaic_grid.clone();
        let tx = self.tx.clone();
        let waker = self.waker.clone();

        std::thread::spawn(move || {
            let exported =
                export_annotated_rgba(&frame, &history.present, selection, mosaic_grid.as_ref());
            drop(frame);
            drop(mosaic_grid);

            match exported {
                Ok((width, height, rgba)) => {
                    let png = match encode_rgba_png(width, height, &rgba) {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            let _ = tx.send(WorkerEvent::ExportFailed {
                                session_id,
                                error: err,
                            });
                            if let Some(w) = waker {
                                w.wake();
                            }
                            return;
                        }
                    };
                    let t9 = Instant::now();
                    let clipboard_result = copy_image_to_clipboard(width, height, &rgba, &png);
                    let t10 = Instant::now();
                    let _ = tx.send(WorkerEvent::ExportResult {
                        session_id,
                        action,
                        width,
                        height,
                        rgba,
                        clipboard_result,
                        t9,
                        t10,
                    });
                }
                Err(error) => {
                    let _ = tx.send(WorkerEvent::ExportFailed { session_id, error });
                }
            }
            if let Some(w) = waker {
                w.wake();
            }
        });
    }

    fn cleanup_session(
        &mut self,
        session_id: u64,
        result_label: &'static str,
        restore_focus: bool,
        app: Option<&mut AppControl<'_>>,
    ) {
        let Some((_restore_float, prev_app)) = self.controller.finish_and_cleanup(
            session_id,
            result_label,
            self.pins.len(),
            restore_focus,
        ) else {
            return;
        };

        self.overlay = None;
        if let Some(ctrl) = app {
            ctrl.close_window(overlay_window());
        }
        restore_previous_app(prev_app);
    }

    fn spawn_pin_from_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        let (mon_x, mon_y, mon_w, mon_h, scale) = match self
            .overlay
            .as_ref()
            .map(|o| (o.frame.bounds, o.frame.pixel_width, o.frame.pixel_height))
        {
            Some((
                WindowBounds::Logical {
                    x,
                    y,
                    width: lw,
                    height: lh,
                },
                pw,
                _,
            )) => {
                let s = if lw > 0.0 { pw as f64 / lw } else { 1.0 };
                (
                    (x * s).round() as i32,
                    (y * s).round() as i32,
                    pw,
                    (lh * s).round() as u32,
                    s,
                )
            }
            Some((
                WindowBounds::Physical {
                    x,
                    y,
                    width: pw,
                    height: ph,
                },
                _,
                _,
            )) => (x, y, pw, ph, 1.0),
            None => (0, 0, 1280, 800, 1.0),
        };

        let max_w = ((mon_w as f64) * MAX_PIN_MONITOR_FRACTION).round() as u32;
        let max_h = ((mon_h as f64) * MAX_PIN_MONITOR_FRACTION).round() as u32;
        let (pin_pw, pin_ph) = fit_pin_physical(width, height, max_w, max_h);

        let display_rgba = if (pin_pw, pin_ph) == (width, height) {
            rgba
        } else {
            let full = Bitmap::from_rgba(width, height, rgba);
            match full {
                Some(bmp) => downsample_rgba(bmp.rgba(), width, height, pin_pw, pin_ph),
                None => return,
            }
        };

        let Some(bitmap) = Bitmap::from_rgba(pin_pw, pin_ph, display_rgba) else {
            return;
        };

        let cursor_phys = platform::cursor_position_physical_or_logical().map(|(cx, cy)| {
            if cfg!(target_os = "macos") {
                ((cx * scale).round() as i32, (cy * scale).round() as i32)
            } else {
                (cx.round() as i32, cy.round() as i32)
            }
        });
        let (ox, oy) = clamp_pin_origin(mon_x, mon_y, mon_w, mon_h, pin_pw, pin_ph, cursor_phys);

        let logical_w = (pin_pw as f64 / scale).max(1.0) as f32;
        let logical_h = (pin_ph as f64 / scale).max(1.0) as f32;
        let pos_x = (ox as f64 / scale) as f32;
        let pos_y = (oy as f64 / scale) as f32;

        let id = self.pins.allocate_id();
        let evict = self.pins.insert(PinEntry {
            id,
            bitmap,
            logical_width: logical_w,
            logical_height: logical_h,
            position: (pos_x, pos_y),
            hovered: false,
        });
        self.pin_windows_to_open.push(id);
        if let Some(old_id) = evict {
            self.pins.remove(old_id);
            self.pin_configured.remove(&old_id);
            self.pin_windows_to_close.push(old_id);
        }
    }
}

impl App for ShotmarkApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        self.waker = Some(app.waker());

        if !self.initialized {
            self.initialized = true;
            platform::set_dockless_background_mode();

            match PlatformTray::install(app.waker(), self.locale) {
                Ok(tray) => self.tray = Some(tray),
                Err(err) => eprintln!("[shotmark] tray unavailable: {err}"),
            }

            match GlobalShortcuts::new(APP_ID) {
                Ok(shortcuts) => {
                    shortcuts.wake_with(app.waker());
                    if let Some(chord) = Shortcut::parse("mod-shift-a") {
                        if let Err(err) = shortcuts.register(chord, "Take a screenshot") {
                            eprintln!("[shotmark] global shortcut unavailable ({chord}): {err}");
                        }
                    }
                    self.shortcuts = Some(shortcuts);
                }
                Err(err) => eprintln!("[shotmark] global shortcuts unavailable: {err}"),
            }
        }

        // 1. Drain tray events
        if let Some(tray) = self.tray.as_ref() {
            for ev in tray.drain_events() {
                match ev {
                    PlatformTrayEvent::Capture => {
                        self.start_capture(CaptureEntry::Tray, Some(app));
                    }
                    PlatformTrayEvent::OpenScreenRecordingSettings => {
                        platform::open_system_settings();
                    }
                    PlatformTrayEvent::Quit => {
                        if let Some(sid) = self.controller.active_session_id() {
                            self.cleanup_session(sid, "quit", false, Some(app));
                        }
                        app.quit();
                        return;
                    }
                }
            }
        }

        // 2. Drain global shortcut events
        let mut shortcut_trigger = false;
        if let Some(shortcuts) = self.shortcuts.as_ref() {
            for ev in shortcuts.events() {
                match ev {
                    HotkeyEvent::Pressed(_) => shortcut_trigger = true,
                    HotkeyEvent::Rejected(s) => {
                        eprintln!("[shotmark] global shortcut rejected by system: {s}");
                    }
                    _ => {}
                }
            }
        }
        if shortcut_trigger {
            self.start_capture(CaptureEntry::Shortcut, Some(app));
        }

        // 3. Drain worker results
        let events: Vec<WorkerEvent> = self.rx.try_iter().collect();
        for ev in events {
            match ev {
                WorkerEvent::CaptureResult {
                    session_id,
                    attempt,
                } => {
                    self.handle_capture_result(session_id, attempt, app);
                }
                WorkerEvent::ExportResult {
                    session_id,
                    action,
                    width,
                    height,
                    rgba,
                    clipboard_result,
                    t9,
                    t10,
                } => {
                    if self.controller.active_session_id() != Some(session_id) {
                        continue;
                    }
                    if let Some(session) = self.controller.active_mut() {
                        session.timeline.t9 = Some(t9);
                        session.timeline.t10 = Some(t10);
                    }
                    if let Err(err) = &clipboard_result {
                        eprintln!("[shotmark] clipboard copy failed: {err}");
                    }
                    if action == FinishAction::CopyAndPin {
                        self.spawn_pin_from_rgba(width, height, rgba);
                    }
                    let result_label = if clipboard_result.is_ok() {
                        "captured"
                    } else {
                        "copied_false"
                    };
                    self.cleanup_session(session_id, result_label, true, Some(app));
                }
                WorkerEvent::ExportFailed { session_id, error } => {
                    if self.controller.active_session_id() != Some(session_id) {
                        continue;
                    }
                    eprintln!("[shotmark] export failed: {error}");
                    self.cleanup_session(session_id, "export_failed", true, Some(app));
                }
                WorkerEvent::TimeoutCheck => {
                    if let Some(sid) = self.controller.is_overlay_timed_out(Instant::now()) {
                        eprintln!("[shotmark] overlay loading timed out after 8s");
                        self.cleanup_session(sid, "overlay_timeout", true, Some(app));
                    }
                }
            }
        }

        // 4. Open/close queued pin windows
        for id in self.pin_windows_to_open.drain(..) {
            if let Some(entry) = self.pins.get(id) {
                app.open_window(
                    pin_window(id),
                    Options::new("")
                        .decorations(false)
                        .transparent(true)
                        .always_on_top(true)
                        .skip_taskbar(true)
                        .resizable(false)
                        .focused(true)
                        .position(entry.position.0, entry.position.1)
                        .size(entry.logical_width, entry.logical_height),
                );
            }
        }
        for old_id in self.pin_windows_to_close.drain(..) {
            app.close_window(pin_window(old_id));
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let win = ui.window();

        if win == overlay_window() {
            let Some(overlay) = self.overlay.as_mut() else {
                ui.close_window();
                return;
            };
            let session_id = overlay.session_id;
            match overlay.ui(ui, self.locale) {
                OverlayUiAction::None => {}
                OverlayUiAction::Ready => {
                    self.controller.mark_overlay_ready(session_id);
                }
                OverlayUiAction::Cancel => {
                    self.cleanup_session(session_id, "cancelled", true, None);
                    ui.close_window();
                }
                OverlayUiAction::Finish {
                    action,
                    selection,
                    history,
                } => {
                    self.begin_export(session_id, action, selection, history);
                }
            }
            return;
        }

        let ids = self.pins.ids();
        for id in ids {
            if win == pin_window(id) {
                let mut configured = self.pin_configured.contains(&id);
                let should_close = if let Some(entry) = self.pins.get_mut(id) {
                    render_pin_ui(ui, entry, &mut configured, self.locale)
                } else {
                    true
                };
                if configured {
                    self.pin_configured.insert(id);
                }
                if should_close {
                    self.pins.remove(id);
                    self.pin_configured.remove(&id);
                    ui.close_window();
                }
                return;
            }
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == TAG_OVERLAY_STAGE {
            if let Some(overlay) = self.overlay.as_mut() {
                overlay.paint(frame, rect);
            }
        }
    }

    fn close_requested(&mut self, window: Window) -> bool {
        if window == overlay_window() {
            if let Some(sid) = self.controller.active_session_id() {
                self.cleanup_session(sid, "window_closed", true, None);
            }
            return true;
        }
        for id in self.pins.ids() {
            if window == pin_window(id) {
                self.pins.remove(id);
                self.pin_configured.remove(&id);
                return true;
            }
        }
        true
    }
}

fn downsample_rgba(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; dst_w as usize * dst_h as usize * 4];
    for dy in 0..dst_h {
        let sy = ((dy as f64 + 0.5) * src_h as f64 / dst_h as f64) as u32;
        let sy = sy.min(src_h - 1);
        for dx in 0..dst_w {
            let sx = ((dx as f64 + 0.5) * src_w as f64 / dst_w as f64) as u32;
            let sx = sx.min(src_w - 1);
            let sidx = (sy as usize * src_w as usize + sx as usize) * 4;
            let didx = (dy as usize * dst_w as usize + dx as usize) * 4;
            out[didx..didx + 4].copy_from_slice(&src[sidx..sidx + 4]);
        }
    }
    out
}

pub fn run_app() -> Result<(), cpui::Error> {
    let options = Options::new("Sniply").app_id(APP_ID);
    cpui::run_in_background(options, ShotmarkApp::new())
}
