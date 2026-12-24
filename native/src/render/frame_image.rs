//! Image formats, FrozenFrame ownership, cropping, PNG encoding/decoding,
//! and Windows CF_DIB conversion.

use std::io::Cursor;
use std::sync::Arc;

use crate::editor::model::{js_round, ImageRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    Premultiplied,
    Straight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpace {
    Srgb,
    Display,
}

/// Global display coordinates of the captured monitor in the platform's native units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowBounds {
    /// macOS global points, top-left origin.
    Logical {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Windows virtual-screen physical pixels.
    Physical {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

/// Immutable frozen screenshot owned by one capture session.
/// Normalized to tight `Rgba8` (`bytes_per_row == pixel_width * 4`) so the
/// editor canvas displays it with zero per-frame pixel copies.
#[derive(Clone)]
pub struct FrozenFrame {
    pub display_id: u32,
    pub bounds: WindowBounds,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub bytes_per_row: usize,
    pub format: PixelFormat,
    pub alpha_mode: AlphaMode,
    pub color_space: ColorSpace,
    pub pixels: Arc<[u8]>,
}

impl FrozenFrame {
    pub fn from_rgba(
        display_id: u32,
        bounds: WindowBounds,
        pixel_width: u32,
        pixel_height: u32,
        pixels: impl Into<Arc<[u8]>>,
    ) -> Result<Self, String> {
        let pixels = pixels.into();
        let bytes_per_row = checked_stride(pixel_width)?;
        let expected = checked_byte_len(pixel_width, pixel_height)?;
        if pixels.len() != expected {
            return Err(format!(
                "pixel buffer is {} bytes, expected {expected} for {pixel_width}x{pixel_height}",
                pixels.len()
            ));
        }
        Ok(Self {
            display_id,
            bounds,
            pixel_width,
            pixel_height,
            bytes_per_row,
            format: PixelFormat::Rgba8,
            alpha_mode: AlphaMode::Opaque,
            color_space: ColorSpace::Display,
            pixels,
        })
    }

    pub fn from_bgra_strided(
        display_id: u32,
        bounds: WindowBounds,
        pixel_width: u32,
        pixel_height: u32,
        bytes_per_row: usize,
        bgra: &[u8],
    ) -> Result<Self, String> {
        let rgba = bgra_to_rgba(pixel_width, pixel_height, bytes_per_row, bgra)?;
        Self::from_rgba(display_id, bounds, pixel_width, pixel_height, rgba)
    }

    pub fn from_png(display_id: u32, bounds: WindowBounds, png: &[u8]) -> Result<Self, String> {
        let (width, height, rgba) = decode_png_to_rgba(png)?;
        Self::from_rgba(display_id, bounds, width, height, rgba)
    }
}

pub fn checked_stride(width: u32) -> Result<usize, String> {
    if width == 0 {
        return Err("image width is zero".to_string());
    }
    (width as usize)
        .checked_mul(4)
        .ok_or_else(|| format!("row stride overflow for width {width}"))
}

pub fn checked_byte_len(width: u32, height: u32) -> Result<usize, String> {
    if width == 0 || height == 0 {
        return Err(format!("empty image dimensions {width}x{height}"));
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| format!("pixel buffer size overflow for {width}x{height}"))
}

/// Converts strided top-down 32-bit BGRA (GDI / CoreGraphics) to tight opaque RGBA8.
pub fn bgra_to_rgba(
    width: u32,
    height: u32,
    bytes_per_row: usize,
    bgra: &[u8],
) -> Result<Vec<u8>, String> {
    let min_stride = checked_stride(width)?;
    let out_len = checked_byte_len(width, height)?;
    if bytes_per_row < min_stride {
        return Err(format!(
            "stride {bytes_per_row} is smaller than row bytes {min_stride}"
        ));
    }
    let required = (height as usize - 1)
        .checked_mul(bytes_per_row)
        .and_then(|off| off.checked_add(min_stride))
        .ok_or_else(|| "strided input buffer size overflow".to_string())?;
    if bgra.len() < required {
        return Err(format!(
            "bgra buffer is {} bytes, need at least {required} for {width}x{height} (stride {bytes_per_row})",
            bgra.len()
        ));
    }
    let mut rgba = vec![0u8; out_len];
    let w = width as usize;
    for y in 0..height as usize {
        let src_row = &bgra[y * bytes_per_row..y * bytes_per_row + w * 4];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for (src, dst) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
    }
    Ok(rgba)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Rounds left/right and top/bottom separately with `js_round`, clamping to image bounds.
pub fn resolve_crop_bounds(
    image_width: u32,
    image_height: u32,
    region: ImageRect,
) -> Result<CropBounds, String> {
    if image_width == 0 || image_height == 0 {
        return Err("source image is empty".to_string());
    }
    let left = js_round(region.x).clamp(0.0, image_width as f64) as u32;
    let top = js_round(region.y).clamp(0.0, image_height as f64) as u32;
    let right = js_round(region.x + region.width).clamp(0.0, image_width as f64) as u32;
    let bottom = js_round(region.y + region.height).clamp(0.0, image_height as f64) as u32;
    if right <= left || bottom <= top {
        return Err("crop region is empty".to_string());
    }
    Ok(CropBounds {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

pub fn crop_rgba(
    rgba: &[u8],
    image_width: u32,
    image_height: u32,
    crop: CropBounds,
) -> Result<Vec<u8>, String> {
    let expected = checked_byte_len(image_width, image_height)?;
    if rgba.len() != expected {
        return Err(format!(
            "source buffer length {} does not match {image_width}x{image_height}",
            rgba.len()
        ));
    }
    if crop.x + crop.width > image_width || crop.y + crop.height > image_height {
        return Err("crop bounds exceed source image".to_string());
    }
    let out_len = checked_byte_len(crop.width, crop.height)?;
    let mut out = vec![0u8; out_len];
    let src_stride = image_width as usize * 4;
    let dst_stride = crop.width as usize * 4;
    let x_off = crop.x as usize * 4;
    for row in 0..crop.height as usize {
        let src_start = (crop.y as usize + row) * src_stride + x_off;
        let dst_start = row * dst_stride;
        out[dst_start..dst_start + dst_stride]
            .copy_from_slice(&rgba[src_start..src_start + dst_stride]);
    }
    Ok(out)
}

pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = checked_byte_len(width, height)?;
    if rgba.len() != expected {
        return Err(format!(
            "pixel buffer is {} bytes, expected {expected} for {width}x{height}",
            rgba.len()
        ));
    }
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(png_bytes)
}

pub fn decode_png_to_rgba(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG is too large to decode".to_string())?;
    let mut pixels = vec![0u8; size];
    let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return Err("indexed PNG was not expanded".to_string()),
    };
    let width = info.width;
    let height = info.height;
    let out_len = checked_byte_len(width, height)?;
    let mut rgba = Vec::with_capacity(out_len);
    for row in 0..height as usize {
        let line = &pixels[row * info.line_size..row * info.line_size + width as usize * channels];
        for pixel in line.chunks_exact(channels) {
            let (r, g, b, a) = match channels {
                1 => (pixel[0], pixel[0], pixel[0], 255),
                2 => (pixel[0], pixel[0], pixel[0], pixel[1]),
                3 => (pixel[0], pixel[1], pixel[2], 255),
                _ => (pixel[0], pixel[1], pixel[2], pixel[3]),
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    Ok((width, height, rgba))
}

pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_HEADER_LEN: usize = 24;
    const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if bytes.len() < PNG_HEADER_LEN || bytes[..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

const BITMAP_INFO_HEADER_SIZE: u32 = 40;

/// Direct RGBA -> packed bottom-up 32-bit BGRA `CF_DIB` without PNG roundtrip.
pub fn rgba_to_dib(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = checked_byte_len(width, height)?;
    if rgba.len() != expected {
        return Err(format!(
            "pixel buffer is {} bytes, expected {expected} for {width}x{height}",
            rgba.len()
        ));
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let image_size = expected;
    let image_size_u32 = u32::try_from(image_size)
        .map_err(|_| format!("DIB image size overflow for {width}x{height}"))?;
    let total = (BITMAP_INFO_HEADER_SIZE as usize)
        .checked_add(image_size)
        .ok_or_else(|| "DIB total size overflow".to_string())?;
    let mut dib = Vec::with_capacity(total);
    dib.extend_from_slice(&BITMAP_INFO_HEADER_SIZE.to_le_bytes());
    dib.extend_from_slice(&(width as i32).to_le_bytes());
    dib.extend_from_slice(&(height as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&image_size_u32.to_le_bytes());
    dib.extend_from_slice(&[0u8; 16]);
    let row_bytes = width_usize * 4;
    for row in (0..height_usize).rev() {
        let line = &rgba[row * row_bytes..(row + 1) * row_bytes];
        for px in line.chunks_exact(4) {
            dib.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    Ok(dib)
}

pub fn png_to_dib(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (w, h, rgba) = decode_png_to_rgba(png_bytes)?;
    rgba_to_dib(w, h, &rgba)
}

/// Top-down 32-bit BGRA rows to RGB PNG (compat helper).
pub fn encode_bgra_png(width: u32, height: u32, bgra: &[u8]) -> Result<Vec<u8>, String> {
    let rgba = bgra_to_rgba(width, height, checked_stride(width)?, bgra)?;
    encode_rgba_png(width, height, &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_strided_bgra_to_tight_rgba() {
        // 2x2 with 4 bytes of padding per row (stride = 12)
        let bgra = [
            255, 0, 0, 12, 0, 255, 0, 34, 99, 99, 99, 99, // row 0: blue, green
            0, 0, 255, 56, 10, 20, 30, 78, 88, 88, 88, 88, // row 1: red, (30,20,10)
        ];
        let rgba = bgra_to_rgba(2, 2, 12, &bgra).unwrap();
        assert_eq!(
            rgba,
            vec![0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 30, 20, 10, 255]
        );
    }

    #[test]
    fn rejects_invalid_strides_and_overflows() {
        assert!(bgra_to_rgba(2, 1, 4, &[0; 8]).is_err());
        assert!(bgra_to_rgba(2, 2, 8, &[0; 12]).is_err());
        assert!(checked_byte_len(u32::MAX, u32::MAX).is_err());
        assert!(checked_byte_len(0, 10).is_err());
    }

    #[test]
    fn crop_uses_separate_endpoint_rounding() {
        let crop = resolve_crop_bounds(100, 100, ImageRect::new(10.4, 20.6, 5.2, 5.2)).unwrap();
        // left = round(10.4)=10, right = round(15.6)=16 -> w=6
        // top = round(20.6)=21, bottom = round(25.8)=26 -> h=5
        assert_eq!(
            crop,
            CropBounds {
                x: 10,
                y: 21,
                width: 6,
                height: 5
            }
        );
    }

    #[test]
    fn rgba_becomes_bottom_up_bgra_dib_directly() {
        // Top row blue, bottom row red (RGBA)
        let rgba = [0, 0, 255, 255, 255, 0, 0, 255];
        let dib = rgba_to_dib(1, 2, &rgba).unwrap();
        assert_eq!(&dib[0..4], &40u32.to_le_bytes());
        assert_eq!(&dib[4..8], &1i32.to_le_bytes());
        assert_eq!(&dib[8..12], &2i32.to_le_bytes());
        assert_eq!(&dib[14..16], &32u16.to_le_bytes());
        assert_eq!(dib.len(), 40 + 8);
        // Bottom row first (red -> BGRA [0,0,255,255])
        assert_eq!(&dib[40..44], &[0, 0, 255, 255]);
        // Top row second (blue -> BGRA [255,0,0,255])
        assert_eq!(&dib[44..48], &[255, 0, 0, 255]);
    }
}
