//! Full CPUI `Offscreen` + `Context` interactive UI tests for:
//! - OverlayEditorState (first-frame render, region drag, R/T tools, IME/TextInput
//!   not triggering tool shortcuts, Cmd+Z undo, Enter/Esc, right-click 3-step cancel)
//! - Pin window rendering & Escape close

use std::sync::Arc;

use cpui::{App, Bitmap, Context, Frame, Key, Offscreen, Rect, Shortcut, Theme, Ui};
use sniply_native::app::locale::DesktopLocale;
use sniply_native::app::session::{FinishAction, PinEntry};
use sniply_native::editor::model::{AnnotationShape, AnnotationTool, ImageRect};
use sniply_native::render::frame_image::{FrozenFrame, WindowBounds};
use sniply_native::ui::overlay_window::{OverlayEditorState, OverlayUiAction, TAG_OVERLAY_STAGE};
use sniply_native::ui::pin_window::render_pin_ui;

fn make_frame(w: u32, h: u32) -> Arc<FrozenFrame> {
    let mut px = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            let r = if (x / 16 + y / 16) % 2 == 0 { 60 } else { 200 };
            px.extend_from_slice(&[r, r, r, 255]);
        }
    }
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
            px,
        )
        .unwrap(),
    )
}

struct OverlayHarness {
    editor: OverlayEditorState,
    actions: Vec<OverlayUiAction>,
}

impl App for OverlayHarness {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let act = self.editor.ui(ui, DesktopLocale::ZhCn);
        if !matches!(act, OverlayUiAction::None) {
            self.actions.push(act);
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == TAG_OVERLAY_STAGE {
            self.editor.paint(frame, rect);
        }
    }
}

#[test]
fn overlay_end_to_end_select_annotate_text_undo_and_finish() {
    let mut target = Offscreen::new(800.0, 600.0, 1.0).unwrap();
    let mut ctx = Context::new(Theme::dark());
    let mut app = OverlayHarness {
        editor: OverlayEditorState::new(1, make_frame(800, 600)),
        actions: Vec::new(),
    };

    // Frame 1: ready reported + frozen pixels painted
    ctx.frame(&mut target, &mut app);
    assert!(matches!(app.actions.as_slice(), [OverlayUiAction::Ready]));
    app.actions.clear();

    // Drag selection from (100, 100) to (400, 350)
    ctx.input.pointer = Some((100.0, 100.0));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut target, &mut app);

    ctx.input.pointer = Some((400.0, 350.0));
    ctx.frame(&mut target, &mut app);

    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut target, &mut app);
    assert_eq!(
        app.editor.selection,
        Some(ImageRect::new(100.0, 100.0, 300.0, 250.0))
    );

    // Press 'r' to activate Rect tool, draw rect inside selection
    ctx.input.push_shortcut(Shortcut::new('r'));
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.editor.tool, Some(AnnotationTool::Rect));

    ctx.input.pointer = Some((140.0, 140.0));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut target, &mut app);

    ctx.input.pointer = Some((260.0, 220.0));
    ctx.frame(&mut target, &mut app);

    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.editor.history.present.shapes.len(), 1);
    assert!(matches!(
        app.editor.history.present.shapes[0],
        AnnotationShape::Rect { .. }
    ));

    // Press 't' to activate Text tool, click inside selection, type "R测试" (with 'r' inside text!)
    ctx.input.push_shortcut(Shortcut::new('t'));
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.editor.tool, Some(AnnotationTool::Text));

    ctx.input.pointer = Some((160.0, 250.0));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut target, &mut app);
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut target, &mut app);
    assert!(app.editor.text_draft.is_some());

    // Type 'R' + "测试": must NOT switch tool to Rect!
    ctx.input.text.push_str("R测试");
    ctx.input.push_shortcut(Shortcut::new('r'));
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.editor.tool, Some(AnnotationTool::Text));
    assert!(ctx.theme().is_dark());
    let snap = target.snapshot();
    let has_red_glyph_in_box = (245..285usize).any(|y| {
        (158..280usize).any(|x| {
            let px = snap.pixels[y * snap.width as usize + x];
            let r = (px >> 16) & 0xff;
            let g = (px >> 8) & 0xff;
            let b = px & 0xff;
            r > 180 && g < 100 && b < 100
        })
    });
    assert!(
        has_red_glyph_in_box,
        "text input must render visible annotation-colored glyphs in dark theme"
    );

    // Commit text with Enter
    ctx.input.push_key(Key::Enter);
    ctx.frame(&mut target, &mut app);
    assert!(app.editor.text_draft.is_none());
    assert_eq!(app.editor.history.present.shapes.len(), 2);

    // Undo text with Cmd+Z -> 1 shape left, selection preserved
    ctx.input.push_shortcut(Shortcut::command('z'));
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.editor.history.present.shapes.len(), 1);
    assert_eq!(
        app.editor.selection,
        Some(ImageRect::new(100.0, 100.0, 300.0, 250.0))
    );

    // Press Enter -> Finish CopyOnly
    ctx.input.push_key(Key::Enter);
    ctx.frame(&mut target, &mut app);
    assert!(matches!(
        app.actions.last(),
        Some(OverlayUiAction::Finish {
            action: FinishAction::CopyOnly,
            ..
        })
    ));
}

#[test]
fn overlay_right_click_cancels_in_three_step_order() {
    let mut target = Offscreen::new(600.0, 400.0, 1.0).unwrap();
    let mut ctx = Context::new(Theme::dark());
    let mut app = OverlayHarness {
        editor: OverlayEditorState::new(2, make_frame(600, 400)),
        actions: Vec::new(),
    };
    ctx.frame(&mut target, &mut app);
    app.actions.clear();

    // Select region + open text draft
    app.editor.selection = Some(ImageRect::new(50.0, 50.0, 200.0, 150.0));
    app.editor.tool = Some(AnnotationTool::Text);
    app.editor.text_draft = Some(sniply_native::ui::overlay_window::TextDraft {
        at: sniply_native::editor::model::ImagePoint::new(80.0, 80.0),
        value: "abc".into(),
    });
    ctx.frame(&mut target, &mut app);

    // 1st right-click discards text draft
    ctx.input.pointer = Some((150.0, 150.0));
    ctx.input.secondary = true;
    ctx.frame(&mut target, &mut app);
    assert!(app.editor.text_draft.is_none());
    assert!(app.editor.selection.is_some());
    assert!(app.actions.is_empty());

    // 2nd right-click clears selection back to step 1
    ctx.input.pointer = Some((150.0, 150.0));
    ctx.input.secondary = true;
    ctx.frame(&mut target, &mut app);
    assert!(app.editor.selection.is_none());
    assert!(app.actions.is_empty());

    // 3rd right-click cancels session
    ctx.input.pointer = Some((150.0, 150.0));
    ctx.input.secondary = true;
    ctx.frame(&mut target, &mut app);
    assert!(matches!(app.actions.last(), Some(OverlayUiAction::Cancel)));
}

struct PinHarness {
    entry: PinEntry,
    configured: bool,
    closed: bool,
}

impl App for PinHarness {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if render_pin_ui(
            ui,
            &mut self.entry,
            &mut self.configured,
            DesktopLocale::ZhCn,
        ) {
            self.closed = true;
        }
    }
}

#[test]
fn pin_window_renders_and_closes_on_escape() {
    let mut target = Offscreen::new(120.0, 80.0, 1.0).unwrap();
    let mut ctx = Context::new(Theme::dark());
    let bmp = Bitmap::from_rgba(120, 80, vec![255u8; 120 * 80 * 4]).unwrap();
    let mut app = PinHarness {
        entry: PinEntry {
            id: 1,
            bitmap: bmp,
            logical_width: 120.0,
            logical_height: 80.0,
            position: (100.0, 100.0),
            hovered: false,
        },
        configured: false,
        closed: false,
    };

    ctx.frame(&mut target, &mut app);
    assert!(!app.closed);

    ctx.input.push_key(Key::Escape);
    ctx.frame(&mut target, &mut app);
    assert!(app.closed);
}
