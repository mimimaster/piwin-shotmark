//! Full-screen overlay editor driven by `Ui::custom_area` + `App::paint`
//! with CPUI toolbar, inline IME text input, size badge, and selection hint.

use std::sync::Arc;

use cpui::{
    ButtonVariant, Color, CursorIcon, Frame, Key, KeyCode, Rect, Shortcut, Sizing, Style, Theme, Ui,
};
use cpui_icons::IconName;

use crate::app::locale::DesktopLocale;
use crate::app::session::FinishAction;
use crate::editor::geometry::{place_size_badge, place_toolbar, CursorShape, ViewBox};
use crate::editor::gesture::{
    begin_gesture, cursor_for_point, finish_gesture, gesture_draft, gesture_selection,
    preview_shape, selection_contains, update_gesture, GestureContext, GestureEnd, GestureStart,
    ScreenshotGesture,
};
use crate::editor::model::{
    add_annotation_shape, annotation_style, can_redo_annotation, can_undo_annotation,
    create_annotation_history, fit_view_transform, image_to_view_point, image_to_view_rect,
    redo_annotation, undo_annotation, view_to_image_point, AnnotationHistory, AnnotationShape,
    AnnotationShapeDraft, AnnotationTool, ImagePoint, ImageRect, ImageSize, ViewTransform,
};
use crate::platform::{self, shortcut_display_label, PlatformWindowKind};
use crate::render::canvas::{draw_annotation_shapes_on_frame, draw_selection_overlay_on_frame};
use crate::render::frame_image::FrozenFrame;
use crate::render::mosaic::{collect_mosaic_strokes, MosaicGrid, MosaicTileCache};

pub const TAG_OVERLAY_STAGE: u32 = 2001;
const TOOLBAR_GAP: f64 = 8.0;
const SIZE_BADGE_HEIGHT: f64 = 22.0;
const SIZE_BADGE_GAP: f64 = 4.0;
const HANDLE_TOLERANCE_VIEW_PX: f64 = 8.0;
const STROKE_STEP_VIEW_PX: f64 = 1.5;

pub struct TextDraft {
    pub at: ImagePoint,
    pub value: String,
}

pub enum OverlayUiAction {
    None,
    Ready,
    Cancel,
    Finish {
        action: FinishAction,
        selection: ImageRect,
        history: AnnotationHistory,
    },
}

pub struct OverlayEditorState {
    pub session_id: u64,
    pub frame: Arc<FrozenFrame>,
    pub image_size: ImageSize,
    pub history: AnnotationHistory,
    pub selection: Option<ImageRect>,
    pub tool: Option<AnnotationTool>,
    pub gesture: Option<ScreenshotGesture>,
    pub text_draft: Option<TextDraft>,
    pub exporting: bool,
    pub mosaic_grid: Option<MosaicGrid>,
    pub mosaic_cache: MosaicTileCache,
    pub mosaic_rev: u64,
    stage_rev: u64,
    stage_size: (f32, f32),
    toolbar_size: (f32, f32),
    toolbar_rect: Option<Rect>,
    hover_cursor: CursorShape,
    was_pressed: bool,
    configured: bool,
    focused_once: bool,
    ready_reported: bool,
}

impl OverlayEditorState {
    pub fn new(session_id: u64, frame: Arc<FrozenFrame>) -> Self {
        let image_size = ImageSize::new(frame.pixel_width as f64, frame.pixel_height as f64);
        Self {
            session_id,
            frame,
            image_size,
            history: create_annotation_history(image_size),
            selection: None,
            tool: None,
            gesture: None,
            text_draft: None,
            exporting: false,
            mosaic_grid: None,
            mosaic_cache: MosaicTileCache::default(),
            mosaic_rev: 1,
            stage_rev: 1,
            stage_size: (0.0, 0.0),
            toolbar_size: (380.0, 36.0),
            toolbar_rect: None,
            hover_cursor: CursorShape::Crosshair,
            was_pressed: false,
            configured: false,
            focused_once: false,
            ready_reported: false,
        }
    }

    fn bump_stage(&mut self) {
        self.stage_rev = self.stage_rev.wrapping_add(1);
    }

    fn bump_mosaic(&mut self) {
        self.mosaic_rev = self.mosaic_rev.wrapping_add(1);
        self.stage_rev = self.stage_rev.wrapping_add(1);
    }

    fn ensure_mosaic_grid(&mut self) {
        if self.mosaic_grid.is_none() {
            let style = annotation_style(self.image_size);
            self.mosaic_grid = Some(MosaicGrid::from_rgba(
                &self.frame.pixels,
                self.frame.pixel_width,
                self.frame.pixel_height,
                style.mosaic_block_size as u32,
            ));
        }
    }

    fn transform(&self) -> ViewTransform {
        fit_view_transform(
            self.image_size,
            ImageSize::new(self.stage_size.0 as f64, self.stage_size.1 as f64),
        )
    }

    fn gesture_context(&self, transform: ViewTransform) -> GestureContext {
        GestureContext {
            image: self.image_size,
            selection: self.selection,
            tool: self.tool,
            has_marks: !self.history.present.shapes.is_empty(),
            handle_tolerance: HANDLE_TOLERANCE_VIEW_PX / transform.scale,
            min_stroke_distance: STROKE_STEP_VIEW_PX / transform.scale,
        }
    }

    fn commit_text(&mut self) {
        let Some(draft) = self.text_draft.take() else {
            return;
        };
        let next = add_annotation_shape(
            &self.history,
            AnnotationShapeDraft::Text {
                at: draft.at,
                text: draft.value,
            },
        );
        self.history = next;
        self.bump_stage();
    }

    fn choose_tool(&mut self, next: AnnotationTool) {
        if self.selection.is_none() {
            return;
        }
        self.commit_text();
        if self.tool == Some(next) {
            self.tool = None;
        } else {
            if next == AnnotationTool::Mosaic {
                self.ensure_mosaic_grid();
            }
            self.tool = Some(next);
        }
        self.bump_stage();
    }

    fn back_to_step_one(&mut self) {
        self.selection = None;
        self.tool = None;
        self.text_draft = None;
        self.gesture = None;
        self.history = create_annotation_history(self.image_size);
        self.bump_mosaic();
    }

    fn trigger_finish(&mut self, action: FinishAction) -> OverlayUiAction {
        if self.exporting {
            return OverlayUiAction::None;
        }
        let Some(selection) = self.selection else {
            return OverlayUiAction::None;
        };
        self.commit_text();
        self.exporting = true;
        OverlayUiAction::Finish {
            action,
            selection,
            history: self.history.clone(),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>, locale: DesktopLocale) -> OverlayUiAction {
        if !self.configured {
            self.configured = true;
            use cpui::raw_window_handle::HasWindowHandle;
            if let Ok(handle) = ui.window_handle() {
                let _ = platform::configure_window(handle.as_raw(), PlatformWindowKind::Overlay);
            }
        }
        if !self.focused_once {
            self.focused_once = true;
            ui.focus_window();
        }

        let win_size = ui.window_size();
        if (win_size.0 - self.stage_size.0).abs() > 0.5
            || (win_size.1 - self.stage_size.1).abs() > 0.5
        {
            self.stage_size = win_size;
            self.bump_stage();
        }

        let transform = self.transform();
        let mut action = if !self.ready_reported {
            self.ready_reported = true;
            OverlayUiAction::Ready
        } else {
            OverlayUiAction::None
        };

        // 1. Full-screen drawing area (declared first so toolbar/text field sit on top)
        let stage = ui
            .custom_area(TAG_OVERLAY_STAGE, Sizing::FILL, Sizing::FILL)
            .opaque()
            .revision(self.stage_rev)
            .track_pointer()
            .focusable()
            .response();

        // 2. Pointer & gesture handling on stage (blocked inside toolbar rect)
        let pointer_pos = ui.pointer();
        let over_toolbar = pointer_pos
            .zip(self.toolbar_rect)
            .is_some_and(|((x, y), rect)| rect.contains(x, y));
        let pointer_view = pointer_pos.map(|(x, y)| ImagePoint::new(x as f64, y as f64));
        let pointer_image = pointer_view.map(|p| view_to_image_point(p, transform));
        let just_pressed = !over_toolbar && stage.pressed() && !self.was_pressed;
        self.was_pressed = !over_toolbar && stage.pressed();

        if !over_toolbar && stage.secondary_clicked() {
            if self.text_draft.is_some() {
                self.text_draft = None;
                self.bump_stage();
            } else if self.selection.is_some() {
                self.back_to_step_one();
            } else {
                return OverlayUiAction::Cancel;
            }
        } else if just_pressed {
            if self.text_draft.is_some() {
                // Clicking away from the text field commits it; next click draws.
                self.commit_text();
            } else if let Some(pt) = pointer_image {
                let ctx = self.gesture_context(transform);
                match begin_gesture(&ctx, pt) {
                    GestureStart::Text { at } => {
                        self.text_draft = Some(TextDraft {
                            at,
                            value: String::new(),
                        });
                        self.bump_stage();
                    }
                    GestureStart::Gesture(g) => {
                        if matches!(
                            g,
                            ScreenshotGesture::Stroke {
                                tool: crate::editor::gesture::StrokeTool::Mosaic,
                                ..
                            }
                        ) {
                            self.ensure_mosaic_grid();
                        }
                        self.gesture = Some(g);
                        self.bump_mosaic();
                    }
                    GestureStart::None => {}
                }
            }
        } else if stage.pressed() {
            if let (Some(g), Some(pt)) = (self.gesture.as_ref(), pointer_image) {
                let ctx = self.gesture_context(transform);
                let updated = update_gesture(g, pt, &ctx);
                if &updated != g {
                    let is_mosaic = matches!(
                        updated,
                        ScreenshotGesture::Stroke {
                            tool: crate::editor::gesture::StrokeTool::Mosaic,
                            ..
                        }
                    );
                    self.gesture = Some(updated);
                    if is_mosaic {
                        self.bump_mosaic();
                    } else {
                        self.bump_stage();
                    }
                }
            }
        } else if stage.released() {
            if let Some(g) = self.gesture.take() {
                let end = finish_gesture(&g, self.image_size);
                match end {
                    GestureEnd::Selection(sel) => {
                        self.selection = Some(sel);
                        self.bump_stage();
                    }
                    GestureEnd::Finish => {
                        action = self.trigger_finish(FinishAction::CopyOnly);
                    }
                    GestureEnd::Mark(draft) => {
                        let is_mosaic = matches!(draft, AnnotationShapeDraft::Mosaic { .. });
                        self.history = add_annotation_shape(&self.history, draft);
                        if is_mosaic {
                            self.bump_mosaic();
                        } else {
                            self.bump_stage();
                        }
                    }
                    GestureEnd::None => {
                        self.bump_stage();
                    }
                }
            }
        } else if self.gesture.is_some() {
            // Pointer cancelled or window lost focus mid-drag: end active gesture cleanly.
            self.gesture = None;
            self.bump_stage();
        } else if !over_toolbar && stage.double_clicked() {
            if self.tool != Some(AnnotationTool::Text) {
                if let Some(pt) = pointer_image {
                    if selection_contains(self.selection, pt) {
                        action = self.trigger_finish(FinishAction::CopyOnly);
                    }
                }
            }
        } else if stage.hovered() {
            if let Some(pt) = pointer_image {
                let ctx = self.gesture_context(transform);
                self.hover_cursor = cursor_for_point(&ctx, pt);
            }
        }

        if stage.hovered() || stage.pressed() {
            let icon = if matches!(self.gesture, Some(ScreenshotGesture::Move { .. })) {
                CursorIcon::Move
            } else {
                map_cursor(self.hover_cursor)
            };
            ui.set_cursor(icon);
        }

        // 3. Selection hint (before first selection)
        if self.selection.is_none() && self.gesture.is_none() {
            ui.container(
                Style::row()
                    .absolute()
                    .top(20)
                    .left((self.stage_size.0 * 0.5 - 190.0).max(16.0))
                    .px(14)
                    .py(7)
                    .rounded(8)
                    .bg(Color::hex(0x18181B).alpha(0.86)),
            )
            .children(|ui| {
                ui.text(locale.select_hint())
                    .text_sm()
                    .text_color(Color::hex(0xFFFFFF));
            });
        }

        // 4. Size badge
        let shown_selection =
            gesture_selection(self.gesture.as_ref(), self.selection, self.image_size);
        if let Some(sel) = shown_selection {
            let view_rect = image_to_view_rect(sel, transform);
            let (bx, by) =
                place_size_badge(ViewBox::from(view_rect), SIZE_BADGE_HEIGHT, SIZE_BADGE_GAP);
            ui.container(
                Style::row()
                    .absolute()
                    .left(bx as f32)
                    .top(by as f32)
                    .h(SIZE_BADGE_HEIGHT as f32)
                    .px(8)
                    .rounded(4)
                    .bg(Color::hex(0x18181B).alpha(0.84)),
            )
            .children(|ui| {
                ui.text(format!(
                    "{} × {}",
                    crate::editor::model::js_round(sel.width) as i64,
                    crate::editor::model::js_round(sel.height) as i64
                ))
                .text_sm()
                .text_color(Color::hex(0xFFFFFF));
            });
        }

        // 5. Inline text input (IME-aware, WYSIWYG font size & annotation color)
        let mut discard_text = false;
        let mut submit_text = false;
        if let Some(draft) = self.text_draft.as_mut() {
            let anchor = image_to_view_point(draft.at, transform);
            let style = annotation_style(self.image_size);
            let font_px = (style.font_size * transform.scale) as f32;
            let text_scale = ui.theme().text_scale.max(0.5);
            let input_theme = Theme {
                foreground: Color::hex(style.color_hex),
                muted_foreground: Color::hex(0x71717A),
                accent: Color::hex(style.color_hex),
                selection: Color::hex(style.color_hex).alpha(0.22),
                ..Theme::light().with_font_size((font_px / text_scale).max(8.0))
            };
            let box_w = (font_px * 11.0).clamp(220.0, 480.0);
            let pad_x = 6.0f32;
            let pad_y = 3.0f32;
            let border_w = 1.5f32;
            let left = (anchor.x as f32 - pad_x - border_w).clamp(
                4.0,
                (self.stage_size.0 - box_w - pad_x * 2.0 - 8.0).max(4.0),
            );
            let top = (anchor.y as f32 - pad_y - border_w)
                .clamp(4.0, (self.stage_size.1 - font_px * 1.5 - 8.0).max(4.0));
            ui.with_theme(input_theme, |ui| {
                ui.container(
                    Style::row()
                        .absolute()
                        .left(left)
                        .top(top)
                        .px(pad_x)
                        .py(pad_y)
                        .rounded(4)
                        .bg(Color::hex(0xFFFFFF).alpha(0.94))
                        .border(border_w, Color::hex(style.color_hex)),
                )
                .children(|ui| {
                    let input = ui
                        .text_input(&mut draft.value)
                        .placeholder(locale.text_placeholder())
                        .unframed()
                        .autofocus()
                        .w(box_w)
                        .response();
                    if input.submitted() {
                        submit_text = true;
                    }
                    if input.secondary_clicked() || ui.key_pressed(Key::Escape) {
                        discard_text = true;
                    }
                });
            });
        }
        if submit_text {
            self.commit_text();
        } else if discard_text {
            self.text_draft = None;
            self.bump_stage();
        }

        // 6. Floating annotation toolbar
        let adjusting_region = self.gesture.as_ref().is_some_and(|g| {
            matches!(
                g,
                ScreenshotGesture::Select { .. }
                    | ScreenshotGesture::Move { .. }
                    | ScreenshotGesture::Resize { .. }
            ) || (matches!(g, ScreenshotGesture::Outside { .. })
                && shown_selection != self.selection)
        });
        if let (Some(sel), false) = (self.selection, adjusting_region) {
            let sel_view = ViewBox::from(image_to_view_rect(sel, transform));
            let (tx, ty) = place_toolbar(
                sel_view,
                (self.toolbar_size.0 as f64, self.toolbar_size.1 as f64),
                (self.stage_size.0 as f64, self.stage_size.1 as f64),
                TOOLBAR_GAP,
            );

            let ((), bar_resp) = ui
                .container(
                    Style::row()
                        .absolute()
                        .left(tx as f32)
                        .top(ty as f32)
                        .px(6)
                        .py(4)
                        .gap(4)
                        .rounded(8)
                        .bg(Color::hex(0x1E1D1C).alpha(0.95))
                        .border(1.0, Color::hex(0xFFFFFF).alpha(0.14)),
                )
                .children_with_response(|ui| {
                    for tool in AnnotationTool::ALL {
                        let active = self.tool == Some(tool);
                        let icon = icon_for_tool(tool);
                        let label = format!("{}  {}", locale.tool_name(tool), tool.shortcut_char());
                        let mut btn = ui
                            .button(&label)
                            .icon(icon)
                            .icon_only()
                            .small()
                            .tooltip(&label);
                        btn = if active {
                            btn.variant(ButtonVariant::Primary)
                        } else {
                            btn.ghost()
                        };
                        if btn.clicked() {
                            self.choose_tool(tool);
                        }
                    }

                    // Divider
                    ui.container(
                        Style::default()
                            .w(1)
                            .h(18)
                            .bg(Color::hex(0xFFFFFF).alpha(0.18)),
                    )
                    .children(|_| {});

                    let undo_chord = if cfg!(target_os = "macos") {
                        "⌘Z"
                    } else {
                        "Ctrl+Z"
                    };
                    let undo_tip = locale.undo_label(undo_chord);
                    let can_undo = can_undo_annotation(&self.history);
                    if ui
                        .button(&undo_tip)
                        .icon(IconName::Undo)
                        .icon_only()
                        .small()
                        .ghost()
                        .disabled(!can_undo)
                        .tooltip(&undo_tip)
                        .clicked()
                    {
                        self.history = undo_annotation(&self.history);
                        self.bump_mosaic();
                    }

                    ui.container(
                        Style::default()
                            .w(1)
                            .h(18)
                            .bg(Color::hex(0xFFFFFF).alpha(0.18)),
                    )
                    .children(|_| {});

                    let pin_tip = locale.pin_label();
                    if ui
                        .button(pin_tip)
                        .icon(IconName::Pin)
                        .icon_only()
                        .small()
                        .ghost()
                        .disabled(self.exporting)
                        .tooltip(pin_tip)
                        .clicked()
                    {
                        action = self.trigger_finish(FinishAction::CopyAndPin);
                    }

                    let cancel_tip = locale.cancel_label();
                    if ui
                        .button(cancel_tip)
                        .icon(IconName::Close)
                        .icon_only()
                        .small()
                        .ghost()
                        .tooltip(cancel_tip)
                        .clicked()
                    {
                        action = OverlayUiAction::Cancel;
                    }

                    let done_tip = locale.done_label();
                    if ui
                        .button(done_tip)
                        .icon(IconName::Check)
                        .icon_only()
                        .small()
                        .variant(ButtonVariant::Primary)
                        .disabled(self.exporting)
                        .tooltip(done_tip)
                        .clicked()
                    {
                        action = self.trigger_finish(FinishAction::CopyOnly);
                    }
                });

            let rect = bar_resp.rect();
            if rect.w > 1.0 && rect.h > 1.0 {
                self.toolbar_size = (rect.w, rect.h);
                self.toolbar_rect = Some(rect);
            }
        } else {
            self.toolbar_rect = None;
        }

        // 7. Global editor keyboard shortcuts (ignored while TextInput claims EDITING)
        if self.text_draft.is_none() && matches!(action, OverlayUiAction::None) {
            if ui.shortcut_pressed(Shortcut::command('z').shift()) {
                if can_redo_annotation(&self.history) {
                    self.history = redo_annotation(&self.history);
                    self.bump_mosaic();
                }
            } else if ui.shortcut_pressed(Shortcut::command('z')) {
                if can_undo_annotation(&self.history) {
                    self.history = undo_annotation(&self.history);
                    self.bump_mosaic();
                }
            } else if ui.key_pressed(Key::Escape) {
                action = OverlayUiAction::Cancel;
            } else if ui.key_pressed(Key::Enter) {
                action = self.trigger_finish(FinishAction::CopyOnly);
            } else if self.selection.is_some() && self.tool.is_none() {
                let mut nudge: Option<(f64, f64)> = None;
                for (key, dx, dy) in [
                    (Key::Left, -1.0, 0.0),
                    (Key::Right, 1.0, 0.0),
                    (Key::Up, 0.0, -1.0),
                    (Key::Down, 0.0, 1.0),
                ] {
                    if ui.shortcut_pressed(Shortcut::new(key).shift()) {
                        nudge = Some((dx * 10.0, dy * 10.0));
                        break;
                    } else if ui.key_pressed(key) {
                        nudge = Some((dx, dy));
                        break;
                    }
                }
                if let (Some((dx, dy)), Some(sel)) = (nudge, self.selection) {
                    let step = ImagePoint::new(
                        crate::editor::model::js_round(dx / transform.scale),
                        crate::editor::model::js_round(dy / transform.scale),
                    );
                    self.selection = Some(crate::editor::geometry::move_selection(
                        sel,
                        step,
                        self.image_size,
                    ));
                    self.bump_stage();
                }
            }

            if self.selection.is_some() && matches!(action, OverlayUiAction::None) {
                for tool in AnnotationTool::ALL {
                    let ch = tool.shortcut_char().to_ascii_lowercase();
                    if ui.shortcut_pressed(Shortcut::new(KeyCode::Char(ch))) {
                        self.choose_tool(tool);
                        break;
                    }
                }
            }
        }

        // Keep unused import suppressed cleanly across platforms
        let _ = shortcut_display_label();

        action
    }

    pub fn paint(&mut self, frame: &mut Frame<'_>, rect: Rect) {
        let transform = self.transform();
        let image_box = Rect::new(
            transform.offset_x as f32,
            transform.offset_y as f32,
            (self.image_size.width * transform.scale) as f32,
            (self.image_size.height * transform.scale) as f32,
        );
        let clip = rect.intersect(image_box);
        if clip.w <= 0.0 || clip.h <= 0.0 {
            return;
        }

        // 1. Frozen screenshot background
        frame.pixels_scaled(
            image_box,
            self.frame.pixel_width,
            self.frame.pixel_height,
            &self.frame.pixels,
            clip,
        );

        // Collect committed + active draft shapes
        let draft = preview_shape(gesture_draft(self.gesture.as_ref(), self.image_size));
        let mut all_shapes: Vec<AnnotationShape> =
            Vec::with_capacity(self.history.present.shapes.len() + 1);
        all_shapes.extend(self.history.present.shapes.iter().cloned());
        if let Some(d) = draft {
            all_shapes.push(d);
        }

        let style = annotation_style(self.image_size);

        // 2. Mosaic layer (below vector & text shapes)
        let mosaic_strokes = collect_mosaic_strokes(&all_shapes);
        if !mosaic_strokes.is_empty() {
            if self.mosaic_grid.is_none() {
                self.mosaic_grid = Some(MosaicGrid::from_rgba(
                    &self.frame.pixels,
                    self.frame.pixel_width,
                    self.frame.pixel_height,
                    style.mosaic_block_size as u32,
                ));
            }
            if let Some(grid) = self.mosaic_grid.as_ref() {
                let vis_img_tl =
                    view_to_image_point(ImagePoint::new(clip.x as f64, clip.y as f64), transform);
                let vis_img_br = view_to_image_point(
                    ImagePoint::new((clip.x + clip.w) as f64, (clip.y + clip.h) as f64),
                    transform,
                );
                let region = ImageRect::new(
                    vis_img_tl.x.max(0.0),
                    vis_img_tl.y.max(0.0),
                    (vis_img_br.x - vis_img_tl.x).max(0.0),
                    (vis_img_br.y - vis_img_tl.y).max(0.0),
                );
                let tiles = self.mosaic_cache.tiles_for_strokes(
                    self.mosaic_rev,
                    grid,
                    self.frame.pixel_width,
                    self.frame.pixel_height,
                    &mosaic_strokes,
                    style.mosaic_brush_width,
                    region,
                );
                for tile in tiles {
                    if let Some(tile_rgba) = tile.rgba.as_ref() {
                        let dst = image_to_view_rect(
                            ImageRect::new(
                                tile.x as f64,
                                tile.y as f64,
                                tile.width as f64,
                                tile.height as f64,
                            ),
                            transform,
                        );
                        frame.pixels_scaled(
                            Rect::new(
                                dst.x as f32,
                                dst.y as f32,
                                dst.width as f32,
                                dst.height as f32,
                            ),
                            tile.width,
                            tile.height,
                            tile_rgba,
                            clip,
                        );
                    }
                }
            }
        }

        // 3. Committed + draft vector & text shapes
        draw_annotation_shapes_on_frame(frame, &all_shapes, &style, transform, clip);

        // 4. Dim mask + selection border + handles
        let shown_selection =
            gesture_selection(self.gesture.as_ref(), self.selection, self.image_size);
        let show_handles = self.tool.is_none() && self.history.present.shapes.is_empty();
        draw_selection_overlay_on_frame(frame, image_box, shown_selection, transform, show_handles);
    }
}

fn icon_for_tool(tool: AnnotationTool) -> IconName {
    match tool {
        AnnotationTool::Rect => IconName::WindowMaximize,
        AnnotationTool::Ellipse => IconName::Circle,
        AnnotationTool::Arrow => IconName::ArrowUpRight,
        AnnotationTool::Pen => IconName::Edit,
        AnnotationTool::Mosaic => IconName::Modules,
        AnnotationTool::Text => IconName::Type,
    }
}

fn map_cursor(cursor: CursorShape) -> CursorIcon {
    match cursor {
        CursorShape::Crosshair => CursorIcon::Crosshair,
        CursorShape::Move => CursorIcon::Move,
        CursorShape::Pointer => CursorIcon::Pointer,
        CursorShape::Text => CursorIcon::Text,
        CursorShape::NsResize => CursorIcon::ResizeVertical,
        CursorShape::EwResize => CursorIcon::ResizeHorizontal,
        CursorShape::NeswResize => CursorIcon::ResizeNesw,
        CursorShape::NwseResize => CursorIcon::ResizeNwse,
    }
}
