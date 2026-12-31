use crate::scan::Progress;
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageEncoder, ImageReader, Limits, Rgba, RgbaImage, imageops};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::Cursor;

const MAX_PIXELS: u64 = 16_777_216;
const TILE: u32 = 16;

#[derive(Clone, Copy, Serialize)]
struct Region {
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
    pixels: u32,
}

impl Region {
    fn include(&mut self, other: Self) {
        self.x = self.x.min(other.x);
        self.y = self.y.min(other.y);
        self.right = self.right.max(other.right);
        self.bottom = self.bottom.max(other.bottom);
        self.pixels += other.pixels;
    }
}

fn group(mut tiles: Vec<Option<Region>>, columns: usize) -> Vec<Region> {
    let rows = tiles.len() / columns;
    let mut regions = vec![];
    let mut visit = vec![];
    for start in 0..tiles.len() {
        let Some(mut region) = tiles[start].take() else {
            continue;
        };
        visit.push(start);
        while let Some(index) = visit.pop() {
            let (x, y) = (index % columns, index / columns);
            for row in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(columns - 1) {
                    let next = row * columns + col;
                    if let Some(adjacent) = tiles[next].take() {
                        region.include(adjacent);
                        visit.push(next);
                    }
                }
            }
        }
        regions.push(region);
    }
    regions
}

fn decode(bytes: Option<&[u8]>) -> Result<RgbaImage> {
    let Some(bytes) = bytes else {
        return Ok(RgbaImage::new(0, 0));
    };
    let reader = || -> Result<_> {
        let mut input = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(192 << 20);
        input.limits(limits);
        Ok(input)
    };
    let (w, h) = reader()?.into_dimensions()?;
    ensure!(
        (1..=8192).contains(&w)
            && (1..=8192).contains(&h)
            && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "Image exceeds 8192 px per side or 16 megapixels."
    );
    Ok(reader()?.decode()?.into_rgba8())
}

fn png(image: &RgbaImage) -> Result<String> {
    let mut data = vec![];
    image::codecs::png::PngEncoder::new(&mut data).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(STANDARD.encode(data))
}

pub fn compare(bytes: [Option<&[u8]>; 2], p: &Progress) -> Result<Value> {
    let a = decode(bytes[0])?;
    p.check()?;
    let b = decode(bytes[1])?;
    let (width, height) = (a.width().max(b.width()), a.height().max(b.height()));
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Combined image canvas exceeds 16 megapixels."
    );
    let columns = width.div_ceil(TILE) as usize;
    let mut tiles = vec![None::<Region>; columns * height.div_ceil(TILE) as usize];
    let factor = width
        .max(height)
        .div_ceil(4096)
        .max(if width * height > 4_194_304 { 2 } else { 1 });
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut mask = RgbaImage::new(w, h);
    let (mut changed, mut compared) = (0, 0);
    for y in 0..height {
        p.check()?;
        for x in 0..width {
            let left = a.get_pixel_checked(x, y);
            let right = b.get_pixel_checked(x, y);
            if left.is_none() && right.is_none() {
                continue;
            }
            compared += 1;
            if left != right {
                changed += 1;
                let index = (y / TILE) as usize * columns + (x / TILE) as usize;
                let changed_pixel = Region {
                    x,
                    y,
                    right: x + 1,
                    bottom: y + 1,
                    pixels: 1,
                };
                if let Some(region) = &mut tiles[index] {
                    region.include(changed_pixel);
                } else {
                    tiles[index] = Some(changed_pixel);
                }
                // A single changed pixel must survive reduction of the display canvas.
                mask.put_pixel(x * w / width, y * h / height, Rgba([255, 87, 32, 255]));
            }
        }
    }
    let render = |image: &RgbaImage| -> Result<String> {
        p.check()?;
        let mut canvas = RgbaImage::new(w, h);
        if !image.is_empty() {
            let scaled = imageops::resize(
                image,
                image.width().div_ceil(factor),
                image.height().div_ceil(factor),
                imageops::FilterType::Triangle,
            );
            imageops::replace(&mut canvas, &scaled, 0, 0);
        }
        png(&canvas)
    };
    Ok(
        json!({"running":false,"kind":"image","left":render(&a)?,"right":render(&b)?,"mask":png(&mask)?,
        "sizes":[a.dimensions(),b.dimensions()],"changed":changed,"compared":compared,"scale":factor,
        "width":width,"height":height,"regions":group(tiles, columns)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_group_touching_tiles_without_losing_exact_pixel_bounds() -> Result<()> {
        let mut image = RgbaImage::new(96, 48);
        let before = STANDARD.decode(png(&image)?)?;
        for (x, y) in [(15, 15), (16, 16), (17, 16), (80, 16)] {
            image.put_pixel(x, y, Rgba([1, 2, 3, 255]));
        }
        let after = STANDARD.decode(png(&image)?)?;
        let data = compare([Some(&before), Some(&after)], &Progress::default())?;
        assert_eq!(data["changed"], 4);
        assert_eq!(data["regions"].as_array().unwrap().len(), 2);
        assert_eq!(
            data["regions"][0],
            json!({"x":15,"y":15,"right":18,"bottom":17,"pixels":3})
        );
        Ok(())
    }

    #[test]
    fn missing_pixels_are_not_equal_to_transparency() -> Result<()> {
        let a = STANDARD.decode(png(&RgbaImage::new(2, 1))?)?;
        let b = STANDARD.decode(png(&RgbaImage::new(1, 2))?)?;
        let data = compare([Some(&a), Some(&b)], &Progress::default())?;
        assert_eq!(data["compared"], 3);
        assert_eq!(data["changed"], 2);
        Ok(())
    }
}
