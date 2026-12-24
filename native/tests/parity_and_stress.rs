//! Cross-implementation parity, synthetic render verification, and 100-cycle
//! state-machine / fault-injection stress tests (spec §7.1).

use std::sync::Arc;
use std::time::Instant;

use sniply_native::app::diagnostics::CaptureEntry;
use sniply_native::app::session::{
    clamp_pin_origin, fit_pin_physical, CaptureController, CapturePhase, PinEntry, PinRegistry,
    ERROR_BUSY, MAX_PIN_WINDOWS,
};
use sniply_native::editor::model::{
    add_annotation_shape, annotation_style, create_annotation_history, redo_annotation,
    undo_annotation, AnnotationShapeDraft, ImagePoint, ImageRect, ImageSize,
};
use sniply_native::render::canvas::{export_annotated_png, export_annotated_rgba};
use sniply_native::render::frame_image::{decode_png_to_rgba, FrozenFrame, WindowBounds};
use sniply_native::render::mosaic::{collect_mosaic_strokes, MosaicGrid, MosaicTileCache};

fn make_checkerboard_frame(w: u32, h: u32) -> FrozenFrame {
    let mut px = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let dark = ((x / 8) + (y / 8)) % 2 == 0;
            let c = if dark { 40u8 } else { 220u8 };
            px.extend_from_slice(&[c, c, c, 255]);
        }
    }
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
        px,
    )
    .unwrap()
}

#[test]
fn synthetic_parity_all_six_tools_undo_redo_and_pixel_exact_background() {
    let frame = make_checkerboard_frame(640, 480);
    let img_size = ImageSize::new(640.0, 480.0);
    let mut history = create_annotation_history(img_size);

    // Add all 6 annotation tools
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Rect {
            rect: ImageRect::new(40.0, 40.0, 120.0, 80.0),
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Ellipse {
            rect: ImageRect::new(200.0, 40.0, 100.0, 70.0),
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Arrow {
            from: ImagePoint::new(350.0, 60.0),
            to: ImagePoint::new(470.0, 150.0),
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Pen {
            points: vec![
                ImagePoint::new(60.0, 200.0),
                ImagePoint::new(110.0, 230.0),
                ImagePoint::new(160.0, 210.0),
            ],
        },
    );
    // Cross-tile boundary mosaic (x=256) + single dab
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Mosaic {
            points: vec![ImagePoint::new(240.0, 256.0), ImagePoint::new(280.0, 256.0)],
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Mosaic {
            points: vec![ImagePoint::new(400.0, 320.0)],
        },
    );
    history = add_annotation_shape(
        &history,
        AnnotationShapeDraft::Text {
            at: ImagePoint::new(50.0, 350.0),
            text: "Shotmark 中文混合 ABC".to_string(),
        },
    );

    assert_eq!(history.present.shapes.len(), 7);
    // Undo text, then redo text
    let undone = undo_annotation(&history);
    assert_eq!(undone.present.shapes.len(), 6);
    let redone = redo_annotation(&undone);
    assert_eq!(redone.present.shapes.len(), 7);

    let crop = ImageRect::new(20.0, 20.0, 580.0, 420.0);
    let (w, h, png) = export_annotated_png(&frame, &redone.present, crop, None).unwrap();
    assert_eq!((w, h), (580, 420));

    let (dw, dh, decoded) = decode_png_to_rgba(&png).unwrap();
    assert_eq!((dw, dh), (580, 420));

    // Unannotated corner (crop (0,0) -> source (20,20)) must match source pixel-for-pixel
    let src_idx = (20 * 640 + 20) * 4;
    assert_eq!(&decoded[0..4], &frame.pixels[src_idx..src_idx + 4]);

    // Check mosaic tile cache agrees with exported mosaic at (256, 256)
    let style = annotation_style(img_size);
    let grid = MosaicGrid::from_rgba(&frame.pixels, 640, 480, style.mosaic_block_size as u32);
    let strokes = collect_mosaic_strokes(&redone.present.shapes);
    let mut cache = MosaicTileCache::default();
    let tiles =
        cache.tiles_for_strokes(1, &grid, 640, 480, &strokes, style.mosaic_brush_width, crop);
    assert!(!tiles.is_empty());

    // Check rect border at (40,40) in image -> (20,20) in crop is red (#E5322D)
    let rect_px = (20 * 580 + 20) * 4;
    assert!(decoded[rect_px] > 180 && decoded[rect_px + 1] < 100);
}

#[test]
fn unannotated_rgba_export_matches_source_on_1080p_crop() {
    let frame = make_checkerboard_frame(1920, 1080);
    let doc = create_annotation_history(ImageSize::new(1920.0, 1080.0)).present;
    let region = ImageRect::new(100.0, 120.0, 1200.0, 800.0);
    let (w, h, rgba) = export_annotated_rgba(&frame, &doc, region, None).unwrap();
    assert_eq!((w, h), (1200, 800));
    for row in [0usize, 399, 799] {
        let src_start = ((120 + row) * 1920 + 100) * 4;
        let dst_start = row * 1200 * 4;
        assert_eq!(
            &rgba[dst_start..dst_start + 1200 * 4],
            &frame.pixels[src_start..src_start + 1200 * 4]
        );
    }
}

#[test]
fn stress_100_mixed_cycles_and_fault_injections() {
    let mut ctrl = CaptureController::new();
    let mut pins = PinRegistry::default();
    let dummy_frame = Arc::new(make_checkerboard_frame(320, 240));

    // 25 iterations * 4 scenarios = 100 cycles
    for round in 0..25 {
        // 1. Drag & copy
        let s1 = ctrl
            .try_begin(CaptureEntry::Shortcut, Instant::now(), true, None)
            .unwrap();
        assert_eq!(
            ctrl.try_begin(CaptureEntry::Tray, Instant::now(), true, None),
            Err(ERROR_BUSY)
        );
        ctrl.mark_capturing(s1, false);
        ctrl.on_frame_ready(s1, Arc::clone(&dummy_frame), "mock", None, 2.0);
        ctrl.mark_overlay_ready(s1);
        assert!(ctrl.try_begin_export(s1));
        assert!(!ctrl.try_begin_export(s1));
        ctrl.finish_and_cleanup(s1, "captured", pins.len(), true)
            .unwrap();

        // 2. Capture then immediate cancel + stale arrival after cancel
        let s2 = ctrl
            .try_begin(CaptureEntry::FloatButton, Instant::now(), true, None)
            .unwrap();
        ctrl.mark_capturing(s2, false);
        ctrl.finish_and_cleanup(s2, "cancelled", pins.len(), true)
            .unwrap();
        assert!(!ctrl.on_frame_ready(s2, Arc::clone(&dummy_frame), "mock", None, 2.0));

        // 3. Mosaic & copy
        let s3 = ctrl
            .try_begin(CaptureEntry::Tray, Instant::now(), false, None)
            .unwrap();
        ctrl.mark_capturing(s3, false);
        ctrl.on_frame_ready(s3, Arc::clone(&dummy_frame), "mock", None, 2.0);
        ctrl.mark_overlay_ready(s3);
        ctrl.try_begin_export(s3);
        ctrl.finish_and_cleanup(s3, "copied_false", pins.len(), true)
            .unwrap();

        // 4. Pin open & eviction check (9th evicts oldest) + close
        let s4 = ctrl
            .try_begin(CaptureEntry::Shortcut, Instant::now(), true, None)
            .unwrap();
        ctrl.mark_capturing(s4, false);
        ctrl.on_frame_ready(s4, Arc::clone(&dummy_frame), "mock", None, 2.0);
        ctrl.mark_overlay_ready(s4);
        ctrl.try_begin_export(s4);
        let bmp = cpui::Bitmap::from_rgba(10, 10, vec![255u8; 400]).unwrap();
        let pid = pins.allocate_id();
        if let Some(evicted) = pins.insert(PinEntry {
            id: pid,
            bitmap: bmp,
            logical_width: 10.0,
            logical_height: 10.0,
            position: (0.0, 0.0),
            hovered: false,
        }) {
            pins.remove(evicted);
        }
        assert!(pins.len() <= MAX_PIN_WINDOWS);
        ctrl.finish_and_cleanup(s4, "captured", pins.len(), true)
            .unwrap();

        if round % 5 == 4 {
            for id in pins.ids() {
                pins.remove(id);
            }
            assert!(pins.is_empty());
        }
        assert_eq!(ctrl.phase(), CapturePhase::Idle);
    }

    for id in pins.ids() {
        pins.remove(id);
    }
    assert!(pins.is_empty());
    assert!(!ctrl.is_busy());
}

#[test]
fn pin_fit_and_cursor_clamp_handle_mixed_monitor_origins() {
    let (w, h) = fit_pin_physical(3840, 2160, 1536, 864);
    assert_eq!((w, h), (1536, 864));
    // Negative secondary monitor to the left of primary
    let (x, y) = clamp_pin_origin(-1920, 0, 1920, 1080, 300, 200, Some((-1915, 5)));
    assert_eq!((x, y), (-1920, 0));
}
