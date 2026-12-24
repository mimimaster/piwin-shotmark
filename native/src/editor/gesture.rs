//! What a press, drag and release mean on the capture editor (spec §12.6).

use super::geometry::{
    hit_test_selection, move_selection, normalize_selection, resize_selection, whole_image,
    CursorShape, SelectionHandle, SelectionHit,
};
use super::model::{
    append_stroke_point, clamp_point_to_image, clamp_point_to_rect, rect_from_points,
    AnnotationShape, AnnotationShapeDraft, AnnotationTool, ImagePoint, ImageRect, ImageSize,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeTool {
    Rect,
    Ellipse,
    Arrow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeTool {
    Pen,
    Mosaic,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScreenshotGesture {
    Select {
        from: ImagePoint,
        to: ImagePoint,
    },
    Move {
        start: ImageRect,
        origin: ImagePoint,
        to: ImagePoint,
    },
    Resize {
        start: ImageRect,
        handle: SelectionHandle,
        origin: ImagePoint,
        to: ImagePoint,
    },
    Shape {
        tool: ShapeTool,
        from: ImagePoint,
        to: ImagePoint,
    },
    Stroke {
        tool: StrokeTool,
        points: Vec<ImagePoint>,
    },
    Outside {
        from: ImagePoint,
        to: ImagePoint,
        can_reselect: bool,
        click_slop: f64,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct GestureContext {
    pub image: ImageSize,
    pub selection: Option<ImageRect>,
    pub tool: Option<AnnotationTool>,
    pub has_marks: bool,
    pub handle_tolerance: f64,
    pub min_stroke_distance: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GestureStart {
    Gesture(ScreenshotGesture),
    Text { at: ImagePoint },
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GestureEnd {
    Selection(ImageRect),
    Mark(AnnotationShapeDraft),
    Finish,
    None,
}

pub fn begin_gesture(context: &GestureContext, raw_point: ImagePoint) -> GestureStart {
    let point = clamp_point_to_image(raw_point, context.image);
    let Some(selection) = context.selection else {
        return GestureStart::Gesture(ScreenshotGesture::Select {
            from: point,
            to: point,
        });
    };
    let Some(tool) = context.tool else {
        return match hit_test_selection(selection, point, context.handle_tolerance) {
            SelectionHit::Handle(handle) => GestureStart::Gesture(ScreenshotGesture::Resize {
                start: selection,
                handle,
                origin: point,
                to: point,
            }),
            SelectionHit::Inside => GestureStart::Gesture(ScreenshotGesture::Move {
                start: selection,
                origin: point,
                to: point,
            }),
            SelectionHit::Outside => outside_gesture(point, !context.has_marks, context),
        };
    };
    if !rect_contains(selection, point) {
        return outside_gesture(point, false, context);
    }
    match tool {
        AnnotationTool::Text => GestureStart::Text { at: point },
        AnnotationTool::Pen => GestureStart::Gesture(ScreenshotGesture::Stroke {
            tool: StrokeTool::Pen,
            points: vec![point],
        }),
        AnnotationTool::Mosaic => GestureStart::Gesture(ScreenshotGesture::Stroke {
            tool: StrokeTool::Mosaic,
            points: vec![point],
        }),
        AnnotationTool::Rect => GestureStart::Gesture(ScreenshotGesture::Shape {
            tool: ShapeTool::Rect,
            from: point,
            to: point,
        }),
        AnnotationTool::Ellipse => GestureStart::Gesture(ScreenshotGesture::Shape {
            tool: ShapeTool::Ellipse,
            from: point,
            to: point,
        }),
        AnnotationTool::Arrow => GestureStart::Gesture(ScreenshotGesture::Shape {
            tool: ShapeTool::Arrow,
            from: point,
            to: point,
        }),
    }
}

fn outside_gesture(
    point: ImagePoint,
    can_reselect: bool,
    context: &GestureContext,
) -> GestureStart {
    GestureStart::Gesture(ScreenshotGesture::Outside {
        from: point,
        to: point,
        can_reselect,
        click_slop: context.handle_tolerance / 2.0,
    })
}

fn outside_is_click(from: ImagePoint, to: ImagePoint, click_slop: f64) -> bool {
    (to.x - from.x).hypot(to.y - from.y) < click_slop
}

pub fn update_gesture(
    gesture: &ScreenshotGesture,
    raw_point: ImagePoint,
    context: &GestureContext,
) -> ScreenshotGesture {
    let point = clamp_point_to_image(raw_point, context.image);
    match gesture {
        ScreenshotGesture::Select { from, .. } => ScreenshotGesture::Select {
            from: *from,
            to: point,
        },
        ScreenshotGesture::Move { start, origin, .. } => ScreenshotGesture::Move {
            start: *start,
            origin: *origin,
            to: point,
        },
        ScreenshotGesture::Resize {
            start,
            handle,
            origin,
            ..
        } => ScreenshotGesture::Resize {
            start: *start,
            handle: *handle,
            origin: *origin,
            to: point,
        },
        ScreenshotGesture::Outside {
            from,
            can_reselect,
            click_slop,
            ..
        } => ScreenshotGesture::Outside {
            from: *from,
            to: point,
            can_reselect: *can_reselect,
            click_slop: *click_slop,
        },
        ScreenshotGesture::Shape { tool, from, .. } => ScreenshotGesture::Shape {
            tool: *tool,
            from: *from,
            to: inside_selection(point, context),
        },
        ScreenshotGesture::Stroke { tool, points } => ScreenshotGesture::Stroke {
            tool: *tool,
            points: append_stroke_point(
                points,
                inside_selection(point, context),
                context.min_stroke_distance,
            ),
        },
    }
}

/// The region to draw while a gesture runs (the committed one otherwise).
pub fn gesture_selection(
    gesture: Option<&ScreenshotGesture>,
    selection: Option<ImageRect>,
    image: ImageSize,
) -> Option<ImageRect> {
    let Some(gesture) = gesture else {
        return selection;
    };
    match gesture {
        ScreenshotGesture::Select { from, to } => Some(rect_from_points(*from, *to, image)),
        ScreenshotGesture::Move { start, origin, to } => {
            Some(move_selection(*start, delta(*origin, *to), image))
        }
        ScreenshotGesture::Resize {
            start,
            handle,
            origin,
            to,
        } => Some(resize_selection(
            *start,
            *handle,
            delta(*origin, *to),
            image,
        )),
        ScreenshotGesture::Outside {
            from,
            to,
            can_reselect,
            click_slop,
        } => {
            if *can_reselect && !outside_is_click(*from, *to, *click_slop) {
                Some(rect_from_points(*from, *to, image))
            } else {
                selection
            }
        }
        ScreenshotGesture::Shape { .. } | ScreenshotGesture::Stroke { .. } => selection,
    }
}

pub fn finish_gesture(gesture: &ScreenshotGesture, image: ImageSize) -> GestureEnd {
    match gesture {
        ScreenshotGesture::Select { from, to } => {
            let selection = normalize_selection(rect_from_points(*from, *to, image), image)
                .unwrap_or_else(|| whole_image(image));
            GestureEnd::Selection(selection)
        }
        ScreenshotGesture::Move { start, .. } | ScreenshotGesture::Resize { start, .. } => {
            let current = gesture_selection(Some(gesture), None, image).unwrap_or(*start);
            let moved = normalize_selection(current, image).unwrap_or(*start);
            GestureEnd::Selection(moved)
        }
        ScreenshotGesture::Outside {
            from,
            to,
            can_reselect,
            click_slop,
        } => {
            if outside_is_click(*from, *to, *click_slop) {
                return GestureEnd::Finish;
            }
            if !*can_reselect {
                return GestureEnd::None;
            }
            match normalize_selection(rect_from_points(*from, *to, image), image) {
                Some(selection) => GestureEnd::Selection(selection),
                None => GestureEnd::None,
            }
        }
        ScreenshotGesture::Shape { .. } | ScreenshotGesture::Stroke { .. } => {
            match gesture_draft(Some(gesture), image) {
                Some(draft) => GestureEnd::Mark(draft),
                None => GestureEnd::None,
            }
        }
    }
}

pub fn gesture_draft(
    gesture: Option<&ScreenshotGesture>,
    image: ImageSize,
) -> Option<AnnotationShapeDraft> {
    let gesture = gesture?;
    match gesture {
        ScreenshotGesture::Shape { tool, from, to } => match tool {
            ShapeTool::Arrow => Some(AnnotationShapeDraft::Arrow {
                from: *from,
                to: *to,
            }),
            ShapeTool::Rect => Some(AnnotationShapeDraft::Rect {
                rect: rect_from_points(*from, *to, image),
            }),
            ShapeTool::Ellipse => Some(AnnotationShapeDraft::Ellipse {
                rect: rect_from_points(*from, *to, image),
            }),
        },
        ScreenshotGesture::Stroke { tool, points } => match tool {
            StrokeTool::Pen => Some(AnnotationShapeDraft::Pen {
                points: points.clone(),
            }),
            StrokeTool::Mosaic => Some(AnnotationShapeDraft::Mosaic {
                points: points.clone(),
            }),
        },
        _ => None,
    }
}

pub fn preview_shape(draft: Option<AnnotationShapeDraft>) -> Option<AnnotationShape> {
    draft.map(AnnotationShapeDraft::into_preview)
}

pub fn cursor_for_point(context: &GestureContext, raw_point: ImagePoint) -> CursorShape {
    let Some(selection) = context.selection else {
        return CursorShape::Crosshair;
    };
    let point = clamp_point_to_image(raw_point, context.image);
    let Some(tool) = context.tool else {
        return match hit_test_selection(selection, point, context.handle_tolerance) {
            SelectionHit::Handle(handle) => handle.cursor(),
            SelectionHit::Inside => CursorShape::Move,
            SelectionHit::Outside => {
                if context.has_marks {
                    CursorShape::Pointer
                } else {
                    CursorShape::Crosshair
                }
            }
        };
    };
    if !rect_contains(selection, point) {
        return CursorShape::Pointer;
    }
    if tool == AnnotationTool::Text {
        CursorShape::Text
    } else {
        CursorShape::Crosshair
    }
}

pub fn selection_contains(selection: Option<ImageRect>, point: ImagePoint) -> bool {
    selection.is_some_and(|rect| rect_contains(rect, point))
}

fn inside_selection(point: ImagePoint, context: &GestureContext) -> ImagePoint {
    match context.selection {
        Some(selection) => clamp_point_to_rect(point, selection),
        None => point,
    }
}

fn rect_contains(rect: ImageRect, point: ImagePoint) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}

fn delta(from: ImagePoint, to: ImagePoint) -> ImagePoint {
    ImagePoint::new(to.x - from.x, to.y - from.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: ImageSize = ImageSize::new(1000.0, 600.0);
    const REGION: ImageRect = ImageRect::new(100.0, 100.0, 200.0, 100.0);

    fn ctx() -> GestureContext {
        GestureContext {
            image: IMAGE,
            selection: None,
            tool: None,
            has_marks: false,
            handle_tolerance: 6.0,
            min_stroke_distance: 1.0,
        }
    }

    fn drag(context: GestureContext, from: ImagePoint, to: ImagePoint) -> GestureEnd {
        let GestureStart::Gesture(start) = begin_gesture(&context, from) else {
            panic!("expected gesture");
        };
        let moved = update_gesture(&start, to, &context);
        finish_gesture(&moved, IMAGE)
    }

    #[test]
    fn step1_drags_a_region_in_any_direction() {
        assert_eq!(
            drag(
                ctx(),
                ImagePoint::new(400.0, 300.0),
                ImagePoint::new(100.0, 50.0)
            ),
            GestureEnd::Selection(ImageRect::new(100.0, 50.0, 300.0, 250.0))
        );
    }

    #[test]
    fn step1_takes_whole_screen_on_click() {
        assert_eq!(
            drag(
                ctx(),
                ImagePoint::new(400.0, 300.0),
                ImagePoint::new(401.0, 300.0)
            ),
            GestureEnd::Selection(ImageRect::new(0.0, 0.0, 1000.0, 600.0))
        );
    }

    #[test]
    fn step2_moves_region_when_dragged_from_inside() {
        let mut c = ctx();
        c.selection = Some(REGION);
        assert_eq!(
            drag(
                c,
                ImagePoint::new(150.0, 150.0),
                ImagePoint::new(170.0, 140.0)
            ),
            GestureEnd::Selection(ImageRect::new(120.0, 90.0, 200.0, 100.0))
        );
    }

    #[test]
    fn step2_resizes_from_handle() {
        let mut c = ctx();
        c.selection = Some(REGION);
        assert_eq!(
            drag(
                c,
                ImagePoint::new(300.0, 200.0),
                ImagePoint::new(350.0, 260.0)
            ),
            GestureEnd::Selection(ImageRect::new(100.0, 100.0, 250.0, 160.0))
        );
    }

    #[test]
    fn step2_reselects_outside_only_when_no_marks() {
        let mut c1 = ctx();
        c1.selection = Some(REGION);
        assert_eq!(
            drag(
                c1,
                ImagePoint::new(600.0, 400.0),
                ImagePoint::new(800.0, 500.0)
            ),
            GestureEnd::Selection(ImageRect::new(600.0, 400.0, 200.0, 100.0))
        );

        let mut c2 = c1;
        c2.has_marks = true;
        assert_eq!(
            drag(
                c2,
                ImagePoint::new(600.0, 400.0),
                ImagePoint::new(800.0, 500.0)
            ),
            GestureEnd::None
        );
    }

    #[test]
    fn step2_click_outside_finishes() {
        for (has_marks, tool) in [
            (false, None),
            (true, None),
            (false, Some(AnnotationTool::Rect)),
        ] {
            let mut c = ctx();
            c.selection = Some(REGION);
            c.has_marks = has_marks;
            c.tool = tool;
            assert_eq!(
                drag(
                    c,
                    ImagePoint::new(600.0, 400.0),
                    ImagePoint::new(601.0, 401.0)
                ),
                GestureEnd::Finish
            );
        }

        let mut inside = ctx();
        inside.selection = Some(REGION);
        assert!(matches!(
            drag(
                inside,
                ImagePoint::new(150.0, 150.0),
                ImagePoint::new(150.0, 150.0)
            ),
            GestureEnd::Selection(_)
        ));
    }

    #[test]
    fn step2_draws_box_clamped_to_region() {
        let mut c = ctx();
        c.selection = Some(REGION);
        c.tool = Some(AnnotationTool::Rect);
        assert_eq!(
            drag(
                c,
                ImagePoint::new(120.0, 120.0),
                ImagePoint::new(900.0, 500.0)
            ),
            GestureEnd::Mark(AnnotationShapeDraft::Rect {
                rect: ImageRect::new(120.0, 120.0, 180.0, 80.0)
            })
        );
    }

    #[test]
    fn step2_records_pen_strokes_and_ignores_outside_drag() {
        let mut c = ctx();
        c.selection = Some(REGION);
        c.tool = Some(AnnotationTool::Pen);
        let GestureStart::Gesture(start) = begin_gesture(&c, ImagePoint::new(120.0, 120.0)) else {
            panic!("expected stroke");
        };
        let g = update_gesture(&start, ImagePoint::new(140.0, 120.0), &c);
        let g = update_gesture(&g, ImagePoint::new(160.0, 130.0), &c);
        assert_eq!(
            finish_gesture(&g, IMAGE),
            GestureEnd::Mark(AnnotationShapeDraft::Pen {
                points: vec![
                    ImagePoint::new(120.0, 120.0),
                    ImagePoint::new(140.0, 120.0),
                    ImagePoint::new(160.0, 130.0),
                ]
            })
        );
        assert_eq!(
            drag(
                c,
                ImagePoint::new(600.0, 400.0),
                ImagePoint::new(700.0, 450.0)
            ),
            GestureEnd::None
        );
    }

    #[test]
    fn step2_opens_text_field_with_text_tool() {
        let mut c = ctx();
        c.selection = Some(REGION);
        c.tool = Some(AnnotationTool::Text);
        assert_eq!(
            begin_gesture(&c, ImagePoint::new(150.0, 150.0)),
            GestureStart::Text {
                at: ImagePoint::new(150.0, 150.0)
            }
        );
    }

    #[test]
    fn cursor_for_point_mirrors_press_behavior() {
        assert_eq!(
            cursor_for_point(&ctx(), ImagePoint::new(10.0, 10.0)),
            CursorShape::Crosshair
        );
        let mut c = ctx();
        c.selection = Some(REGION);
        assert_eq!(
            cursor_for_point(&c, ImagePoint::new(300.0, 200.0)),
            CursorShape::NwseResize
        );
        assert_eq!(
            cursor_for_point(&c, ImagePoint::new(150.0, 150.0)),
            CursorShape::Move
        );
        c.tool = Some(AnnotationTool::Text);
        assert_eq!(
            cursor_for_point(&c, ImagePoint::new(150.0, 150.0)),
            CursorShape::Text
        );
        c.tool = Some(AnnotationTool::Rect);
        assert_eq!(
            cursor_for_point(&c, ImagePoint::new(600.0, 400.0)),
            CursorShape::Pointer
        );
    }
}
