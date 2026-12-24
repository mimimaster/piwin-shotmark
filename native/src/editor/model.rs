//! Screenshot annotation model (spec 2026-10-25 §6, QQ-style revision §12.6).
//!
//! Every coordinate is in image pixels, so export does not depend on window
//! size or display scale. The selected region is editor state, not history:
//! undo removes marks.

use serde::{Deserialize, Serialize};

pub const ANNOTATION_COLOR_HEX: u32 = 0xE5322D;
pub const ANNOTATION_COLOR_CSS: &str = "#E5322D";
/// Smaller drags are treated as accidental clicks and dropped.
pub const MIN_SHAPE_SIZE_PX: f64 = 4.0;
const ARROW_HEAD_HALF_ANGLE_RAD: f64 = 28.0 * std::f64::consts::PI / 180.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImagePoint {
    pub x: f64,
    pub y: f64,
}

impl ImagePoint {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImageRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ImageRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImageSize {
    pub width: f64,
    pub height: f64,
}

impl ImageSize {
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationTool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Mosaic,
    Text,
}

impl AnnotationTool {
    pub const ALL: [AnnotationTool; 6] = [
        AnnotationTool::Rect,
        AnnotationTool::Ellipse,
        AnnotationTool::Arrow,
        AnnotationTool::Pen,
        AnnotationTool::Mosaic,
        AnnotationTool::Text,
    ];

    pub fn shortcut_char(self) -> char {
        match self {
            AnnotationTool::Rect => 'R',
            AnnotationTool::Ellipse => 'E',
            AnnotationTool::Arrow => 'A',
            AnnotationTool::Pen => 'P',
            AnnotationTool::Mosaic => 'M',
            AnnotationTool::Text => 'T',
        }
    }

    pub fn from_key_char(ch: char) -> Option<Self> {
        match ch.to_ascii_lowercase() {
            'r' => Some(AnnotationTool::Rect),
            'e' => Some(AnnotationTool::Ellipse),
            'a' => Some(AnnotationTool::Arrow),
            'p' => Some(AnnotationTool::Pen),
            'm' => Some(AnnotationTool::Mosaic),
            't' => Some(AnnotationTool::Text),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AnnotationShape {
    Rect {
        id: String,
        rect: ImageRect,
    },
    Ellipse {
        id: String,
        rect: ImageRect,
    },
    Arrow {
        id: String,
        from: ImagePoint,
        to: ImagePoint,
    },
    Pen {
        id: String,
        points: Vec<ImagePoint>,
    },
    Mosaic {
        id: String,
        points: Vec<ImagePoint>,
    },
    Text {
        id: String,
        at: ImagePoint,
        text: String,
    },
}

impl AnnotationShape {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AnnotationShape::Rect { .. } => "rect",
            AnnotationShape::Ellipse { .. } => "ellipse",
            AnnotationShape::Arrow { .. } => "arrow",
            AnnotationShape::Pen { .. } => "pen",
            AnnotationShape::Mosaic { .. } => "mosaic",
            AnnotationShape::Text { .. } => "text",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AnnotationShapeDraft {
    Rect { rect: ImageRect },
    Ellipse { rect: ImageRect },
    Arrow { from: ImagePoint, to: ImagePoint },
    Pen { points: Vec<ImagePoint> },
    Mosaic { points: Vec<ImagePoint> },
    Text { at: ImagePoint, text: String },
}

impl AnnotationShapeDraft {
    pub fn kind_str(&self) -> &'static str {
        match self {
            AnnotationShapeDraft::Rect { .. } => "rect",
            AnnotationShapeDraft::Ellipse { .. } => "ellipse",
            AnnotationShapeDraft::Arrow { .. } => "arrow",
            AnnotationShapeDraft::Pen { .. } => "pen",
            AnnotationShapeDraft::Mosaic { .. } => "mosaic",
            AnnotationShapeDraft::Text { .. } => "text",
        }
    }

    pub fn into_preview(self) -> AnnotationShape {
        let id = "draft".to_string();
        match self {
            AnnotationShapeDraft::Rect { rect } => AnnotationShape::Rect { id, rect },
            AnnotationShapeDraft::Ellipse { rect } => AnnotationShape::Ellipse { id, rect },
            AnnotationShapeDraft::Arrow { from, to } => AnnotationShape::Arrow { id, from, to },
            AnnotationShapeDraft::Pen { points } => AnnotationShape::Pen { id, points },
            AnnotationShapeDraft::Mosaic { points } => AnnotationShape::Mosaic { id, points },
            AnnotationShapeDraft::Text { at, text } => AnnotationShape::Text { id, at, text },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotationDocument {
    pub image: ImageSize,
    pub shapes: Vec<AnnotationShape>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationHistory {
    pub past: Vec<AnnotationDocument>,
    pub present: AnnotationDocument,
    pub future: Vec<AnnotationDocument>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnnotationStyle {
    pub color_hex: u32,
    pub stroke_width: f64,
    pub font_size: f64,
    pub text_halo_width: f64,
    pub arrow_head_length: f64,
    /// Width of the mosaic brush, in image pixels.
    pub mosaic_brush_width: f64,
    /// Edge of one mosaic block, in image pixels.
    pub mosaic_block_size: f64,
}

/// Maps image pixels to view pixels: `view = image * scale + offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewTransform {
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

/// Matches JavaScript `Math.round(x)`: ties (`.5`) round toward `+∞`.
#[inline]
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

pub fn create_annotation_history(image: ImageSize) -> AnnotationHistory {
    AnnotationHistory {
        past: Vec::new(),
        present: AnnotationDocument {
            image,
            shapes: Vec::new(),
        },
        future: Vec::new(),
    }
}

pub fn can_undo_annotation(history: &AnnotationHistory) -> bool {
    !history.past.is_empty()
}

pub fn can_redo_annotation(history: &AnnotationHistory) -> bool {
    !history.future.is_empty()
}

pub fn undo_annotation(history: &AnnotationHistory) -> AnnotationHistory {
    let Some(previous) = history.past.last().cloned() else {
        return history.clone();
    };
    let mut future = Vec::with_capacity(history.future.len() + 1);
    future.push(history.present.clone());
    future.extend(history.future.iter().cloned());
    AnnotationHistory {
        past: history.past[..history.past.len() - 1].to_vec(),
        present: previous,
        future,
    }
}

pub fn redo_annotation(history: &AnnotationHistory) -> AnnotationHistory {
    let Some(next) = history.future.first().cloned() else {
        return history.clone();
    };
    let mut past = history.past.clone();
    past.push(history.present.clone());
    AnnotationHistory {
        past,
        present: next,
        future: history.future[1..].to_vec(),
    }
}

/// Add one mark. A degenerate mark returns an unchanged history without pushing an undo step.
pub fn add_annotation_shape(
    history: &AnnotationHistory,
    draft: AnnotationShapeDraft,
) -> AnnotationHistory {
    let Some(shape) = finalize_shape(draft, &history.present) else {
        return history.clone();
    };
    let mut past = history.past.clone();
    past.push(history.present.clone());
    let mut shapes = history.present.shapes.clone();
    shapes.push(shape);
    AnnotationHistory {
        past,
        present: AnnotationDocument {
            image: history.present.image,
            shapes,
        },
        future: Vec::new(),
    }
}

pub fn finalize_shape(
    draft: AnnotationShapeDraft,
    document: &AnnotationDocument,
) -> Option<AnnotationShape> {
    let id = format!("{}-{}", draft.kind_str(), document.shapes.len() + 1);
    let image = document.image;
    match draft {
        AnnotationShapeDraft::Rect { rect } => {
            let rect = clamp_rect_to_image(rect, image);
            if rect.width < MIN_SHAPE_SIZE_PX || rect.height < MIN_SHAPE_SIZE_PX {
                return None;
            }
            Some(AnnotationShape::Rect { id, rect })
        }
        AnnotationShapeDraft::Ellipse { rect } => {
            let rect = clamp_rect_to_image(rect, image);
            if rect.width < MIN_SHAPE_SIZE_PX || rect.height < MIN_SHAPE_SIZE_PX {
                return None;
            }
            Some(AnnotationShape::Ellipse { id, rect })
        }
        AnnotationShapeDraft::Arrow { from, to } => {
            let from = clamp_point_to_image(from, image);
            let to = clamp_point_to_image(to, image);
            if (to.x - from.x).hypot(to.y - from.y) < MIN_SHAPE_SIZE_PX {
                return None;
            }
            Some(AnnotationShape::Arrow { id, from, to })
        }
        AnnotationShapeDraft::Pen { points } => {
            let points: Vec<ImagePoint> = points
                .into_iter()
                .map(|point| clamp_point_to_image(point, image))
                .collect();
            if stroke_length(&points) < MIN_SHAPE_SIZE_PX {
                return None;
            }
            Some(AnnotationShape::Pen { id, points })
        }
        AnnotationShapeDraft::Mosaic { points } => {
            // A single dab is a valid mosaic: one click hides a short word.
            if points.is_empty() {
                return None;
            }
            let points = points
                .into_iter()
                .map(|point| clamp_point_to_image(point, image))
                .collect();
            Some(AnnotationShape::Mosaic { id, points })
        }
        AnnotationShapeDraft::Text { at, text } => {
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if collapsed.is_empty() {
                return None;
            }
            Some(AnnotationShape::Text {
                id,
                at: clamp_point_to_image(at, image),
                text: collapsed,
            })
        }
    }
}

/// Append a freehand sample unless it is closer than `min_distance` to the last one.
pub fn append_stroke_point(
    points: &[ImagePoint],
    point: ImagePoint,
    min_distance: f64,
) -> Vec<ImagePoint> {
    let mut out = points.to_vec();
    if let Some(last) = out.last() {
        if (point.x - last.x).hypot(point.y - last.y) < min_distance {
            return out;
        }
    }
    out.push(point);
    out
}

pub fn stroke_length(points: &[ImagePoint]) -> f64 {
    points
        .windows(2)
        .map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y))
        .sum()
}

/// Rect spanned by two drag points, in either direction, clamped to the image.
pub fn rect_from_points(from: ImagePoint, to: ImagePoint, image: ImageSize) -> ImageRect {
    clamp_rect_to_image(
        ImageRect::new(from.x, from.y, to.x - from.x, to.y - from.y),
        image,
    )
}

/// Flip negative width/height, then clamp inside the image.
pub fn clamp_rect_to_image(rect: ImageRect, image: ImageSize) -> ImageRect {
    let x1 = rect.x;
    let x2 = rect.x + rect.width;
    let y1 = rect.y;
    let y2 = rect.y + rect.height;
    let left = clamp(x1.min(x2), 0.0, image.width);
    let right = clamp(x1.max(x2), 0.0, image.width);
    let top = clamp(y1.min(y2), 0.0, image.height);
    let bottom = clamp(y1.max(y2), 0.0, image.height);
    ImageRect::new(left, top, right - left, bottom - top)
}

pub fn clamp_point_to_image(point: ImagePoint, image: ImageSize) -> ImagePoint {
    ImagePoint::new(
        clamp(point.x, 0.0, image.width),
        clamp(point.y, 0.0, image.height),
    )
}

pub fn clamp_point_to_rect(point: ImagePoint, rect: ImageRect) -> ImagePoint {
    ImagePoint::new(
        clamp(point.x, rect.x, rect.x + rect.width),
        clamp(point.y, rect.y, rect.y + rect.height),
    )
}

/// Sizes scale with the image's long edge so Retina and 1x captures look alike.
pub fn annotation_style(image: ImageSize) -> AnnotationStyle {
    let long_edge = image.width.max(image.height);
    let stroke_width = js_round(long_edge / 400.0).max(3.0);
    let font_size = js_round(long_edge / 60.0).max(16.0);
    AnnotationStyle {
        color_hex: ANNOTATION_COLOR_HEX,
        stroke_width,
        font_size,
        text_halo_width: font_size / 8.0,
        arrow_head_length: stroke_width * 4.0,
        mosaic_brush_width: js_round(long_edge / 60.0).max(16.0),
        mosaic_block_size: js_round(long_edge / 160.0).max(8.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowGeometry {
    pub head: [ImagePoint; 3],
    pub shaft_end: ImagePoint,
}

/// Arrow head as `[left, tip, right]`, plus the point where the shaft should stop.
pub fn arrow_geometry(from: ImagePoint, to: ImagePoint, head_length: f64) -> ArrowGeometry {
    let angle = (to.y - from.y).atan2(to.x - from.x);
    let length = (to.x - from.x).hypot(to.y - from.y);
    let effective_head = head_length.min(length);
    let left = ImagePoint::new(
        to.x - effective_head * (angle - ARROW_HEAD_HALF_ANGLE_RAD).cos(),
        to.y - effective_head * (angle - ARROW_HEAD_HALF_ANGLE_RAD).sin(),
    );
    let right = ImagePoint::new(
        to.x - effective_head * (angle + ARROW_HEAD_HALF_ANGLE_RAD).cos(),
        to.y - effective_head * (angle + ARROW_HEAD_HALF_ANGLE_RAD).sin(),
    );
    let shaft_back = effective_head * ARROW_HEAD_HALF_ANGLE_RAD.cos();
    let shaft_end = ImagePoint::new(
        to.x - shaft_back * angle.cos(),
        to.y - shaft_back * angle.sin(),
    );
    ArrowGeometry {
        head: [left, to, right],
        shaft_end,
    }
}

/// SVG path for a freehand stroke; one point becomes a zero-length dot.
pub fn stroke_path_svg(points: &[ImagePoint]) -> String {
    let Some((first, rest)) = points.split_first() else {
        return String::new();
    };
    let mut out = format!("M{} {}", fmt_num(first.x), fmt_num(first.y));
    if rest.is_empty() {
        out.push_str(&format!("L{} {}", fmt_num(first.x), fmt_num(first.y)));
    } else {
        for point in rest {
            out.push_str(&format!("L{} {}", fmt_num(point.x), fmt_num(point.y)));
        }
    }
    out
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Fit the image inside the view, centered, never enlarged past 1:1.
pub fn fit_view_transform(image: ImageSize, view: ImageSize) -> ViewTransform {
    if image.width <= 0.0 || image.height <= 0.0 || view.width <= 0.0 || view.height <= 0.0 {
        return ViewTransform {
            scale: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
        };
    }
    let scale = (view.width / image.width)
        .min(view.height / image.height)
        .min(1.0);
    ViewTransform {
        scale,
        offset_x: (view.width - image.width * scale) / 2.0,
        offset_y: (view.height - image.height * scale) / 2.0,
    }
}

pub fn view_to_image_point(point: ImagePoint, transform: ViewTransform) -> ImagePoint {
    ImagePoint::new(
        (point.x - transform.offset_x) / transform.scale,
        (point.y - transform.offset_y) / transform.scale,
    )
}

pub fn image_to_view_point(point: ImagePoint, transform: ViewTransform) -> ImagePoint {
    ImagePoint::new(
        point.x * transform.scale + transform.offset_x,
        point.y * transform.scale + transform.offset_y,
    )
}

pub fn image_to_view_rect(rect: ImageRect, transform: ViewTransform) -> ImageRect {
    let origin = image_to_view_point(ImagePoint::new(rect.x, rect.y), transform);
    ImageRect::new(
        origin.x,
        origin.y,
        rect.width * transform.scale,
        rect.height * transform.scale,
    )
}

#[inline]
pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: ImageSize = ImageSize::new(1000.0, 600.0);

    fn add_rect(history: &AnnotationHistory, x: f64) -> AnnotationHistory {
        add_annotation_shape(
            history,
            AnnotationShapeDraft::Rect {
                rect: ImageRect::new(x, 10.0, 50.0, 40.0),
            },
        )
    }

    #[test]
    fn builds_a_drag_rect_in_any_direction() {
        assert_eq!(
            rect_from_points(
                ImagePoint::new(80.0, 90.0),
                ImagePoint::new(20.0, 30.0),
                IMAGE
            ),
            ImageRect::new(20.0, 30.0, 60.0, 60.0)
        );
    }

    #[test]
    fn skips_samples_closer_than_the_step() {
        let mut points = append_stroke_point(&[], ImagePoint::new(0.0, 0.0), 2.0);
        points = append_stroke_point(&points, ImagePoint::new(1.0, 0.0), 2.0);
        points = append_stroke_point(&points, ImagePoint::new(3.0, 0.0), 2.0);
        assert_eq!(
            points,
            vec![ImagePoint::new(0.0, 0.0), ImagePoint::new(3.0, 0.0)]
        );
    }

    #[test]
    fn keeps_a_mosaic_dab_but_drops_a_pen_tap() {
        let start = create_annotation_history(IMAGE);
        assert_eq!(
            add_annotation_shape(
                &start,
                AnnotationShapeDraft::Pen {
                    points: vec![ImagePoint::new(5.0, 5.0)]
                }
            ),
            start
        );
        let dab = add_annotation_shape(
            &start,
            AnnotationShapeDraft::Mosaic {
                points: vec![ImagePoint::new(5.0, 5.0)],
            },
        );
        assert_eq!(dab.present.shapes.len(), 1);
    }

    #[test]
    fn draws_a_single_point_as_a_zero_length_path() {
        assert_eq!(stroke_path_svg(&[ImagePoint::new(4.0, 5.0)]), "M4 5L4 5");
        assert_eq!(stroke_path_svg(&[]), "");
    }

    #[test]
    fn undoes_and_redoes_shapes_in_order() {
        let h0 = create_annotation_history(IMAGE);
        let h1 = add_rect(&h0, 10.0);
        let mut history = add_rect(&h1, 100.0);
        assert_eq!(history.present.shapes.len(), 2);
        history = undo_annotation(&history);
        assert_eq!(history.present.shapes.len(), 1);
        assert!(can_redo_annotation(&history));
        history = redo_annotation(&history);
        assert_eq!(history.present.shapes.len(), 2);
        assert!(!can_redo_annotation(&history));
    }

    #[test]
    fn clears_redo_after_a_new_edit() {
        let h0 = create_annotation_history(IMAGE);
        let h1 = add_rect(&h0, 10.0);
        let mut history = add_rect(&h1, 100.0);
        history = undo_annotation(&history);
        history = add_rect(&history, 200.0);
        assert!(!can_redo_annotation(&history));
        let xs: Vec<f64> = history
            .present
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                AnnotationShape::Rect { rect, .. } => Some(rect.x),
                _ => None,
            })
            .collect();
        assert_eq!(xs, vec![10.0, 200.0]);
    }

    #[test]
    fn does_not_record_degenerate_edits_as_undo_steps() {
        let start = create_annotation_history(IMAGE);
        let tiny_rect = add_annotation_shape(
            &start,
            AnnotationShapeDraft::Rect {
                rect: ImageRect::new(5.0, 5.0, 2.0, 30.0),
            },
        );
        let empty_text = add_annotation_shape(
            &start,
            AnnotationShapeDraft::Text {
                at: ImagePoint::new(5.0, 5.0),
                text: "   ".to_string(),
            },
        );
        let short_arrow = add_annotation_shape(
            &start,
            AnnotationShapeDraft::Arrow {
                from: ImagePoint::new(5.0, 5.0),
                to: ImagePoint::new(6.0, 6.0),
            },
        );
        assert_eq!(tiny_rect, start);
        assert_eq!(empty_text, start);
        assert_eq!(short_arrow, start);
    }

    #[test]
    fn collapses_whitespace_in_text_and_clamps_its_anchor() {
        let history = add_annotation_shape(
            &create_annotation_history(IMAGE),
            AnnotationShapeDraft::Text {
                at: ImagePoint::new(1200.0, -4.0),
                text: "  login \n button  ".to_string(),
            },
        );
        assert_eq!(
            history.present.shapes[0],
            AnnotationShape::Text {
                id: "text-1".to_string(),
                at: ImagePoint::new(1000.0, 0.0),
                text: "login button".to_string(),
            }
        );
    }

    #[test]
    fn round_trips_points_within_half_a_pixel_at_2x_downscale() {
        let image = ImageSize::new(2880.0, 1800.0);
        let transform = fit_view_transform(image, ImageSize::new(1440.0, 1000.0));
        assert!((transform.scale - 0.5).abs() < 1e-9);
        for point in [
            ImagePoint::new(0.0, 0.0),
            ImagePoint::new(1234.5, 987.25),
            ImagePoint::new(2880.0, 1800.0),
        ] {
            let back = view_to_image_point(image_to_view_point(point, transform), transform);
            assert!((back.x - point.x).abs() <= 0.5);
            assert!((back.y - point.y).abs() <= 0.5);
        }
    }

    #[test]
    fn centers_the_image_and_never_enlarges_it() {
        let transform =
            fit_view_transform(ImageSize::new(400.0, 200.0), ImageSize::new(1000.0, 800.0));
        assert_eq!(
            transform,
            ViewTransform {
                scale: 1.0,
                offset_x: 300.0,
                offset_y: 300.0,
            }
        );
    }

    #[test]
    fn falls_back_to_identity_for_an_empty_view() {
        assert_eq!(
            fit_view_transform(IMAGE, ImageSize::new(0.0, 0.0)),
            ViewTransform {
                scale: 1.0,
                offset_x: 0.0,
                offset_y: 0.0,
            }
        );
    }

    #[test]
    fn style_constants_match_long_edge_table() {
        for (long_edge, stroke, font) in [
            (1280.0, 3.0, 21.0),
            (2880.0, 7.0, 48.0),
            (5120.0, 13.0, 85.0),
        ] {
            let style = annotation_style(ImageSize::new(long_edge, (long_edge * 0.6).round()));
            assert_eq!(style.stroke_width, stroke);
            assert_eq!(style.font_size, font);
            assert_eq!(style.arrow_head_length, stroke * 4.0);
            assert_eq!(style.text_halo_width, font / 8.0);
        }
    }

    #[test]
    fn keeps_minimums_for_small_captures() {
        let style = annotation_style(ImageSize::new(300.0, 200.0));
        assert_eq!(style.stroke_width, 3.0);
        assert_eq!(style.font_size, 16.0);
    }

    #[test]
    fn arrow_head_and_shaft_end_geometry() {
        let ArrowGeometry { head, shaft_end } =
            arrow_geometry(ImagePoint::new(0.0, 0.0), ImagePoint::new(100.0, 0.0), 20.0);
        assert_eq!(head[1], ImagePoint::new(100.0, 0.0));
        assert!(head[0].x < 100.0);
        assert!((head[0].y + head[2].y).abs() < 1e-9);
        assert!(shaft_end.y.abs() < 1e-9);
        assert!(shaft_end.x < 100.0);
        assert!(shaft_end.x > head[0].x - 0.001);
    }

    #[test]
    fn shrinks_head_for_short_arrow() {
        let ArrowGeometry { head, .. } =
            arrow_geometry(ImagePoint::new(0.0, 0.0), ImagePoint::new(10.0, 0.0), 40.0);
        assert!(head[0].x >= -0.001);
    }

    #[test]
    fn js_round_matches_math_round_on_negatives() {
        assert_eq!(js_round(-0.5), 0.0);
        assert_eq!(js_round(-1.5), -1.0);
        assert_eq!(js_round(0.5), 1.0);
        assert_eq!(js_round(10.4), 10.0);
        assert_eq!(js_round(20.6), 21.0);
    }
}
