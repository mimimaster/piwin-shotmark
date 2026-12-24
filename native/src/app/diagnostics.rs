//! Opt-in local diagnostics for T0–T11 timing and process footprint (spec §2.2).
//!
//! Disabled by default; enabled only when `SHOTMARK_DIAGNOSTICS=1` or
//! `SHOTMARK_DIAGNOSTICS_PATH` is set. Never records image bytes, text,
//! window titles, coordinates, or clipboard contents.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureEntry {
    Shortcut,
    Tray,
    FloatButton,
}

#[derive(Debug, Clone, Default)]
pub struct PhaseTimeline {
    pub t0: Option<Instant>,
    pub t1: Option<Instant>,
    pub t2a: Option<Instant>,
    pub t2b: Option<Instant>,
    pub t3: Option<Instant>,
    pub t4: Option<Instant>,
    pub t5: Option<Instant>,
    pub t6: Option<Instant>,
    pub t7: Option<Instant>,
    pub t8: Option<Instant>,
    pub t9: Option<Instant>,
    pub t10: Option<Instant>,
    pub t11: Option<Instant>,
}

impl PhaseTimeline {
    pub fn start(t0: Instant) -> Self {
        Self {
            t0: Some(t0),
            ..Default::default()
        }
    }

    pub fn ms_between(start: Option<Instant>, end: Option<Instant>) -> Option<f64> {
        let (s, e) = (start?, end?);
        Some(e.saturating_duration_since(s).as_secs_f64() * 1000.0)
    }

    pub fn primary_first_frame_ms(&self) -> Option<f64> {
        let t0 = self.t0?;
        let ready = match (self.t5, self.t7.or(self.t6)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }?;
        Some(ready.saturating_duration_since(t0).as_secs_f64() * 1000.0)
    }
}

#[derive(Debug, Serialize)]
pub struct PhaseMs {
    pub t0_to_t1: Option<f64>,
    pub t1_to_t2a: Option<f64>,
    pub t2b_to_t4: Option<f64>,
    pub t0_to_t5: Option<f64>,
    pub t0_to_t6_submit: Option<f64>,
    pub t0_to_t7_present: Option<f64>,
    pub t0_to_first_frame: Option<f64>,
    pub t8_to_t9: Option<f64>,
    pub t8_to_t10: Option<f64>,
    pub t8_to_t11: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct DiagnosticRecord {
    pub build: &'static str,
    pub os: &'static str,
    pub backend: &'static str,
    pub entry: CaptureEntry,
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub float_visible: bool,
    pub pin_count: usize,
    pub phase_ms: PhaseMs,
    pub result: &'static str,
    pub fallback_reason: Option<String>,
    pub memory_bytes: Option<u64>,
}

pub fn diagnostics_enabled() -> bool {
    std::env::var_os("SHOTMARK_DIAGNOSTICS").is_some_and(|v| v == "1" || v == "true")
        || std::env::var_os("SHOTMARK_DIAGNOSTICS_PATH").is_some()
}

pub struct DiagnosticContext<'a> {
    pub timeline: &'a PhaseTimeline,
    pub backend: &'static str,
    pub entry: CaptureEntry,
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub float_visible: bool,
    pub pin_count: usize,
    pub result: &'static str,
    pub fallback_reason: Option<String>,
}

pub fn emit_diagnostic(ctx: DiagnosticContext<'_>) {
    if !diagnostics_enabled() {
        return;
    }
    let record = DiagnosticRecord {
        build: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        os: std::env::consts::OS,
        backend: ctx.backend,
        entry: ctx.entry,
        scale: ctx.scale,
        width: ctx.width,
        height: ctx.height,
        float_visible: ctx.float_visible,
        pin_count: ctx.pin_count,
        phase_ms: PhaseMs {
            t0_to_t1: PhaseTimeline::ms_between(ctx.timeline.t0, ctx.timeline.t1),
            t1_to_t2a: PhaseTimeline::ms_between(ctx.timeline.t1, ctx.timeline.t2a),
            t2b_to_t4: PhaseTimeline::ms_between(ctx.timeline.t2b, ctx.timeline.t4),
            t0_to_t5: PhaseTimeline::ms_between(ctx.timeline.t0, ctx.timeline.t5),
            t0_to_t6_submit: PhaseTimeline::ms_between(ctx.timeline.t0, ctx.timeline.t6),
            t0_to_t7_present: PhaseTimeline::ms_between(ctx.timeline.t0, ctx.timeline.t7),
            t0_to_first_frame: ctx.timeline.primary_first_frame_ms(),
            t8_to_t9: PhaseTimeline::ms_between(ctx.timeline.t8, ctx.timeline.t9),
            t8_to_t10: PhaseTimeline::ms_between(ctx.timeline.t8, ctx.timeline.t10),
            t8_to_t11: PhaseTimeline::ms_between(ctx.timeline.t8, ctx.timeline.t11),
        },
        result: ctx.result,
        fallback_reason: ctx.fallback_reason,
        memory_bytes: process_footprint_bytes(),
    };
    let Ok(line) = serde_json::to_string(&record) else {
        return;
    };
    if let Some(path) = std::env::var_os("SHOTMARK_DIAGNOSTICS_PATH").map(PathBuf::from) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
        }
    } else {
        eprintln!("[shotmark-diag] {line}");
    }
}

/// Current process memory footprint in bytes:
/// - macOS: `task_vm_info.phys_footprint`
/// - Windows: `PROCESS_MEMORY_COUNTERS.WorkingSetSize`
/// - Linux: `/proc/self/statm` resident set
pub fn process_footprint_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        #[derive(Default)]
        struct TaskVmInfo {
            virtual_size: u64,
            region_count: i32,
            page_size: i32,
            resident_size: u64,
            resident_size_peak: u64,
            device: u64,
            device_peak: u64,
            internal: u64,
            internal_peak: u64,
            external: u64,
            external_peak: u64,
            reusable: u64,
            reusable_peak: u64,
            purgeable_volatile_pmap: u64,
            purgeable_volatile_resident: u64,
            purgeable_volatile_virtual: u64,
            compressed: u64,
            compressed_peak: u64,
            compressed_lifetime: u64,
            phys_footprint: u64,
            min_address: u64,
            max_address: u64,
            ledger_phys_footprint_peak: i64,
            ledger_purgeable_nonvolatile: i64,
            ledger_purgeable_novolatile_compressed: i64,
            ledger_purgeable_volatile: i64,
            ledger_purgeable_volatile_compressed: i64,
            ledger_tag_network_nonvolatile: i64,
            ledger_tag_network_nonvolatile_compressed: i64,
            ledger_tag_network_volatile: i64,
            ledger_tag_network_volatile_compressed: i64,
            ledger_tag_media_footprint: i64,
            ledger_tag_media_footprint_compressed: i64,
            ledger_tag_media_nofootprint: i64,
            ledger_tag_media_nofootprint_compressed: i64,
            ledger_tag_graphics_footprint: i64,
            ledger_tag_graphics_footprint_compressed: i64,
            ledger_tag_graphics_nofootprint: i64,
            ledger_tag_graphics_nofootprint_compressed: i64,
            ledger_tag_neural_footprint: i64,
            ledger_tag_neural_footprint_compressed: i64,
            ledger_tag_neural_nofootprint: i64,
            ledger_tag_neural_nofootprint_compressed: i64,
            ledger_alternate_accounting: u64,
            ledger_alternate_accounting_compressed: u64,
            ledger_page_table: u64,
            ledger_iokit_mapped: u64,
            ledger_wired_mem: u64,
            ledger_neural_footprint: u64,
            ledger_internal: u64,
            ledger_internal_compressed: u64,
        }
        const TASK_VM_INFO: u32 = 22;
        const TASK_VM_INFO_COUNT: u32 =
            (std::mem::size_of::<TaskVmInfo>() / std::mem::size_of::<i32>()) as u32;
        extern "C" {
            fn mach_task_self() -> u32;
            fn task_info(
                target_task: u32,
                flavor: u32,
                task_info_out: *mut TaskVmInfo,
                task_info_out_cnt: *mut u32,
            ) -> i32;
        }
        let mut info = TaskVmInfo::default();
        let mut count = TASK_VM_INFO_COUNT;
        // SAFETY: `info` is valid and `count` matches its 32-bit word count.
        let kr = unsafe { task_info(mach_task_self(), TASK_VM_INFO, &mut info, &mut count) };
        if kr == 0 && info.phys_footprint > 0 {
            Some(info.phys_footprint)
        } else {
            None
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        if ok.as_bool() {
            Some(counters.WorkingSetSize as u64)
        } else {
            None
        }
    }
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        (page_size > 0).then_some(resident_pages * page_size as u64)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_computes_primary_metric_from_max_t5_t6_minus_t0() {
        let t0 = Instant::now();
        let mut tl = PhaseTimeline::start(t0);
        tl.t5 = Some(t0 + std::time::Duration::from_millis(12));
        tl.t6 = Some(t0 + std::time::Duration::from_millis(25));
        let first = tl.primary_first_frame_ms().unwrap();
        assert!((first - 25.0).abs() < 1.0);
    }

    #[test]
    fn process_footprint_reads_positive_bytes() {
        let bytes = process_footprint_bytes().expect("footprint available on host");
        assert!(bytes > 1024 * 1024);
    }
}
