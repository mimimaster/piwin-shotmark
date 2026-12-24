//! Mosaic block downsampling and bounded local tile cache (16 MiB cap, spec §5.1–5.2).
//!
//! Mosaic blocks align strictly to source image coordinates `(bx * block_size, by * block_size)`
//! so zooming, partial tile rendering, and cropped export produce identical block boundaries.

use std::collections::{HashMap, VecDeque};

use crate::editor::model::{AnnotationShape, ImagePoint, ImageRect};
use crate::render::frame_image::CropBounds;

pub const MOSAIC_TILE_SIZE: u32 = 256;
pub const MOSAIC_CACHE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Compact block-averaged mosaic palette of the source screenshot.
/// Even for a 5K screen (5120x2880, block=32), this is only 160*90*4 = 57.6 KiB.
#[derive(Clone)]
pub struct MosaicGrid {
    pub block_size: u32,
    pub cols: u32,
    pub rows: u32,
    /// Tight RGBA8 pixels, one pixel per mosaic block.
    pub blocks: Vec<u8>,
}

impl MosaicGrid {
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32, block_size: u32) -> Self {
        let block_size = block_size.max(1);
        let cols = width.div_ceil(block_size).max(1);
        let rows = height.div_ceil(block_size).max(1);
        let mut blocks = vec![0u8; cols as usize * rows as usize * 4];
        let w = width as usize;

        for by in 0..rows {
            let y0 = (by * block_size) as usize;
            let y1 = ((by + 1) * block_size).min(height) as usize;
            for bx in 0..cols {
                let x0 = (bx * block_size) as usize;
                let x1 = ((bx + 1) * block_size).min(width) as usize;
                let mut sum_r = 0u64;
                let mut sum_g = 0u64;
                let mut sum_b = 0u64;
                let mut count = 0u64;
                for y in y0..y1 {
                    let row_off = y * w * 4;
                    for x in x0..x1 {
                        let idx = row_off + x * 4;
                        sum_r += rgba[idx] as u64;
                        sum_g += rgba[idx + 1] as u64;
                        sum_b += rgba[idx + 2] as u64;
                        count += 1;
                    }
                }
                let out_idx = (by as usize * cols as usize + bx as usize) * 4;
                if let (Some(r), Some(g), Some(b)) = (
                    sum_r.checked_div(count),
                    sum_g.checked_div(count),
                    sum_b.checked_div(count),
                ) {
                    blocks[out_idx] = r as u8;
                    blocks[out_idx + 1] = g as u8;
                    blocks[out_idx + 2] = b as u8;
                    blocks[out_idx + 3] = 255;
                }
            }
        }
        Self {
            block_size,
            cols,
            rows,
            blocks,
        }
    }

    #[inline]
    pub fn sample_rgb(&self, px: u32, py: u32) -> [u8; 3] {
        let bx = (px / self.block_size).min(self.cols - 1) as usize;
        let by = (py / self.block_size).min(self.rows - 1) as usize;
        let idx = (by * self.cols as usize + bx) * 4;
        [self.blocks[idx], self.blocks[idx + 1], self.blocks[idx + 2]]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub tx: u32,
    pub ty: u32,
}

#[derive(Clone)]
pub struct CachedMosaicTile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// `None` means the tile is empty (no mosaic stroke covers any pixel inside it).
    pub rgba: Option<Vec<u8>>,
}

/// Bounded 16 MiB tile cache for on-screen mosaic preview.
pub struct MosaicTileCache {
    revision: u64,
    tiles: HashMap<TileKey, CachedMosaicTile>,
    lru: VecDeque<TileKey>,
    total_bytes: usize,
    budget_bytes: usize,
}

impl Default for MosaicTileCache {
    fn default() -> Self {
        Self::with_budget(MOSAIC_CACHE_BUDGET_BYTES)
    }
}

impl MosaicTileCache {
    pub fn with_budget(budget_bytes: usize) -> Self {
        Self {
            revision: 0,
            tiles: HashMap::new(),
            lru: VecDeque::new(),
            total_bytes: 0,
            budget_bytes,
        }
    }

    pub fn cached_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
        self.lru.clear();
        self.total_bytes = 0;
    }

    /// Collects and returns the cached tiles covering `region` for the current mosaic strokes.
    #[allow(clippy::too_many_arguments)]
    pub fn tiles_for_strokes<'a>(
        &'a mut self,
        revision: u64,
        grid: &MosaicGrid,
        image_width: u32,
        image_height: u32,
        strokes: &[&[ImagePoint]],
        brush_width: f64,
        region: ImageRect,
    ) -> Vec<&'a CachedMosaicTile> {
        if self.revision != revision {
            self.clear();
            self.revision = revision;
        }
        if strokes.is_empty() || image_width == 0 || image_height == 0 {
            return Vec::new();
        }
        let radius = brush_width * 0.5;
        let pad = radius + 2.0;

        let min_x = (region.x.floor().max(0.0) as u32).min(image_width);
        let min_y = (region.y.floor().max(0.0) as u32).min(image_height);
        let max_x = ((region.x + region.width).ceil().max(0.0) as u32).min(image_width);
        let max_y = ((region.y + region.height).ceil().max(0.0) as u32).min(image_height);
        if max_x <= min_x || max_y <= min_y {
            return Vec::new();
        }

        let tx0 = min_x / MOSAIC_TILE_SIZE;
        let ty0 = min_y / MOSAIC_TILE_SIZE;
        let tx1 = (max_x - 1) / MOSAIC_TILE_SIZE;
        let ty1 = (max_y - 1) / MOSAIC_TILE_SIZE;

        let mut needed = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let x = tx * MOSAIC_TILE_SIZE;
                let y = ty * MOSAIC_TILE_SIZE;
                let tw = MOSAIC_TILE_SIZE.min(image_width - x);
                let th = MOSAIC_TILE_SIZE.min(image_height - y);
                let key = TileKey { tx, ty };

                if !self.tiles.contains_key(&key) {
                    let rgba = rasterize_mosaic_tile(grid, x, y, tw, th, strokes, radius, pad);
                    let bytes = rgba.as_ref().map_or(0, Vec::len);
                    self.insert_tile(
                        key,
                        CachedMosaicTile {
                            x,
                            y,
                            width: tw,
                            height: th,
                            rgba,
                        },
                        bytes,
                    );
                }
                needed.push(key);
            }
        }

        needed
            .into_iter()
            .filter_map(|key| self.tiles.get(&key))
            .filter(|tile| tile.rgba.is_some())
            .collect()
    }

    fn insert_tile(&mut self, key: TileKey, tile: CachedMosaicTile, bytes: usize) {
        while self.total_bytes + bytes > self.budget_bytes {
            let Some(evict) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.tiles.remove(&evict) {
                if let Some(buf) = removed.rgba {
                    self.total_bytes = self.total_bytes.saturating_sub(buf.len());
                }
            }
        }
        self.total_bytes += bytes;
        self.lru.push_back(key);
        self.tiles.insert(key, tile);
    }
}

pub fn collect_mosaic_strokes(shapes: &[AnnotationShape]) -> Vec<&[ImagePoint]> {
    shapes
        .iter()
        .filter_map(|shape| match shape {
            AnnotationShape::Mosaic { points, .. } if !points.is_empty() => Some(points.as_slice()),
            _ => None,
        })
        .collect()
}

/// Applies mosaic strokes directly onto a cropped RGBA buffer, using the exact
/// same block alignment and round-cap polyline distance mask as `MosaicTileCache`.
pub fn apply_mosaic_to_crop(
    crop_rgba: &mut [u8],
    crop: CropBounds,
    grid: &MosaicGrid,
    strokes: &[&[ImagePoint]],
    brush_width: f64,
) {
    if strokes.is_empty() {
        return;
    }
    let radius = brush_width * 0.5;
    let pad = radius + 2.0;
    let active = filter_strokes_in_box(
        strokes,
        crop.x as f64,
        crop.y as f64,
        (crop.x + crop.width) as f64,
        (crop.y + crop.height) as f64,
        pad,
    );
    if active.is_empty() {
        return;
    }

    let w = crop.width as usize;
    for dy in 0..crop.height {
        let py = crop.y + dy;
        let fy = py as f64 + 0.5;
        let row_off = dy as usize * w * 4;
        for dx in 0..crop.width {
            let px = crop.x + dx;
            let fx = px as f64 + 0.5;
            let alpha = stroke_coverage(fx, fy, &active, radius);
            if alpha == 0 {
                continue;
            }
            let [mr, mg, mb] = grid.sample_rgb(px, py);
            let idx = row_off + dx as usize * 4;
            if alpha == 255 {
                crop_rgba[idx] = mr;
                crop_rgba[idx + 1] = mg;
                crop_rgba[idx + 2] = mb;
                crop_rgba[idx + 3] = 255;
            } else {
                let a = alpha as u32;
                let inv = 255 - a;
                crop_rgba[idx] = ((mr as u32 * a + crop_rgba[idx] as u32 * inv + 127) / 255) as u8;
                crop_rgba[idx + 1] =
                    ((mg as u32 * a + crop_rgba[idx + 1] as u32 * inv + 127) / 255) as u8;
                crop_rgba[idx + 2] =
                    ((mb as u32 * a + crop_rgba[idx + 2] as u32 * inv + 127) / 255) as u8;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_mosaic_tile(
    grid: &MosaicGrid,
    tile_x: u32,
    tile_y: u32,
    tile_w: u32,
    tile_h: u32,
    strokes: &[&[ImagePoint]],
    radius: f64,
    pad: f64,
) -> Option<Vec<u8>> {
    let active = filter_strokes_in_box(
        strokes,
        tile_x as f64,
        tile_y as f64,
        (tile_x + tile_w) as f64,
        (tile_y + tile_h) as f64,
        pad,
    );
    if active.is_empty() {
        return None;
    }

    let mut rgba = vec![0u8; tile_w as usize * tile_h as usize * 4];
    let mut any_opaque = false;
    for dy in 0..tile_h {
        let py = tile_y + dy;
        let fy = py as f64 + 0.5;
        let row_off = dy as usize * tile_w as usize * 4;
        for dx in 0..tile_w {
            let px = tile_x + dx;
            let fx = px as f64 + 0.5;
            let alpha = stroke_coverage(fx, fy, &active, radius);
            if alpha == 0 {
                continue;
            }
            any_opaque = true;
            let [mr, mg, mb] = grid.sample_rgb(px, py);
            let idx = row_off + dx as usize * 4;
            rgba[idx] = mr;
            rgba[idx + 1] = mg;
            rgba[idx + 2] = mb;
            rgba[idx + 3] = alpha;
        }
    }
    any_opaque.then_some(rgba)
}

fn filter_strokes_in_box<'a>(
    strokes: &[&'a [ImagePoint]],
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    pad: f64,
) -> Vec<&'a [ImagePoint]> {
    strokes
        .iter()
        .copied()
        .filter(|pts| {
            let mut sx0 = f64::INFINITY;
            let mut sy0 = f64::INFINITY;
            let mut sx1 = f64::NEG_INFINITY;
            let mut sy1 = f64::NEG_INFINITY;
            for p in *pts {
                sx0 = sx0.min(p.x);
                sy0 = sy0.min(p.y);
                sx1 = sx1.max(p.x);
                sy1 = sy1.max(p.y);
            }
            sx1 + pad >= min_x && sx0 - pad <= max_x && sy1 + pad >= min_y && sy0 - pad <= max_y
        })
        .collect()
}

#[inline]
fn stroke_coverage(px: f64, py: f64, strokes: &[&[ImagePoint]], radius: f64) -> u8 {
    let outer = radius + 0.5;
    let outer_sq = outer * outer;
    let mut min_dist_sq = f64::INFINITY;
    for pts in strokes {
        if pts.len() == 1 {
            let dx = px - pts[0].x;
            let dy = py - pts[0].y;
            let d2 = dx * dx + dy * dy;
            if d2 < min_dist_sq {
                min_dist_sq = d2;
            }
        } else {
            for seg in pts.windows(2) {
                let d2 = point_to_segment_dist_sq(px, py, seg[0], seg[1]);
                if d2 < min_dist_sq {
                    min_dist_sq = d2;
                }
            }
        }
    }
    if min_dist_sq >= outer_sq {
        return 0;
    }
    let dist = min_dist_sq.sqrt();
    let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
    (cov * 255.0 + 0.5) as u8
}

#[inline]
fn point_to_segment_dist_sq(px: f64, py: f64, a: ImagePoint, b: ImagePoint) -> f64 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= f64::EPSILON {
        let dx = px - a.x;
        let dy = py - a.y;
        return dx * dx + dy * dy;
    }
    let t = (((px - a.x) * abx + (py - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = a.x + t * abx;
    let cy = a.y + t * aby;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_cache_respects_budget_and_crosses_seams_identically() {
        // 600x400 synthetic gradient spanning multiple 256x256 tiles
        let w = 600u32;
        let h = 400u32;
        let mut rgba = vec![0u8; w as usize * h as usize * 4];
        for y in 0..h {
            for x in 0..w {
                let idx = (y as usize * w as usize + x as usize) * 4;
                rgba[idx] = (x % 256) as u8;
                rgba[idx + 1] = (y % 256) as u8;
                rgba[idx + 2] = 128;
                rgba[idx + 3] = 255;
            }
        }
        let grid = MosaicGrid::from_rgba(&rgba, w, h, 8);
        let stroke = vec![ImagePoint::new(240.0, 256.0), ImagePoint::new(280.0, 256.0)];
        let strokes: Vec<&[ImagePoint]> = vec![&stroke];

        // Export crop across tile seam x=256
        let crop = CropBounds {
            x: 230,
            y: 230,
            width: 60,
            height: 60,
        };
        let mut cropped = crate::render::frame_image::crop_rgba(&rgba, w, h, crop).unwrap();
        apply_mosaic_to_crop(&mut cropped, crop, &grid, &strokes, 16.0);

        // Tile cache must produce identical pixels at (255, 256) and (256, 256)
        let mut cache = MosaicTileCache::with_budget(16 * 1024 * 1024);
        let tiles = cache.tiles_for_strokes(
            1,
            &grid,
            w,
            h,
            &strokes,
            16.0,
            ImageRect::new(230.0, 230.0, 60.0, 60.0),
        );
        assert!(tiles.len() >= 2);
        for tile in tiles {
            let tile_rgba = tile.rgba.as_ref().unwrap();
            for dy in 0..tile.height {
                for dx in 0..tile.width {
                    let px = tile.x + dx;
                    let py = tile.y + dy;
                    if px >= crop.x
                        && px < crop.x + crop.width
                        && py >= crop.y
                        && py < crop.y + crop.height
                    {
                        let tidx = (dy as usize * tile.width as usize + dx as usize) * 4;
                        if tile_rgba[tidx + 3] == 255 {
                            let cidx = ((py - crop.y) as usize * crop.width as usize
                                + (px - crop.x) as usize)
                                * 4;
                            assert_eq!(&tile_rgba[tidx..tidx + 3], &cropped[cidx..cidx + 3]);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tile_cache_evicts_over_budget() {
        let rgba = vec![100u8; 600 * 600 * 4];
        let grid = MosaicGrid::from_rgba(&rgba, 600, 600, 8);
        let stroke = vec![ImagePoint::new(50.0, 50.0), ImagePoint::new(550.0, 550.0)];
        let strokes: Vec<&[ImagePoint]> = vec![&stroke];
        // Budget smaller than 2 tiles (1 tile = 256*256*4 = 262,144 bytes)
        let mut cache = MosaicTileCache::with_budget(300_000);
        let _ = cache.tiles_for_strokes(
            1,
            &grid,
            600,
            600,
            &strokes,
            20.0,
            ImageRect::new(0.0, 0.0, 600.0, 600.0),
        );
        assert!(cache.cached_bytes() <= 300_000);
    }
}
