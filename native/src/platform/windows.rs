//! Windows platform backend: MonitorFromPoint -> BitBlt -> GetDIBits direct
//! BGRA -> RGBA8 (0 PNG encode/decode before first frame), WDA_EXCLUDEFROMCAPTURE
//! on Windows 10 2004+ with hide fallback, CF_DIB + PNG clipboard with retry.

use std::ffi::c_void;
use std::time::Duration;

use cpui::raw_window_handle::RawWindowHandle;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, GetForegroundWindow, SetForegroundWindow,
    HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

use super::{CaptureAttempt, PlatformWindowKind};
use crate::render::frame_image::{rgba_to_dib, FrozenFrame, WindowBounds};

struct ScreenRect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

pub fn cursor_global_pixels() -> Option<(i32, i32)> {
    let mut cursor = POINT::default();
    if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
        Some((cursor.x, cursor.y))
    } else {
        None
    }
}

pub fn capture_cursor_monitor() -> CaptureAttempt {
    let rect = match cursor_monitor_rect() {
        Ok(r) => r,
        Err(err) => return CaptureAttempt::Failed(err),
    };
    let bgra = match copy_screen_rect(&rect) {
        Ok(px) => px,
        Err(err) => return CaptureAttempt::Failed(err),
    };
    let width = rect.width as u32;
    let height = rect.height as u32;
    let bounds = WindowBounds::Physical {
        x: rect.left,
        y: rect.top,
        width,
        height,
    };
    match FrozenFrame::from_bgra_strided(0, bounds, width, height, width as usize * 4, &bgra) {
        Ok(frame) => CaptureAttempt::Frame {
            frame,
            backend: "win32_gdi_bitblt",
            fallback_reason: None,
            scale: 1.0,
        },
        Err(err) => CaptureAttempt::Failed(err),
    }
}

pub fn configure_window(handle: RawWindowHandle, _kind: PlatformWindowKind) -> Option<u32> {
    let RawWindowHandle::Win32(win32) = handle else {
        return None;
    };
    Some(win32.hwnd.get() as u32)
}

pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

pub fn restore_foreground_window(handle: isize) {
    if handle == 0 {
        return;
    }
    let _ = unsafe { SetForegroundWindow(HWND(handle as *mut c_void)) };
}

fn cursor_monitor_rect() -> Result<ScreenRect, String> {
    let mut cursor = POINT::default();
    if unsafe { GetCursorPos(&mut cursor) }.is_err() {
        cursor = POINT::default();
    }
    let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return Err("GetMonitorInfoW failed".to_string());
    }
    let bounds = info.rcMonitor;
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width <= 0 || height <= 0 {
        return Err(format!("monitor has an empty rectangle {width}x{height}"));
    }
    Ok(ScreenRect {
        left: bounds.left,
        top: bounds.top,
        width,
        height,
    })
}

struct GdiCopy {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for GdiCopy {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_invalid() {
                SelectObject(self.memory, self.previous);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            ReleaseDC(None, self.screen);
        }
    }
}

fn copy_screen_rect(rect: &ScreenRect) -> Result<Vec<u8>, String> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC failed".to_string());
        }
        let mut copy = GdiCopy {
            screen,
            memory: HDC::default(),
            bitmap: HBITMAP::default(),
            previous: HGDIOBJ::default(),
        };
        copy.memory = CreateCompatibleDC(Some(screen));
        copy.bitmap = CreateCompatibleBitmap(screen, rect.width, rect.height);
        if copy.memory.is_invalid() || copy.bitmap.is_invalid() {
            return Err("could not allocate a GDI bitmap".to_string());
        }
        copy.previous = SelectObject(copy.memory, copy.bitmap.into());
        BitBlt(
            copy.memory,
            0,
            0,
            rect.width,
            rect.height,
            Some(screen),
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        )
        .map_err(|error| format!("BitBlt failed: {error}"))?;
        SelectObject(copy.memory, copy.previous);
        copy.previous = HGDIOBJ::default();

        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: rect.width,
                biHeight: -rect.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; rect.width as usize * rect.height as usize * 4];
        let lines = GetDIBits(
            copy.screen,
            copy.bitmap,
            0,
            rect.height as u32,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut info,
            DIB_RGB_COLORS,
        );
        if lines != rect.height {
            return Err(format!("GetDIBits copied {lines} of {} rows", rect.height));
        }
        Ok(pixels)
    }
}

struct ClipboardOwner(HWND);

impl ClipboardOwner {
    fn create() -> Result<Self, String> {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map_err(|error| format!("clipboard owner window failed: {error}"))?;
        Ok(Self(hwnd))
    }
}

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct OpenedClipboard;

impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Writes direct `CF_DIB` from cropped RGBA plus registered `"PNG"`, with
/// bounded retry when another app temporarily holds the clipboard open.
pub fn copy_rgba_and_png_to_clipboard(
    width: u32,
    height: u32,
    rgba: &[u8],
    png: &[u8],
) -> Result<(), String> {
    let dib = rgba_to_dib(width, height, rgba)?;
    let owner = ClipboardOwner::create()?;

    let mut last_err = String::new();
    for attempt in 0..5 {
        match unsafe { OpenClipboard(Some(owner.0)) } {
            Ok(()) => {
                let _opened = OpenedClipboard;
                unsafe {
                    EmptyClipboard().map_err(|error| format!("EmptyClipboard failed: {error}"))?;
                    set_clipboard_bytes(u32::from(CF_DIB.0), &dib)?;
                    let png_format = RegisterClipboardFormatW(w!("PNG"));
                    if png_format != 0 {
                        if let Err(error) = set_clipboard_bytes(png_format, png) {
                            eprintln!("[shotmark] PNG clipboard format skipped: {error}");
                        }
                    }
                }
                return Ok(());
            }
            Err(error) => {
                last_err = format!("OpenClipboard failed: {error}");
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }
    Err(last_err)
}

unsafe fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    let block: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
        .map_err(|error| format!("GlobalAlloc failed: {error}"))?;
    let target = unsafe { GlobalLock(block) };
    if target.is_null() {
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err("GlobalLock failed".to_string());
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len()) };
    let _ = unsafe { GlobalUnlock(block) };
    if let Err(error) = unsafe { SetClipboardData(format, Some(HANDLE(block.0))) } {
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err(format!("SetClipboardData failed: {error}"));
    }
    Ok(())
}
