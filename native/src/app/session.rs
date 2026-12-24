//! Capture session state machine, concurrency guard, 8s overlay timeout,
//! idempotent cleanup, and independent pin window registry (spec §3 & §6).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::Bitmap;

use crate::app::diagnostics::{emit_diagnostic, CaptureEntry, DiagnosticContext, PhaseTimeline};
use crate::render::frame_image::FrozenFrame;

pub const ERROR_BUSY: &str = "SCREEN_CAPTURE_BUSY";
pub const ERROR_DENIED: &str = "SCREEN_CAPTURE_DENIED";
pub const ERROR_UNSUPPORTED: &str = "SCREEN_CAPTURE_UNSUPPORTED";
pub const ERROR_FAILED: &str = "SCREEN_CAPTURE_FAILED";
pub const ERROR_NOT_FOUND: &str = "SCREEN_CAPTURE_NOT_FOUND";

/// 8-second safety timeout while waiting for the overlay's first frame (spec §3.5).
/// Never limits normal user editing once the first frame is shown.
pub const OVERLAY_READY_TIMEOUT: Duration = Duration::from_secs(8);

pub const MAX_PIN_WINDOWS: usize = 8;
pub const MIN_PIN_PX: u32 = 48;
pub const MAX_PIN_MONITOR_FRACTION: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Overlay,
    SystemPicker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureAuthorization {
    Authorized,
    NotDeterminedOrDenied,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenCaptureOutcome {
    Captured {
        width: u32,
        height: u32,
        byte_length: usize,
        annotated: bool,
        copied: bool,
    },
    Cancelled,
    Failed {
        code: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePhase {
    Idle,
    CheckingPermission,
    Capturing,
    OverlayLoading,
    SystemPicker,
    Selecting,
    Editing,
    Exporting,
    Cleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishAction {
    CopyOnly,
    CopyAndPin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousAppToken {
    #[cfg(target_os = "macos")]
    pub pid: Option<i32>,
    #[cfg(target_os = "windows")]
    pub hwnd: isize,
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub _unused: (),
}

/// Active capture session owned exclusively by `CaptureController`.
pub struct ActiveSession {
    pub id: u64,
    pub entry: CaptureEntry,
    pub phase: CapturePhase,
    pub restore_float_visible: bool,
    pub previous_app: Option<PreviousAppToken>,
    pub overlay_deadline: Option<Instant>,
    pub frame: Option<Arc<FrozenFrame>>,
    pub backend: &'static str,
    pub fallback_reason: Option<String>,
    pub scale: f32,
    pub timeline: PhaseTimeline,
    pub focus_restored: bool,
}

/// Single-session state machine for screenshot capture.
pub struct CaptureController {
    next_id: u64,
    active: Option<ActiveSession>,
    pub permission_prompted_once: bool,
}

impl Default for CaptureController {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureController {
    pub fn new() -> Self {
        Self {
            next_id: 0,
            active: None,
            permission_prompted_once: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn phase(&self) -> CapturePhase {
        self.active.as_ref().map_or(CapturePhase::Idle, |s| s.phase)
    }

    pub fn active_session_id(&self) -> Option<u64> {
        self.active.as_ref().map(|s| s.id)
    }

    pub fn active(&self) -> Option<&ActiveSession> {
        self.active.as_ref()
    }

    pub fn active_mut(&mut self) -> Option<&mut ActiveSession> {
        self.active.as_mut()
    }

    /// Synchronously claims the single capture lock, returning `Err(ERROR_BUSY)`
    /// if any session is already active (spec §3.1: never queues).
    pub fn try_begin(
        &mut self,
        entry: CaptureEntry,
        t0: Instant,
        float_visible: bool,
        previous_app: Option<PreviousAppToken>,
    ) -> Result<u64, &'static str> {
        if self.active.is_some() {
            return Err(ERROR_BUSY);
        }
        self.next_id += 1;
        let id = self.next_id;
        let mut timeline = PhaseTimeline::start(t0);
        timeline.t1 = Some(Instant::now());
        self.active = Some(ActiveSession {
            id,
            entry,
            phase: CapturePhase::CheckingPermission,
            restore_float_visible: float_visible,
            previous_app,
            overlay_deadline: None,
            frame: None,
            backend: "pending",
            fallback_reason: None,
            scale: 1.0,
            timeline,
            focus_restored: false,
        });
        Ok(id)
    }

    pub fn mark_capturing(&mut self, session_id: u64, system_picker: bool) -> bool {
        let Some(session) = self.active.as_mut() else {
            return false;
        };
        if session.id != session_id {
            return false;
        }
        session.phase = if system_picker {
            CapturePhase::SystemPicker
        } else {
            CapturePhase::Capturing
        };
        session.timeline.t2a = Some(Instant::now());
        session.timeline.t2b = Some(Instant::now());
        true
    }

    pub fn on_frame_ready(
        &mut self,
        session_id: u64,
        frame: Arc<FrozenFrame>,
        backend: &'static str,
        fallback_reason: Option<String>,
        scale: f32,
    ) -> bool {
        let Some(session) = self.active.as_mut() else {
            return false;
        };
        if session.id != session_id {
            return false;
        }
        let now = Instant::now();
        session.timeline.t3 = Some(now);
        session.timeline.t4 = Some(now);
        session.frame = Some(frame);
        session.backend = backend;
        session.fallback_reason = fallback_reason;
        session.scale = scale;
        session.phase = CapturePhase::OverlayLoading;
        session.overlay_deadline = Some(now + OVERLAY_READY_TIMEOUT);
        true
    }

    pub fn mark_overlay_ready(&mut self, session_id: u64) -> bool {
        let Some(session) = self.active.as_mut() else {
            return false;
        };
        if session.id != session_id {
            return false;
        }
        if session.phase == CapturePhase::OverlayLoading {
            let now = Instant::now();
            session.timeline.t5.get_or_insert(now);
            session.timeline.t6.get_or_insert(now);
            session.overlay_deadline = None;
            session.phase = CapturePhase::Selecting;
        }
        true
    }

    pub fn mark_editing(&mut self, session_id: u64) {
        if let Some(session) = self.active.as_mut() {
            if session.id == session_id && session.phase == CapturePhase::Selecting {
                session.phase = CapturePhase::Editing;
            }
        }
    }

    pub fn try_begin_export(&mut self, session_id: u64) -> bool {
        let Some(session) = self.active.as_mut() else {
            return false;
        };
        if session.id != session_id {
            return false;
        }
        if !matches!(
            session.phase,
            CapturePhase::Selecting | CapturePhase::Editing
        ) {
            return false;
        }
        session.phase = CapturePhase::Exporting;
        session.timeline.t8 = Some(Instant::now());
        true
    }

    pub fn is_overlay_timed_out(&self, now: Instant) -> Option<u64> {
        let session = self.active.as_ref()?;
        if session.phase == CapturePhase::OverlayLoading {
            if let Some(deadline) = session.overlay_deadline {
                if now >= deadline {
                    return Some(session.id);
                }
            }
        }
        None
    }

    /// Idempotent session cleanup: releases the frozen frame, clears the lock,
    /// returns `(restore_float_visible, previous_app_to_restore)` so focus is
    /// restored at most once, and emits diagnostics if enabled.
    pub fn finish_and_cleanup(
        &mut self,
        session_id: u64,
        result_label: &'static str,
        pin_count: usize,
        restore_focus: bool,
    ) -> Option<(bool, Option<PreviousAppToken>)> {
        let mut session = self.active.take()?;
        if session.id != session_id {
            // Put back active session if caller passed a stale id!
            self.active = Some(session);
            return None;
        }
        session.phase = CapturePhase::Cleanup;
        let (w, h) = session
            .frame
            .as_ref()
            .map_or((0, 0), |f| (f.pixel_width, f.pixel_height));
        session.frame = None;
        session.timeline.t11 = Some(Instant::now());
        emit_diagnostic(DiagnosticContext {
            timeline: &session.timeline,
            backend: session.backend,
            entry: session.entry,
            scale: session.scale,
            width: w,
            height: h,
            float_visible: session.restore_float_visible,
            pin_count,
            result: result_label,
            fallback_reason: session.fallback_reason.clone(),
        });
        let prev = if restore_focus && !session.focus_restored {
            session.previous_app
        } else {
            None
        };
        Some((session.restore_float_visible, prev))
    }
}

/// Independent floating pin window metadata. Each pin owns ONLY its scaled
/// display `Bitmap` (never retaining the full-screen `FrozenFrame`).
pub struct PinEntry {
    pub id: u64,
    pub bitmap: Bitmap,
    pub logical_width: f32,
    pub logical_height: f32,
    pub position: (f32, f32),
    pub hovered: bool,
}

#[derive(Default)]
pub struct PinRegistry {
    next_id: u64,
    pins: HashMap<u64, PinEntry>,
    order: VecDeque<u64>,
}

impl PinRegistry {
    pub fn len(&self) -> usize {
        self.pins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pins.is_empty()
    }

    pub fn allocate_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn insert(&mut self, entry: PinEntry) -> Option<u64> {
        let id = entry.id;
        if !self.pins.contains_key(&id) {
            self.order.push_back(id);
        }
        self.pins.insert(id, entry);
        if self.pins.len() > MAX_PIN_WINDOWS {
            self.oldest_except(id)
        } else {
            None
        }
    }

    pub fn oldest_except(&self, excluded: u64) -> Option<u64> {
        self.order.iter().copied().find(|&id| id != excluded)
    }

    pub fn get(&self, id: u64) -> Option<&PinEntry> {
        self.pins.get(&id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut PinEntry> {
        self.pins.get_mut(&id)
    }

    pub fn remove(&mut self, id: u64) -> Option<PinEntry> {
        self.order.retain(|&x| x != id);
        self.pins.remove(&id)
    }

    pub fn ids(&self) -> Vec<u64> {
        self.order.iter().copied().collect()
    }
}

/// Scales the pin physical size into at most `max_width` × `max_height`, never upscaling.
pub fn fit_pin_physical(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let max_width = max_width.max(MIN_PIN_PX);
    let max_height = max_height.max(MIN_PIN_PX);
    if width == 0 || height == 0 {
        return (MIN_PIN_PX, MIN_PIN_PX);
    }
    let scale = (max_width as f64 / width as f64)
        .min(max_height as f64 / height as f64)
        .min(1.0);
    let out_w = ((width as f64) * scale).round() as u32;
    let out_h = ((height as f64) * scale).round() as u32;
    (out_w.max(1), out_h.max(1))
}

/// Places a pin near `cursor` minus 24 physical pixels, clamped inside `monitor`.
pub fn clamp_pin_origin(
    monitor_x: i32,
    monitor_y: i32,
    monitor_w: u32,
    monitor_h: u32,
    pin_w: u32,
    pin_h: u32,
    cursor: Option<(i32, i32)>,
) -> (i32, i32) {
    let (raw_x, raw_y) = match cursor {
        Some((cx, cy)) => (cx - 24, cy - 24),
        None => (monitor_x + 40, monitor_y + 40),
    };
    let max_x = monitor_x + monitor_w.saturating_sub(pin_w) as i32;
    let max_y = monitor_y + monitor_h.saturating_sub(pin_h) as i32;
    (
        raw_x.clamp(monitor_x, max_x.max(monitor_x)),
        raw_y.clamp(monitor_y, max_y.max(monitor_y)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::frame_image::WindowBounds;

    fn dummy_frame(w: u32, h: u32) -> Arc<FrozenFrame> {
        Arc::new(
            FrozenFrame::from_rgba(
                1,
                WindowBounds::Logical {
                    x: 0.0,
                    y: 0.0,
                    width: w as f64,
                    height: h as f64,
                },
                w,
                h,
                vec![255u8; w as usize * h as usize * 4],
            )
            .unwrap(),
        )
    }

    #[test]
    fn rejects_concurrent_trigger_with_busy_and_ignores_stale_session_results() {
        let mut ctrl = CaptureController::new();
        let s1 = ctrl
            .try_begin(CaptureEntry::Shortcut, Instant::now(), true, None)
            .unwrap();
        assert_eq!(
            ctrl.try_begin(CaptureEntry::Tray, Instant::now(), true, None),
            Err(ERROR_BUSY)
        );
        // Cleanup s1, start s2
        ctrl.finish_and_cleanup(s1, "cancelled", 0, true).unwrap();
        let s2 = ctrl
            .try_begin(CaptureEntry::Tray, Instant::now(), false, None)
            .unwrap();
        // Stale frame for s1 must be rejected without touching s2
        assert!(!ctrl.on_frame_ready(s1, dummy_frame(10, 10), "mock", None, 1.0));
        assert_eq!(ctrl.active_session_id(), Some(s2));
        assert!(ctrl.finish_and_cleanup(s1, "cancelled", 0, true).is_none());
        assert_eq!(ctrl.active_session_id(), Some(s2));
    }

    #[test]
    fn stress_100_cycles_leave_no_active_frame_or_lock() {
        let mut ctrl = CaptureController::new();
        for i in 0..100 {
            let sid = ctrl
                .try_begin(CaptureEntry::Shortcut, Instant::now(), true, None)
                .unwrap();
            assert!(ctrl.mark_capturing(sid, false));
            assert!(ctrl.on_frame_ready(sid, dummy_frame(16, 16), "mock", None, 1.0));
            assert!(ctrl.mark_overlay_ready(sid));
            if i % 3 == 0 {
                assert!(ctrl.try_begin_export(sid));
                assert!(!ctrl.try_begin_export(sid)); // no duplicate submit
            }
            let (restore_float, _) = ctrl
                .finish_and_cleanup(sid, "ok", 0, true)
                .expect("cleanup succeeds");
            assert!(restore_float);
            assert!(!ctrl.is_busy());
            assert_eq!(ctrl.phase(), CapturePhase::Idle);
        }
    }

    #[test]
    fn overlay_times_out_only_during_loading_not_during_editing() {
        let mut ctrl = CaptureController::new();
        let t0 = Instant::now();
        let sid = ctrl
            .try_begin(CaptureEntry::Shortcut, t0, true, None)
            .unwrap();
        ctrl.on_frame_ready(sid, dummy_frame(16, 16), "mock", None, 1.0);
        assert_eq!(
            ctrl.is_overlay_timed_out(t0 + OVERLAY_READY_TIMEOUT + Duration::from_secs(1)),
            Some(sid)
        );
        ctrl.mark_overlay_ready(sid);
        assert_eq!(
            ctrl.is_overlay_timed_out(t0 + Duration::from_secs(3600)),
            None
        );
    }

    #[test]
    fn pin_registry_keeps_max_8_and_evicts_oldest() {
        let mut reg = PinRegistry::default();
        let bmp = Bitmap::from_rgba(2, 2, vec![255; 16]).unwrap();
        let mut ids = Vec::new();
        for _ in 0..8 {
            let id = reg.allocate_id();
            ids.push(id);
            assert!(reg
                .insert(PinEntry {
                    id,
                    bitmap: bmp.clone(),
                    logical_width: 2.0,
                    logical_height: 2.0,
                    position: (0.0, 0.0),
                    hovered: false,
                })
                .is_none());
        }
        let ninth = reg.allocate_id();
        let evict = reg
            .insert(PinEntry {
                id: ninth,
                bitmap: bmp,
                logical_width: 2.0,
                logical_height: 2.0,
                position: (0.0, 0.0),
                hovered: false,
            })
            .expect("9th pin must evict oldest");
        assert_eq!(evict, ids[0]);
        reg.remove(evict);
        assert_eq!(reg.len(), 8);
    }

    #[test]
    fn fit_pin_does_not_upscale_and_keeps_aspect() {
        assert_eq!(fit_pin_physical(200, 100, 400, 400), (200, 100));
        assert_eq!(fit_pin_physical(400, 200, 200, 200), (200, 100));
        assert_eq!(fit_pin_physical(0, 10, 200, 200), (MIN_PIN_PX, MIN_PIN_PX));
    }
}
