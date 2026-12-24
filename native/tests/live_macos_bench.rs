//! Real-host macOS ScreenCaptureKit + export + NSPasteboard round-trip smoke benchmark.
//! Marked `#[ignore]` so CI does not require a live desktop session or overwrite clipboard.

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn live_macos_sck_export_and_clipboard_bench() {
    use std::process::Command;
    use std::time::Instant;

    use sniply_native::app::diagnostics::process_footprint_bytes;
    use sniply_native::app::session::CaptureAuthorization;
    use sniply_native::editor::model::{
        add_annotation_shape, create_annotation_history, AnnotationShapeDraft, ImagePoint,
        ImageRect, ImageSize,
    };
    use sniply_native::platform::{
        capture_under_cursor, copy_image_to_clipboard, preflight_access, CaptureAttempt,
    };
    use sniply_native::render::canvas::export_annotated_rgba;
    use sniply_native::render::frame_image::encode_rgba_png;

    assert_eq!(
        preflight_access(),
        CaptureAuthorization::Authorized,
        "TCC Screen Recording must be granted"
    );

    let mut capture_times_ms = Vec::new();
    let mut last_frame = None;
    let mut backend_name = "";

    // Warmup + 10 timed captures via real ScreenCaptureKit
    for i in 0..12 {
        let t0 = Instant::now();
        let attempt = capture_under_cursor(&[]);
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        match attempt {
            CaptureAttempt::Frame {
                frame,
                backend,
                fallback_reason,
                scale,
            } => {
                assert!(
                    fallback_reason.is_none(),
                    "unexpected fallback: {fallback_reason:?}"
                );
                backend_name = backend;
                if i >= 2 {
                    capture_times_ms.push(dt);
                }
                if i == 11 {
                    println!(
                        "captured frame: {}x{}, scale={}, backend={}",
                        frame.pixel_width, frame.pixel_height, scale, backend
                    );
                    last_frame = Some(frame);
                }
            }
            other => panic!(
                "capture failed: {}",
                match other {
                    CaptureAttempt::Failed(e) => e,
                    CaptureAttempt::Denied => "denied".into(),
                    CaptureAttempt::NeedsFloatHideFallback => "needs_float_hide".into(),
                    _ => "other".into(),
                }
            ),
        }
    }

    capture_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = capture_times_ms[capture_times_ms.len() / 2];
    let p95 = capture_times_ms[(capture_times_ms.len() * 95 / 100).min(capture_times_ms.len() - 1)];
    println!("SCK capture (10 runs) backend={backend_name}: P50={p50:.2} ms, P95={p95:.2} ms, max={:.2} ms", capture_times_ms.last().unwrap());

    let frame = last_frame.unwrap();
    let img_size = ImageSize::new(frame.pixel_width as f64, frame.pixel_height as f64);
    let mut history = create_annotation_history(img_size);
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Rect {
            rect: ImageRect::new(40.0, 40.0, 300.0, 200.0),
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Mosaic {
            points: vec![ImagePoint::new(100.0, 100.0), ImagePoint::new(220.0, 160.0)],
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Text {
            at: ImagePoint::new(80.0, 260.0),
            text: "Shotmark 实机测试".to_string(),
        },
    );

    // Export 1200x800 crop + write clipboard
    let crop_w = 1200.0_f64.min(img_size.width);
    let crop_h = 800.0_f64.min(img_size.height);
    let t_exp = Instant::now();
    let (ew, eh, rgba) = export_annotated_rgba(
        &frame,
        &history.present,
        ImageRect::new(0.0, 0.0, crop_w, crop_h),
        None,
    )
    .unwrap();
    let png = encode_rgba_png(ew, eh, &rgba).unwrap();
    let exp_ms = t_exp.elapsed().as_secs_f64() * 1000.0;

    let t_clip = Instant::now();
    copy_image_to_clipboard(ew, eh, &rgba, &png).unwrap();
    let clip_ms = t_clip.elapsed().as_secs_f64() * 1000.0;
    println!("export 1200x800 ({ew}x{eh}, {} bytes PNG): export={exp_ms:.2} ms, clipboard_write={clip_ms:.2} ms", png.len());

    // Independent external reader verifies both PNG & TIFF on NSPasteboard
    let out = Command::new("swift")
        .args([
            "-e",
            r#"
import AppKit
let pb = NSPasteboard.general
let png = pb.data(forType: .png)
let tiff = pb.data(forType: .tiff)
print("PASTEBOARD png=\(png?.count ?? 0) tiff=\(tiff?.count ?? 0)")
if (png?.count ?? 0) == 0 || (tiff?.count ?? 0) == 0 { exit(1) }
"#,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "external pasteboard check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    println!("{}", String::from_utf8_lossy(&out.stdout).trim());

    if let Some(fp) = process_footprint_bytes() {
        println!(
            "bench process footprint: {:.2} MiB",
            fp as f64 / (1024.0 * 1024.0)
        );
    }
}
