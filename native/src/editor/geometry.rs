//! Region selection on the capture overlay (spec §12.6): hit testing the
//! eight handles, moving and resizing inside the image, and where the
//! toolbar goes. Pure, image-pixel geometry.

use super::model::{
    clamp, clamp_rect_to_image, js_round, ImagePoint, ImageRect, ImageSize, MIN_SHAPE_SIZE_PX,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

impl SelectionHandle {
    pub const ALL: [SelectionHandle; 8] = [
        SelectionHandle::Nw,
        SelectionHandle::N,
        SelectionHandle::Ne,
        SelectionHandle::E,
        SelectionHandle::Se,
        SelectionHandle::S,
        SelectionHandle::Sw,
        SelectionHandle::W,
    ];

    pub const fn has_n(self) -> bool {
        matches!(
            self,
            SelectionHandle::Nw | SelectionHandle::N | SelectionHandle::Ne
        )
    }

    pub const fn has_s(self) -> bool {
        matches!(
            self,
            SelectionHandle::Sw | SelectionHandle::S | SelectionHandle::Se
        )
    }

    pub const fn has_w(self) -> bool {
        matches!(
            self,
            SelectionHandle::Nw | SelectionHandle::W | SelectionHandle::Sw
        )
    }

    pub const fn has_e(self) -> bool {
        matches!(
            self,
            SelectionHandle::Ne | SelectionHandle::E | SelectionHandle::Se
        )
    }

    pub const fn cursor(self) -> CursorShape {
        match self {
            SelectionHandle::N | SelectionHandle::S => CursorShape::NsResize,
            SelectionHandle::E | SelectionHandle::W => CursorShape::EwResize,
            SelectionHandle::Ne | SelectionHandle::Sw => CursorShape::NeswResize,
            SelectionHandle::Nw | SelectionHandle::Se => CursorShape::NwseResize,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Crosshair,
    Move,
    Pointer,
    Text,
    NsResize,
    EwResize,
    NeswResize,
    NwseResize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionHit {
    Handle(SelectionHandle),
    Inside,
    Outside,
}

/// Center of a handle on the selection border.
pub fn handle_point(selection: ImageRect, handle: SelectionHandle) -> ImagePoint {
    let left = selection.x;
    let right = selection.x + selection.width;
    let top = selection.y;
    let bottom = selection.y + selection.height;
    let middle_x = left + selection.width / 2.0;
    let middle_y = top + selection.height / 2.0;
    let x = if handle.has_w() {
        left
    } else if handle.has_e() {
        right
    } else {
        middle_x
    };
    let y = if handle.has_n() {
        top
    } else if handle.has_s() {
        bottom
    } else {
        middle_y
    };
    ImagePoint::new(x, y)
}

/// `tolerance` is the grab radius around a handle, in image pixels.
pub fn hit_test_selection(selection: ImageRect, point: ImagePoint, tolerance: f64) -> SelectionHit {
    for handle in SelectionHandle::ALL {
        let center = handle_point(selection, handle);
        if (point.x - center.x).abs() <= tolerance && (point.y - center.y).abs() <= tolerance {
            return SelectionHit::Handle(handle);
        }
    }
    let inside = point.x >= selection.x
        && point.x <= selection.x + selection.width
        && point.y >= selection.y
        && point.y <= selection.y + selection.height;
    if inside {
        SelectionHit::Inside
    } else {
        SelectionHit::Outside
    }
}

/// Drag one handle by `delta`. Dragging past the opposite edge flips the rect.
pub fn resize_selection(
    start: ImageRect,
    handle: SelectionHandle,
    delta: ImagePoint,
    image: ImageSize,
) -> ImageRect {
    let mut left = start.x;
    let mut top = start.y;
    let mut right = start.x + start.width;
    let mut bottom = start.y + start.height;
    if handle.has_w() {
        left += delta.x;
    }
    if handle.has_e() {
        right += delta.x;
    }
    if handle.has_n() {
        top += delta.y;
    }
    if handle.has_s() {
        bottom += delta.y;
    }
    clamp_rect_to_image(ImageRect::new(left, top, right - left, bottom - top), image)
}

/// Move by `delta`, keeping the size and staying inside the image.
pub fn move_selection(start: ImageRect, delta: ImagePoint, image: ImageSize) -> ImageRect {
    ImageRect::new(
        clamp(start.x + delta.x, 0.0, (image.width - start.width).max(0.0)),
        clamp(
            start.y + delta.y,
            0.0,
            (image.height - start.height).max(0.0),
        ),
        start.width,
        start.height,
    )
}

/// Whole pixels inside the image. Returns `None` if smaller than `MIN_SHAPE_SIZE_PX`.
pub fn normalize_selection(rect: ImageRect, image: ImageSize) -> Option<ImageRect> {
    let clamped = clamp_rect_to_image(rect, image);
    let x = js_round(clamped.x);
    let y = js_round(clamped.y);
    let width = js_round(clamped.x + clamped.width) - x;
    let height = js_round(clamped.y + clamped.height) - y;
    if width < MIN_SHAPE_SIZE_PX || height < MIN_SHAPE_SIZE_PX {
        return None;
    }
    Some(ImageRect::new(x, y, width, height))
}

pub fn whole_image(image: ImageSize) -> ImageRect {
    ImageRect::new(0.0, 0.0, image.width, image.height)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewBox {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl From<ImageRect> for ViewBox {
    fn from(r: ImageRect) -> Self {
        Self {
            left: r.x,
            top: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

/// QQ placement: under the selection, right edges aligned; above it when
/// there is no room below; inside its bottom-right corner when it fills the
/// screen. Always kept on screen. Everything here is in view pixels.
pub fn place_toolbar(
    selection: ViewBox,
    toolbar: (f64, f64),
    viewport: (f64, f64),
    gap: f64,
) -> (f64, f64) {
    let (tw, th) = toolbar;
    let (vw, vh) = viewport;
    let below = selection.top + selection.height + gap;
    let above = selection.top - gap - th;
    let top = if below + th <= vh - gap {
        below
    } else if above >= gap {
        above
    } else {
        selection.top + selection.height - gap - th
    };
    let preferred_left = selection.left + selection.width - tw;
    let max_left = (vw - gap - tw).max(gap);
    (
        clamp(preferred_left, gap, max_left),
        clamp(top, gap, (vh - gap - th).max(gap)),
    )
}

/// The size badge sits above the top-left corner, or just inside it.
pub fn place_size_badge(selection: ViewBox, badge_height: f64, gap: f64) -> (f64, f64) {
    let above = selection.top - gap - badge_height;
    (
        selection.left,
        if above >= 0.0 {
            above
        } else {
            selection.top + gap
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: ImageSize = ImageSize::new(1000.0, 600.0);
    const REGION: ImageRect = ImageRect::new(100.0, 100.0, 200.0, 100.0);

    #[test]
    fn finds_corner_and_edge_handles_before_inside() {
        assert_eq!(
            hit_test_selection(REGION, ImagePoint::new(102.0, 98.0), 6.0),
            SelectionHit::Handle(SelectionHandle::Nw)
        );
        assert_eq!(
            hit_test_selection(REGION, ImagePoint::new(200.0, 200.0), 6.0),
            SelectionHit::Handle(SelectionHandle::S)
        );
        assert_eq!(
            hit_test_selection(REGION, ImagePoint::new(150.0, 150.0), 6.0),
            SelectionHit::Inside
        );
        assert_eq!(
            hit_test_selection(REGION, ImagePoint::new(50.0, 50.0), 6.0),
            SelectionHit::Outside
        );
    }

    #[test]
    fn resize_moves_only_dragged_edges() {
        assert_eq!(
            resize_selection(
                REGION,
                SelectionHandle::Se,
                ImagePoint::new(50.0, 20.0),
                IMAGE
            ),
            ImageRect::new(100.0, 100.0, 250.0, 120.0)
        );
        assert_eq!(
            resize_selection(
                REGION,
                SelectionHandle::N,
                ImagePoint::new(999.0, -30.0),
                IMAGE
            ),
            ImageRect::new(100.0, 70.0, 200.0, 130.0)
        );
    }

    #[test]
    fn resize_flips_past_opposite_edge_and_clamps() {
        assert_eq!(
            resize_selection(
                REGION,
                SelectionHandle::E,
                ImagePoint::new(-300.0, 0.0),
                IMAGE
            ),
            ImageRect::new(0.0, 100.0, 100.0, 100.0)
        );
    }

    #[test]
    fn move_keeps_size_and_clamps_to_edges() {
        assert_eq!(
            move_selection(REGION, ImagePoint::new(2000.0, -500.0), IMAGE),
            ImageRect::new(800.0, 0.0, 200.0, 100.0)
        );
    }

    #[test]
    fn normalize_rounds_to_whole_pixels_and_rejects_tiny() {
        assert_eq!(
            normalize_selection(ImageRect::new(10.4, 20.6, 99.3, -50.2), IMAGE),
            Some(ImageRect::new(10.0, 0.0, 100.0, 21.0))
        );
        assert_eq!(
            normalize_selection(ImageRect::new(10.0, 10.0, 2.0, 2.0), IMAGE),
            None
        );
    }

    #[test]
    fn normalize_allows_whole_image() {
        assert_eq!(
            normalize_selection(ImageRect::new(-5.0, -5.0, 2000.0, 2000.0), IMAGE),
            Some(ImageRect::new(0.0, 0.0, 1000.0, 600.0))
        );
    }

    #[test]
    fn toolbar_placement() {
        let toolbar = (300.0, 38.0);
        let viewport = (1440.0, 900.0);
        assert_eq!(
            place_toolbar(
                ViewBox {
                    left: 500.0,
                    top: 100.0,
                    width: 400.0,
                    height: 200.0
                },
                toolbar,
                viewport,
                8.0
            ),
            (600.0, 308.0)
        );
        assert_eq!(
            place_toolbar(
                ViewBox {
                    left: 500.0,
                    top: 400.0,
                    width: 400.0,
                    height: 480.0
                },
                toolbar,
                viewport,
                8.0
            ),
            (600.0, 354.0)
        );
        assert_eq!(
            place_toolbar(
                ViewBox {
                    left: 0.0,
                    top: 0.0,
                    width: 1440.0,
                    height: 900.0
                },
                toolbar,
                viewport,
                8.0
            ),
            (1132.0, 854.0)
        );
        assert_eq!(
            place_toolbar(
                ViewBox {
                    left: 0.0,
                    top: 100.0,
                    width: 100.0,
                    height: 100.0
                },
                toolbar,
                viewport,
                8.0
            )
            .0,
            8.0
        );
    }

    #[test]
    fn size_badge_placement() {
        assert_eq!(
            place_size_badge(
                ViewBox {
                    left: 50.0,
                    top: 100.0,
                    width: 10.0,
                    height: 10.0
                },
                22.0,
                4.0
            ),
            (50.0, 74.0)
        );
        assert_eq!(
            place_size_badge(
                ViewBox {
                    left: 50.0,
                    top: 0.0,
                    width: 10.0,
                    height: 10.0
                },
                22.0,
                4.0
            ),
            (50.0, 4.0)
        );
    }
}
