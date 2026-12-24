//! macOS platform backend: ScreenCaptureKit (14+ SCScreenshotManager, 13 SCStream,
//! screencapture fallback), NSStatusItem left-click capture + right-click menu,
//! AppKit window levels/first-mouse, pasteboard PNG+TIFF, and focus restoration.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::process::Command;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use cpui::raw_window_handle::RawWindowHandle;
use cpui::Waker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSEventMask,
    NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSImage, NSMenu, NSMenuItem,
    NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF, NSRunningApplication, NSStatusBar,
    NSStatusItem, NSStatusWindowLevel, NSVariableStatusItemLength, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_foundation::{NSData, NSSize, NSString};

use super::{
    capture_temp_path, collect_capture_file, make_tray_icon_rgba, remove_capture_temp_file,
    shortcut_display_label, CaptureAttempt, PlatformTrayEvent, PlatformWindowKind,
};
use crate::app::locale::DesktopLocale;
use crate::render::frame_image::{encode_rgba_png, FrozenFrame, WindowBounds};

const SCREENCAPTURE: &str = "/usr/sbin/screencapture";
const SCREEN_RECORDING_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
    fn CGGetDisplaysWithPoint(
        point: CGPoint,
        max_displays: u32,
        displays: *mut u32,
        matching_count: *mut u32,
    ) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGDisplayPixelsWide(display: u32) -> usize;
    fn CGMainDisplayID() -> u32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
}

extern "C" {
    fn shotmark_macos_capture_display(
        display_id: u32,
        excluded_window_ids: *const u32,
        excluded_count: usize,
        out_rgba: *mut *mut u8,
        out_len: *mut usize,
        out_width: *mut u32,
        out_height: *mut u32,
        out_backend: *mut u8,
        out_err: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn shotmark_macos_free_buffer(ptr: *mut u8);
    fn shotmark_macos_window_number(ns_view_ptr: *mut c_void) -> u32;
    fn shotmark_macos_enable_first_mouse(ns_view_ptr: *mut c_void);
}

pub fn preflight_access() -> bool {
    // SAFETY: argument-less CoreGraphics query.
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn request_access() {
    // SAFETY: argument-less CoreGraphics call.
    let _ = unsafe { CGRequestScreenCaptureAccess() };
}

pub fn open_system_settings() {
    if let Err(error) = Command::new("open")
        .arg(SCREEN_RECORDING_SETTINGS_URL)
        .spawn()
    {
        eprintln!("[shotmark] could not open Screen Recording settings: {error}");
    }
}

pub fn set_accessory_activation_policy() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

pub fn cursor_global_points() -> Option<(f64, f64)> {
    // SAFETY: NULL source is documented; released immediately.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let loc = CGEventGetLocation(event);
        CFRelease(event.cast_const());
        Some((loc.x, loc.y))
    }
}

fn display_under_cursor() -> (u32, CGRect, f32) {
    let cursor = cursor_global_points().map(|(x, y)| CGPoint { x, y });
    let mut display = 0u32;
    let mut count = 0u32;
    if let Some(point) = cursor {
        // SAFETY: room for 1 display id; count is a valid out pointer.
        let status = unsafe { CGGetDisplaysWithPoint(point, 1, &mut display, &mut count) };
        if status != 0 {
            count = 0;
        }
    }
    if count == 0 {
        // SAFETY: always returns main display id.
        display = unsafe { CGMainDisplayID() };
    }
    // SAFETY: plain query for valid display id.
    let bounds = unsafe { CGDisplayBounds(display) };
    let px_w = unsafe { CGDisplayPixelsWide(display) } as f64;
    let scale = if bounds.size.width > 0.0 && px_w > 0.0 {
        (px_w / bounds.size.width) as f32
    } else {
        1.0
    };
    (display, bounds, scale)
}

pub fn capture_display_under_cursor(excluded_window_ids: &[u32]) -> CaptureAttempt {
    let (display_id, bounds, scale) = display_under_cursor();
    let window_bounds = WindowBounds::Logical {
        x: bounds.origin.x,
        y: bounds.origin.y,
        width: bounds.size.width,
        height: bounds.size.height,
    };

    let mut out_rgba: *mut u8 = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let mut out_w: u32 = 0;
    let mut out_h: u32 = 0;
    let mut out_backend: u8 = 0;
    let mut err_buf = [0 as c_char; 512];

    let ptr = if excluded_window_ids.is_empty() {
        std::ptr::null()
    } else {
        excluded_window_ids.as_ptr()
    };

    // SAFETY: all out pointers are valid locals; `out_rgba` is freed via `shotmark_macos_free_buffer`.
    let rc = unsafe {
        shotmark_macos_capture_display(
            display_id,
            ptr,
            excluded_window_ids.len(),
            &mut out_rgba,
            &mut out_len,
            &mut out_w,
            &mut out_h,
            &mut out_backend,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc == 0 && !out_rgba.is_null() {
        // SAFETY: `out_rgba` points to `out_len` initialized bytes allocated by `malloc`.
        let pixels = unsafe {
            let slice = std::slice::from_raw_parts(out_rgba, out_len);
            let vec = slice.to_vec();
            shotmark_macos_free_buffer(out_rgba);
            vec
        };
        let backend = match out_backend {
            1 => "sck_screenshot_manager",
            2 => "sck_stream",
            _ => "sck",
        };
        return match FrozenFrame::from_rgba(display_id, window_bounds, out_w, out_h, pixels) {
            Ok(frame) => CaptureAttempt::Frame {
                frame,
                backend,
                fallback_reason: None,
                scale,
            },
            Err(err) => CaptureAttempt::Failed(err),
        };
    }

    if !out_rgba.is_null() {
        // SAFETY: defensive cleanup if C returned buffer with non-zero rc.
        unsafe { shotmark_macos_free_buffer(out_rgba) };
    }

    let err_msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
        .to_string_lossy()
        .into_owned();

    if rc == 2 {
        return CaptureAttempt::NeedsFloatHideFallback;
    }

    // If caller wanted float button excluded and SCK failed (e.g. macOS < 12.3),
    // hide the float button first before falling back to `screencapture`.
    if !excluded_window_ids.is_empty() {
        return CaptureAttempt::NeedsFloatHideFallback;
    }

    // Fallback to `/usr/sbin/screencapture -x -t png -R...`
    let output = capture_temp_path();
    let region = format!(
        "{},{},{},{}",
        bounds.origin.x.round(),
        bounds.origin.y.round(),
        bounds.size.width.round(),
        bounds.size.height.round()
    );
    let status = match Command::new(SCREENCAPTURE)
        .args(["-x", "-t", "png"])
        .arg(format!("-R{region}"))
        .arg(&output)
        .status()
    {
        Ok(s) => s,
        Err(error) => {
            remove_capture_temp_file(&output);
            return CaptureAttempt::Failed(format!("screencapture did not start: {error}"));
        }
    };
    if !status.success() {
        remove_capture_temp_file(&output);
        return CaptureAttempt::Failed(format!("screencapture exited with {status} ({err_msg})"));
    }
    match collect_capture_file(&output) {
        Ok(Some(png)) => match FrozenFrame::from_png(display_id, window_bounds, &png) {
            Ok(frame) => CaptureAttempt::Frame {
                frame,
                backend: "screencapture_cli",
                fallback_reason: Some(if err_msg.is_empty() {
                    "sck_unavailable".to_string()
                } else {
                    err_msg
                }),
                scale,
            },
            Err(error) => CaptureAttempt::Failed(error),
        },
        Ok(None) => CaptureAttempt::Failed("screencapture wrote no image".to_string()),
        Err(error) => CaptureAttempt::Failed(error.to_string()),
    }
}

pub fn configure_window(handle: RawWindowHandle, kind: PlatformWindowKind) -> Option<u32> {
    let RawWindowHandle::AppKit(appkit) = handle else {
        return None;
    };
    let view_ptr = appkit.ns_view.as_ptr();
    // SAFETY: `ns_view` comes from winit on the main thread during `Ui` build.
    unsafe {
        shotmark_macos_enable_first_mouse(view_ptr);
        let view = &*(view_ptr as *const NSView);
        let window: Retained<NSWindow> = view.window()?;
        match kind {
            PlatformWindowKind::Overlay => {
                // Above Menu Bar & Dock (25), below PopUpMenu / IME candidate windows (101+).
                window.setLevel(NSStatusWindowLevel + 1);
                window.setCollectionBehavior(
                    NSWindowCollectionBehavior::CanJoinAllSpaces
                        | NSWindowCollectionBehavior::FullScreenAuxiliary
                        | NSWindowCollectionBehavior::Stationary
                        | NSWindowCollectionBehavior::IgnoresCycle,
                );
            }
            PlatformWindowKind::Pin => {
                window.setLevel(NSFloatingWindowLevel);
                window.setCollectionBehavior(
                    NSWindowCollectionBehavior::CanJoinAllSpaces
                        | NSWindowCollectionBehavior::FullScreenAuxiliary,
                );
            }
        }
        let num = shotmark_macos_window_number(view_ptr);
        (num > 0).then_some(num)
    }
}

pub fn copy_png_to_clipboard(png: &[u8]) -> Result<(), String> {
    let data = NSData::with_bytes(png);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: AppKit static pasteboard type constants.
    let (png_type, tiff_type) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
    if !pasteboard.setData_forType(Some(&data), png_type) {
        return Err("pasteboard refused PNG data".to_string());
    }
    let tiff =
        NSImage::initWithData(NSImage::alloc(), &data).and_then(|image| image.TIFFRepresentation());
    if let Some(tiff) = tiff {
        pasteboard.setData_forType(Some(&tiff), tiff_type);
    }
    Ok(())
}

pub fn frontmost_other_app() -> Option<i32> {
    let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = front.processIdentifier();
    (pid != NSRunningApplication::currentApplication().processIdentifier()).then_some(pid)
}

pub fn activate_app(pid: i32) {
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

// ---------------------------------------------------------------------------
// Custom NSStatusItem supporting Left-Click Capture & Right-Click Menu
// ---------------------------------------------------------------------------

struct TrayIvars {
    events: Arc<Mutex<Vec<PlatformTrayEvent>>>,
    waker: Waker,
    status_item: RefCell<Option<Retained<NSStatusItem>>>,
    menu: RefCell<Option<Retained<NSMenu>>>,
    mtm: MainThreadMarker,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SniplyTrayTarget"]
    #[ivars = TrayIvars]
    struct TrayTarget;

    unsafe impl NSObjectProtocol for TrayTarget {}

    impl TrayTarget {
        #[unsafe(method(onStatusClick:))]
        fn on_status_click(&self, _sender: &AnyObject) {
            let app = NSApplication::sharedApplication(self.ivars().mtm);
            let is_right_or_ctrl = app.currentEvent().is_some_and(|ev| {
                let ty = ev.r#type();
                let mods = ev.modifierFlags();
                ty == NSEventType::RightMouseUp
                    || ty == NSEventType::RightMouseDown
                    || mods.contains(NSEventModifierFlags::Control)
            });
            if is_right_or_ctrl {
                if let (Some(item), Some(menu)) = (
                    self.ivars().status_item.borrow().as_ref(),
                    self.ivars().menu.borrow().as_ref(),
                ) {
                    #[allow(deprecated)]
                    item.popUpStatusItemMenu(menu);
                }
                return;
            }
            if let Ok(mut queue) = self.ivars().events.lock() {
                queue.push(PlatformTrayEvent::Capture);
            }
            self.ivars().waker.wake();
        }

        #[unsafe(method(onMenuItem:))]
        fn on_menu_item(&self, sender: &NSMenuItem) {
            let obj = sender.representedObject();
            let Some(obj) = obj else { return };
            // SAFETY: representedObject was set to an NSString below.
            let ns_str = unsafe { &*(Retained::as_ptr(&obj) as *const NSString) };
            let id = ns_str.to_string();
            let event = match id.as_str() {
                "capture" => Some(PlatformTrayEvent::Capture),
                "screen-recording-settings" => {
                    Some(PlatformTrayEvent::OpenScreenRecordingSettings)
                }
                "quit" => Some(PlatformTrayEvent::Quit),
                _ => None,
            };
            if let Some(ev) = event {
                if let Ok(mut queue) = self.ivars().events.lock() {
                    queue.push(ev);
                }
                self.ivars().waker.wake();
            }
        }
    }
);

pub struct MacTray {
    events: Arc<Mutex<Vec<PlatformTrayEvent>>>,
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
    mtm: MainThreadMarker,
}

impl MacTray {
    pub fn new(waker: Waker, locale: DesktopLocale) -> Result<Self, String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "macOS tray must be created on the main thread".to_string())?;
        let events: Arc<Mutex<Vec<PlatformTrayEvent>>> = Arc::default();

        let status_bar = NSStatusBar::systemStatusBar();
        let item = status_bar.statusItemWithLength(NSVariableStatusItemLength);

        let icon_rgba = make_tray_icon_rgba(32);
        let icon_png = encode_rgba_png(32, 32, &icon_rgba)?;
        let data = NSData::with_bytes(&icon_png);
        let image = NSImage::initWithData(NSImage::alloc(), &data)
            .ok_or_else(|| "failed to build tray NSImage".to_string())?;
        image.setSize(NSSize::new(18.0, 18.0));
        image.setTemplate(true);

        let target_alloc = mtm.alloc::<TrayTarget>().set_ivars(TrayIvars {
            events: Arc::clone(&events),
            waker,
            status_item: RefCell::new(Some(item.clone())),
            menu: RefCell::new(None),
            mtm,
        });
        let target: Retained<TrayTarget> = unsafe { msg_send![super(target_alloc), init] };

        let menu = build_ns_menu(mtm, &target, locale);
        *target.ivars().menu.borrow_mut() = Some(menu);

        if let Some(button) = item.button(mtm) {
            button.setImage(Some(&image));
            let tip = NSString::from_str("Sniply");
            button.setToolTip(Some(&tip));
            unsafe {
                button.setTarget(Some(&target));
                button.setAction(Some(sel!(onStatusClick:)));
                button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
            }
        }

        Ok(Self {
            events,
            item,
            target,
            mtm,
        })
    }

    pub fn update_menu(&self, locale: DesktopLocale) {
        let menu = build_ns_menu(self.mtm, &self.target, locale);
        *self.target.ivars().menu.borrow_mut() = Some(menu);
    }

    pub fn drain_events(&self) -> Vec<PlatformTrayEvent> {
        let Ok(mut guard) = self.events.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut *guard)
    }
}

impl Drop for MacTray {
    fn drop(&mut self) {
        let status_bar = NSStatusBar::systemStatusBar();
        status_bar.removeStatusItem(&self.item);
    }
}

fn build_ns_menu(
    mtm: MainThreadMarker,
    target: &TrayTarget,
    locale: DesktopLocale,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    let add_item = |id: &str, title: &str| unsafe {
        let title_ns = NSString::from_str(title);
        let key_eq = NSString::from_str("");
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc(),
            &title_ns,
            Some(sel!(onMenuItem:)),
            &key_eq,
        );
        let id_ns = NSString::from_str(id);
        let obj: *const AnyObject = Retained::as_ptr(&id_ns).cast();
        let non_null = NonNull::new(obj.cast_mut());
        item.setTarget(Some(target));
        if let Some(nn) = non_null {
            item.setRepresentedObject(Some(nn.as_ref()));
        }
        menu.addItem(&item);
    };

    add_item("capture", &locale.tray_capture(shortcut_display_label()));
    add_item(
        "screen-recording-settings",
        locale.tray_screen_recording_settings(),
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("quit", locale.tray_quit());
    menu
}
