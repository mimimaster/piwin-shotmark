//! Shared vector, text, selection, and offscreen PNG export renderer.
//! Both on-screen preview (`App::paint`) and offscreen export (`export_annotated_png`)
//! call `draw_annotation_shapes_on_frame` so geometry, colors, halo, and typography match.

use cpui_render::{
    Color, Direction, FillRule, Font, Frame, LineCap, LineJoin, Path, Rect, Renderer, StrokeStyle,
};

use crate::editor::geometry::{handle_point, SelectionHandle};
use crate::editor::model::{
    annotation_style, arrow_geometry, AnnotationDocument, AnnotationShape, AnnotationStyle,
    ImageRect, ViewTransform,
};
use crate::render::frame_image::{
    crop_rgba, encode_rgba_png, resolve_crop_bounds, CropBounds, FrozenFrame,
};
use crate::render::mosaic::{apply_mosaic_to_crop, collect_mosaic_strokes, MosaicGrid};

const SELECTION_COLOR_HEX: u32 = 0x2B8CFF;
const DIM_ALPHA: f32 = 0.45;
const ELLIPSE_KAPPA: f32 = 0.552_284_8;

/// Draws vector and text annotations onto a `cpui_render::Frame`.
/// `transform` maps image pixels -> frame logical coordinates.
pub fn draw_annotation_shapes_on_frame(
    frame: &mut Frame<'_>,
    shapes: &[AnnotationShape],
    style: &AnnotationStyle,
    transform: ViewTransform,
    clip: Rect,
) {
    let scale = transform.scale as f32;
    let color = Color::hex(style.color_hex);
    let stroke_width = (style.stroke_width as f32 * scale).max(1.0);
    let stroke_style = StrokeStyle::new(stroke_width)
        .cap(LineCap::Round)
        .join(LineJoin::Round);

    let map_x = |ix: f64| -> f32 { (ix * transform.scale + transform.offset_x) as f32 };
    let map_y = |iy: f64| -> f32 { (iy * transform.scale + transform.offset_y) as f32 };

    for shape in shapes {
        match shape {
            AnnotationShape::Mosaic { .. } => {}
            AnnotationShape::Rect { rect, .. } => {
                let mut path = Path::new();
                let x = map_x(rect.x);
                let y = map_y(rect.y);
                let w = (rect.width * transform.scale) as f32;
                let h = (rect.height * transform.scale) as f32;
                path.move_to(x, y)
                    .line_to(x + w, y)
                    .line_to(x + w, y + h)
                    .line_to(x, y + h)
                    .close();
                frame.stroke_path(&path, stroke_style, color, clip);
            }
            AnnotationShape::Ellipse { rect, .. } => {
                let x = map_x(rect.x);
                let y = map_y(rect.y);
                let w = (rect.width * transform.scale) as f32;
                let h = (rect.height * transform.scale) as f32;
                let rx = w * 0.5;
                let ry = h * 0.5;
                let cx = x + rx;
                let cy = y + ry;
                let kx = rx * ELLIPSE_KAPPA;
                let ky = ry * ELLIPSE_KAPPA;
                let mut path = Path::new();
                path.move_to(cx, y)
                    .cubic_to(cx + kx, y, x + w, cy - ky, x + w, cy)
                    .cubic_to(x + w, cy + ky, cx + kx, y + h, cx, y + h)
                    .cubic_to(cx - kx, y + h, x, cy + ky, x, cy)
                    .cubic_to(x, cy - ky, cx - kx, y, cx, y)
                    .close();
                frame.stroke_path(&path, stroke_style, color, clip);
            }
            AnnotationShape::Pen { points, .. } => {
                if let Some((first, rest)) = points.split_first() {
                    let mut path = Path::new();
                    path.move_to(map_x(first.x), map_y(first.y));
                    if rest.is_empty() {
                        path.line_to(map_x(first.x), map_y(first.y));
                    } else {
                        for pt in rest {
                            path.line_to(map_x(pt.x), map_y(pt.y));
                        }
                    }
                    frame.stroke_path(&path, stroke_style, color, clip);
                }
            }
            AnnotationShape::Arrow { from, to, .. } => {
                let geom = arrow_geometry(*from, *to, style.arrow_head_length);
                let mut shaft = Path::new();
                shaft
                    .move_to(map_x(from.x), map_y(from.y))
                    .line_to(map_x(geom.shaft_end.x), map_y(geom.shaft_end.y));
                frame.stroke_path(&shaft, stroke_style, color, clip);

                let mut head = Path::new();
                head.move_to(map_x(geom.head[0].x), map_y(geom.head[0].y))
                    .line_to(map_x(geom.head[1].x), map_y(geom.head[1].y))
                    .line_to(map_x(geom.head[2].x), map_y(geom.head[2].y))
                    .close();
                frame.fill_path(&head, FillRule::NonZero, color, clip);
            }
            AnnotationShape::Text { at, text, .. } => {
                let font_size = (style.font_size as f32 * scale).max(1.0);
                let font = Font::ui(font_size);
                let metrics = frame.metrics(font);
                let x = map_x(at.x);
                let baseline = map_y(at.y) + metrics.ascent;
                let dir = Direction::of(text);
                frame.text_line(font, (x, baseline), text, dir, color, clip);
            }
        }
    }
}

/// Draws the dim mask outside `selection`, the selection border, and the 8 handles.
pub fn draw_selection_overlay_on_frame(
    frame: &mut Frame<'_>,
    image_box: Rect,
    selection: Option<ImageRect>,
    transform: ViewTransform,
    show_handles: bool,
) {
    let dim = Color::hex(0x000000).alpha(DIM_ALPHA);
    let Some(sel) = selection else {
        frame.rect(image_box, dim);
        return;
    };

    let sx = (sel.x * transform.scale + transform.offset_x) as f32;
    let sy = (sel.y * transform.scale + transform.offset_y) as f32;
    let sw = (sel.width * transform.scale) as f32;
    let sh = (sel.height * transform.scale) as f32;

    let mut mask = Path::new();
    mask.move_to(image_box.x, image_box.y)
        .line_to(image_box.x + image_box.w, image_box.y)
        .line_to(image_box.x + image_box.w, image_box.y + image_box.h)
        .line_to(image_box.x, image_box.y + image_box.h)
        .close()
        .move_to(sx, sy)
        .line_to(sx, sy + sh)
        .line_to(sx + sw, sy + sh)
        .line_to(sx + sw, sy)
        .close();
    frame.fill_path(&mask, FillRule::EvenOdd, dim, image_box);

    let sel_color = Color::hex(SELECTION_COLOR_HEX);
    let mut border = Path::new();
    border
        .move_to(sx, sy)
        .line_to(sx + sw, sy)
        .line_to(sx + sw, sy + sh)
        .line_to(sx, sy + sh)
        .close();
    frame.stroke_path(&border, StrokeStyle::new(1.5), sel_color, image_box);

    if show_handles {
        let handle_size = 7.0f32;
        for handle in SelectionHandle::ALL {
            let pt = handle_point(sel, handle);
            let hx = (pt.x * transform.scale + transform.offset_x) as f32 - handle_size * 0.5;
            let hy = (pt.y * transform.scale + transform.offset_y) as f32 - handle_size * 0.5;
            let rect = Rect::new(hx, hy, handle_size, handle_size);
            frame.rect(rect, Color::hex(0xFFFFFF));
            let mut hborder = Path::new();
            hborder
                .move_to(rect.x, rect.y)
                .line_to(rect.x + rect.w, rect.y)
                .line_to(rect.x + rect.w, rect.y + rect.h)
                .line_to(rect.x, rect.y + rect.h)
                .close();
            frame.stroke_path(&hborder, StrokeStyle::new(1.0), sel_color, image_box);
        }
    }
}

/// Renders the cropped region + mosaic + vector/text marks to tight RGBA8 pixels.
/// Drops no source frame references itself, allowing caller to release `FrozenFrame`
/// before PNG encoding when memory is constrained.
pub fn export_annotated_rgba(
    frame_image: &FrozenFrame,
    document: &AnnotationDocument,
    region: ImageRect,
    mosaic_grid: Option<&MosaicGrid>,
) -> Result<(u32, u32, Vec<u8>), String> {
    let crop: CropBounds =
        resolve_crop_bounds(frame_image.pixel_width, frame_image.pixel_height, region)?;
    let mut out_rgba = crop_rgba(
        &frame_image.pixels,
        frame_image.pixel_width,
        frame_image.pixel_height,
        crop,
    )?;

    let style = annotation_style(document.image);
    let mosaic_strokes = collect_mosaic_strokes(&document.shapes);
    if !mosaic_strokes.is_empty() {
        let owned_grid;
        let grid = match mosaic_grid {
            Some(g) => g,
            None => {
                owned_grid = MosaicGrid::from_rgba(
                    &frame_image.pixels,
                    frame_image.pixel_width,
                    frame_image.pixel_height,
                    style.mosaic_block_size as u32,
                );
                &owned_grid
            }
        };
        apply_mosaic_to_crop(
            &mut out_rgba,
            crop,
            grid,
            &mosaic_strokes,
            style.mosaic_brush_width,
        );
    }

    let has_vector_or_text = document
        .shapes
        .iter()
        .any(|s| !matches!(s, AnnotationShape::Mosaic { .. }));
    if has_vector_or_text {
        let mut renderer = Renderer::offscreen(
            crop.width as f32,
            crop.height as f32,
            1.0,
            Color::hex(0x000000).alpha(0.0),
        )
        .map_err(|e| format!("offscreen renderer init failed: {e}"))?;
        renderer.set_transparent(true);
        let transform = ViewTransform {
            scale: 1.0,
            offset_x: -(crop.x as f64),
            offset_y: -(crop.y as f64),
        };
        renderer.draw(|frame| {
            let clip = Rect::new(0.0, 0.0, crop.width as f32, crop.height as f32);
            draw_annotation_shapes_on_frame(frame, &document.shapes, &style, transform, clip);
        });
        let snapshot = renderer
            .snapshot()
            .ok_or_else(|| "offscreen snapshot unavailable".to_string())?;
        composite_premultiplied_argb_over_rgba(&mut out_rgba, &snapshot.pixels);
    }

    Ok((crop.width, crop.height, out_rgba))
}

pub fn export_annotated_png(
    frame_image: &FrozenFrame,
    document: &AnnotationDocument,
    region: ImageRect,
    mosaic_grid: Option<&MosaicGrid>,
) -> Result<(u32, u32, Vec<u8>), String> {
    let (w, h, rgba) = export_annotated_rgba(frame_image, document, region, mosaic_grid)?;
    let png = encode_rgba_png(w, h, &rgba)?;
    Ok((w, h, png))
}

/// Composites `cpui_render::Snapshot` (premultiplied 0xAARRGGBB) onto opaque/straight RGBA8.
fn composite_premultiplied_argb_over_rgba(dst_rgba: &mut [u8], src_argb: &[u32]) {
    for (dst, &px) in dst_rgba.chunks_exact_mut(4).zip(src_argb.iter()) {
        let sa = (px >> 24) & 0xff;
        if sa == 0 {
            continue;
        }
        let sr = (px >> 16) & 0xff;
        let sg = (px >> 8) & 0xff;
        let sb = px & 0xff;
        if sa == 255 {
            dst[0] = sr as u8;
            dst[1] = sg as u8;
            dst[2] = sb as u8;
            dst[3] = 255;
        } else {
            let inv = 255 - sa;
            dst[0] = (sr + (dst[0] as u32 * inv + 127) / 255).min(255) as u8;
            dst[1] = (sg + (dst[1] as u32 * inv + 127) / 255).min(255) as u8;
            dst[2] = (sb + (dst[2] as u32 * inv + 127) / 255).min(255) as u8;
            dst[3] = (sa + (dst[3] as u32 * inv + 127) / 255).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::{ImagePoint, ImageSize};
    use crate::render::frame_image::WindowBounds;

    fn solid_frame(w: u32, h: u32, color: [u8; 4]) -> FrozenFrame {
        let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w as usize * h as usize) {
            pixels.extend_from_slice(&color);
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
            pixels,
        )
        .unwrap()
    }

    #[test]
    fn unannotated_crop_preserves_source_pixels_byte_for_byte() {
        let mut pixels = Vec::with_capacity(40 * 30 * 4);
        for y in 0..30u32 {
            for x in 0..40u32 {
                pixels.extend_from_slice(&[(x * 5) as u8, (y * 7) as u8, 123, 255]);
            }
        }
        let frame = FrozenFrame::from_rgba(
            1,
            WindowBounds::Logical {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 30.0,
            },
            40,
            30,
            pixels.clone(),
        )
        .unwrap();
        let doc = AnnotationDocument {
            image: ImageSize::new(40.0, 30.0),
            shapes: Vec::new(),
        };
        let (w, h, rgba) =
            export_annotated_rgba(&frame, &doc, ImageRect::new(5.0, 6.0, 12.0, 10.0), None)
                .unwrap();
        assert_eq!((w, h), (12, 10));
        for y in 0..10u32 {
            for x in 0..12u32 {
                let sidx = ((y + 6) as usize * 40 + (x + 5) as usize) * 4;
                let didx = (y as usize * 12 + x as usize) * 4;
                assert_eq!(&rgba[didx..didx + 4], &pixels[sidx..sidx + 4]);
            }
        }
    }

    #[test]
    fn exports_shapes_text_and_mosaic_without_touching_outside_pixels() {
        let frame = solid_frame(240, 180, [240, 240, 240, 255]);
        let doc = AnnotationDocument {
            image: ImageSize::new(240.0, 180.0),
            shapes: vec![
                AnnotationShape::Rect {
                    id: "rect-1".into(),
                    rect: ImageRect::new(20.0, 20.0, 60.0, 40.0),
                },
                AnnotationShape::Arrow {
                    id: "arrow-2".into(),
                    from: ImagePoint::new(100.0, 30.0),
                    to: ImagePoint::new(180.0, 90.0),
                },
                AnnotationShape::Text {
                    id: "text-3".into(),
                    at: ImagePoint::new(30.0, 100.0),
                    text: "Hello 中文 😀".into(),
                },
            ],
        };
        let (w, h, png) =
            export_annotated_png(&frame, &doc, ImageRect::new(10.0, 10.0, 200.0, 150.0), None)
                .unwrap();
        assert_eq!((w, h), (200, 150));
        let (dw, dh, decoded) = crate::render::frame_image::decode_png_to_rgba(&png).unwrap();
        assert_eq!((dw, dh), (200, 150));
        // Top-left corner (0,0) in crop = (10,10) in image is outside all shapes, remains exact background
        assert_eq!(&decoded[0..4], &[240, 240, 240, 255]);
        // At rect border (10, 10) in crop = (20, 20) in image, pixel must be colored (reddish, not 240,240,240)
        let border_idx = (10 * 200 + 10) * 4;
        assert!(decoded[border_idx] > decoded[border_idx + 1]);

        // Text on dark background must have no white halo pixels around glyphs.
        let dark_frame = solid_frame(200, 100, [40, 40, 40, 255]);
        let dark_doc = AnnotationDocument {
            image: ImageSize::new(200.0, 100.0),
            shapes: vec![AnnotationShape::Text {
                id: "text-dark".into(),
                at: ImagePoint::new(20.0, 20.0),
                text: "Hello 中文".into(),
            }],
        };
        let (_, _, dark_rgba) = export_annotated_rgba(
            &dark_frame,
            &dark_doc,
            ImageRect::new(0.0, 0.0, 200.0, 100.0),
            None,
        )
        .unwrap();
        let any_white_halo = dark_rgba
            .chunks_exact(4)
            .any(|p| p[0] > 235 && p[1] > 235 && p[2] > 235);
        assert!(
            !any_white_halo,
            "committed text must not render a white halo"
        );
    }
}
