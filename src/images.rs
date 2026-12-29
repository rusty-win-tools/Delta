use crate::{text, work::Progress};
use anyhow::{Context as _, Result, ensure};
use image::{ImageReader, Limits, Rgba, RgbaImage, imageops};
use pulse_ui::{Palette, egui::*};
use std::io::Cursor;

const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 16_777_216;
const TILE: u32 = 16;

fn decode(bytes: Option<&[u8]>) -> Result<RgbaImage> {
    let Some(bytes) = bytes else {
        return Ok(RgbaImage::new(0, 0));
    };
    let reader = || -> Result<_> {
        let mut r = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_DIMENSION);
        limits.max_image_height = Some(MAX_DIMENSION);
        limits.max_alloc = Some(192 * 1024 * 1024);
        r.limits(limits);
        Ok(r)
    };
    let (width, height) = reader()?
        .into_dimensions()
        .context("Cannot read image dimensions.")?;
    ensure!(
        width > 0
            && height > 0
            && width <= MAX_DIMENSION
            && height <= MAX_DIMENSION
            && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Image exceeds 8192 px per side or 16 megapixels."
    );
    Ok(reader()?
        .decode()
        .context("Cannot decode image.")?
        .into_rgba8())
}

#[derive(Clone, Copy)]
struct Region {
    bounds: Rect,
    pixels: u64,
}

fn group(mut tiles: Vec<Option<Region>>, columns: usize, rows: usize) -> Vec<Region> {
    let mut groups = Vec::new();
    let mut stack = Vec::new();
    for start in 0..tiles.len() {
        let Some(mut group) = tiles[start].take() else {
            continue;
        };
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % columns, i / columns);
            for ny in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(columns - 1) {
                    let index = ny * columns + nx;
                    if let Some(region) = tiles[index].take() {
                        group.bounds = group.bounds.union(region.bounds);
                        group.pixels += region.pixels;
                        stack.push(index);
                    }
                }
            }
        }
        groups.push(group);
    }
    groups
}

fn display_size(w: u32, h: u32, limit: u32) -> (u32, u32) {
    let divisor = w.max(h).div_ceil(limit).max(1);
    (w.div_ceil(divisor), h.div_ceil(divisor))
}

struct Difference {
    mask: RgbaImage,
    regions: Vec<Region>,
    changed: u64,
    compared: u64,
    size: Vec2,
}

fn difference(
    left: &RgbaImage,
    right: &RgbaImage,
    texture_limit: u32,
    p: &Progress,
) -> Result<Difference> {
    let width = left.width().max(right.width());
    let height = left.height().max(right.height());
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Combined image canvas exceeds 16 megapixels."
    );
    let columns = width.div_ceil(TILE) as usize;
    let rows = height.div_ceil(TILE) as usize;
    let mut tiles = vec![None; columns * rows];
    let (w, h) = display_size(width, height, texture_limit);
    let mut mask = RgbaImage::new(w, h);
    let (mut changed, mut compared) = (0, 0);
    for y in 0..height {
        p.check()?;
        for x in 0..width {
            let a = left.get_pixel_checked(x, y);
            let b = right.get_pixel_checked(x, y);
            if a.is_none() && b.is_none() {
                continue;
            }
            compared += 1;
            if a == b {
                continue;
            }
            changed += 1;
            // Any changed source pixel lights up the display pixel, even at a
            // reduced texture size. Missing pixels differ from transparent ones.
            mask.put_pixel(x * w / width, y * h / height, Rgba([255; 4]));
            let index = (y / TILE) as usize * columns + (x / TILE) as usize;
            let tile = tiles[index].get_or_insert(Region {
                bounds: Rect::NOTHING,
                pixels: 0,
            });
            tile.pixels += 1;
            let pos = pos2(x as f32, y as f32);
            tile.bounds.extend_with(pos);
            tile.bounds.extend_with(pos + Vec2::splat(1.));
        }
    }
    Ok(Difference {
        mask,
        regions: group(tiles, columns, rows),
        changed,
        compared,
        size: vec2(width as f32, height as f32),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Split,
    Overlay,
    Mask,
}

pub struct Images {
    originals: [Option<TextureHandle>; 2],
    mask: TextureHandle,
    dimensions: [Vec2; 2],
    size: Vec2,
    regions: Vec<Region>,
    index: usize,
    summary: String,
    mode: Mode,
    highlighted: bool,
    blend: f32,
    zoom: Option<f32>,
    center: Vec2,
}

fn texture(ctx: &Context, name: &str, image: &RgbaImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let colors = ColorImage::from_rgba_unmultiplied(size, image);
    ctx.load_texture(name, colors, TextureOptions::NEAREST)
}

impl Images {
    pub fn load(ctx: &Context, bytes: [Option<&[u8]>; 2], p: &Progress) -> Result<Self> {
        let limit = ctx.input(|i| i.max_texture_side).clamp(1, 4096) as u32;
        let left = decode(bytes[0])?;
        p.check()?;
        let right = decode(bytes[1])?;
        let diff = difference(&left, &right, limit, p)?;
        let mask = texture(ctx, "changed-pixels", &diff.mask);
        let dimensions = [&left, &right].map(|img| vec2(img.width() as f32, img.height() as f32));
        let originals = [left, right].map(|mut image| {
            if image.is_empty() {
                return None;
            }
            let (w, h) = display_size(image.width(), image.height(), limit);
            if image.dimensions() != (w, h) {
                image = imageops::resize(&image, w, h, imageops::FilterType::Triangle);
            }
            Some(texture(ctx, "original", &image))
        });
        let summary = format!(
            "{} changed pixels  ·  {:.3}%  |  {}×{}  →  {}×{}",
            diff.changed,
            diff.changed as f64 * 100. / diff.compared as f64,
            dimensions[0].x,
            dimensions[0].y,
            dimensions[1].x,
            dimensions[1].y
        );
        Ok(Self {
            originals,
            mask,
            dimensions,
            size: diff.size,
            regions: diff.regions,
            index: 0,
            summary,
            mode: Mode::Split,
            highlighted: true,
            blend: 0.5,
            zoom: None,
            center: diff.size * 0.5,
        })
    }

    pub fn show(&mut self, ui: &mut Ui, t: Palette) {
        ui.horizontal_wrapped(|ui| {
            if text::navigation(ui, t, &mut self.index, self.regions.len(), "region") {
                self.center = self.regions[self.index].bounds.center().to_vec2();
            }
            ui.label(pulse_ui::small(t, &self.summary));
        });
        let mut zoom = 1.;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.mode, Mode::Split, "Side by side");
            ui.selectable_value(&mut self.mode, Mode::Overlay, "Overlay");
            ui.selectable_value(&mut self.mode, Mode::Mask, "Changes");
            if self.mode != Mode::Mask {
                ui.checkbox(&mut self.highlighted, "Highlight");
            }
            if self.mode == Mode::Overlay {
                ui.add(Slider::new(&mut self.blend, 0.0..=1.0).show_value(false))
                    .on_hover_text("Right image opacity");
            }
            if ui.button("Fit").clicked() {
                self.zoom = None;
            }
            if ui.button("1:1").clicked() {
                self.zoom = Some(1.);
            }
            if pulse_ui::glyph_button(ui, "\u{e71f}", "Zoom out").clicked() {
                zoom = 0.5;
            }
            if pulse_ui::glyph_button(ui, "\u{e8a3}", "Zoom in").clicked() {
                zoom = 2.;
            }
        });
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(vec2(40., 40.)),
            Sense::click_and_drag(),
        );
        let split = self.mode == Mode::Split;
        let pane_size = if split {
            vec2(rect.width() * 0.5 - 3., rect.height())
        } else {
            rect.size()
        };
        let fit = ((pane_size.x - 16.) / self.size.x)
            .min((pane_size.y - 16.) / self.size.y)
            .clamp(0.001, 32.);
        if response.double_clicked() {
            self.zoom = None;
        }
        if zoom != 1. {
            self.zoom = Some((self.zoom.unwrap_or(fit) * zoom).clamp(0.001, 128.));
        }
        let scale = self.zoom.unwrap_or(fit);
        if response.dragged() {
            self.center -= response.drag_delta() / scale;
        }
        let half = (pane_size / (scale * 2.)).min(self.size * 0.5);
        self.center = self.center.clamp(half, self.size - half);
        response
            .on_hover_cursor(CursorIcon::Grab)
            .on_hover_text("Drag to pan · double-click to fit");
        for side in 0..if split { 2 } else { 1 } {
            let pane = Rect::from_min_size(
                rect.min + vec2(side as f32 * (pane_size.x + 6.), 0.),
                pane_size,
            );
            let painter = ui.painter().with_clip_rect(pane);
            painter.rect_filled(pane, pulse_ui::RADIUS, t.panel);
            let origin = pane.center() - self.center * scale;
            let canvas = Rect::from_min_size(origin, self.size * scale);
            painter.rect_filled(canvas, 0, t.surface);
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
            if self.mode != Mode::Mask {
                for i in 0..2 {
                    if split && i != side {
                        continue;
                    }
                    if let Some(texture) = &self.originals[i] {
                        let alpha = if split || i == 0 { 1. } else { self.blend };
                        painter.image(
                            texture.id(),
                            Rect::from_min_size(origin, self.dimensions[i] * scale),
                            uv,
                            Color32::WHITE.gamma_multiply(alpha),
                        );
                    }
                }
            }
            if self.mode == Mode::Mask || self.highlighted {
                let color = if self.mode == Mode::Mask {
                    t.danger
                } else {
                    [t.danger, t.series[0]][side].gamma_multiply(0.62)
                };
                painter.image(self.mask.id(), canvas, uv, color);
                if let Some(region) = self.regions.get(self.index) {
                    let r = Rect::from_min_size(
                        origin + region.bounds.min.to_vec2() * scale,
                        region.bounds.size() * scale,
                    );
                    painter.rect_stroke(
                        r.expand(3.),
                        2,
                        Stroke::new(2_f32, t.warning),
                        StrokeKind::Outside,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_pairs_highlight_real_rgba_changes_and_group_nearby_pixels() -> Result<()> {
        let dir = crate::fixture()?;
        let left = dir.path().join("a.png");
        let right = dir.path().join("b.png");
        let mut image = RgbaImage::from_pixel(128, 64, Rgba([5, 5, 5, 255]));
        image.save(&left)?;
        image.put_pixel(15, 16, Rgba([5, 5, 5, 0]));
        image.put_pixel(16, 16, Rgba([6, 5, 5, 255]));
        image.put_pixel(110, 13, Rgba([5, 5, 9, 255]));
        image.save(&right)?;
        let a = decode(Some(&std::fs::read(left)?))?;
        let b = decode(Some(&std::fs::read(right)?))?;
        let d = difference(&a, &b, 128, &Progress::default())?;
        assert_eq!(d.changed, 3);
        assert_eq!(d.regions.len(), 2);
        assert_eq!(d.mask.get_pixel(15, 16)[3], 255);
        assert_eq!(d.mask.get_pixel(14, 16)[3], 0);
        assert!(
            d.regions
                .iter()
                .any(|r| r.pixels == 2 && r.bounds.width() == 2.)
        );
        Ok(())
    }

    #[test]
    fn dimension_differences_include_transparency_and_survive_texture_reduction() -> Result<()> {
        let d = difference(
            &RgbaImage::new(2, 1),
            &RgbaImage::new(1, 2),
            1,
            &Progress::default(),
        )?;
        assert_eq!((d.compared, d.changed), (3, 2));
        assert_eq!(d.mask.get_pixel(0, 0)[3], 255);
        Ok(())
    }

    #[test]
    fn inspect_a_png_pair_and_advance_the_overlay_to_the_next_region() -> Result<()> {
        let dir = crate::fixture()?;
        let paths = ["before.png", "after.png"].map(|name| dir.path().join(name));
        let mut image = RgbaImage::new(128, 16);
        image.save(&paths[0])?;
        for x in [5, 100] {
            image.put_pixel(x, 4, Rgba([42, 42, 42, 255]));
        }
        image.save(&paths[1])?;
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        for family in ["Semibold", "Glyphs"] {
            fonts.families.insert(
                FontFamily::Name(family.into()),
                fonts.families[&FontFamily::Proportional].clone(),
            );
        }
        ctx.set_fonts(fonts);
        let mut progress = Progress::default();
        let result = crate::compare::compare(paths, &mut progress)?;
        let preview = crate::compare::preview(&result.rows[0], &ctx, &mut progress)?;
        let crate::compare::Content::Image(mut view) = preview.content else {
            panic!("Missing image viewer");
        };
        view.mode = Mode::Overlay;
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key: Key::F7,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let t = Palette::new(false, "Delta");
        let _ = ctx.run(input, |ctx| {
            pulse_ui::body(t).show(ctx, |ui| view.show(ui, t));
        });
        assert_eq!(view.regions[view.index].bounds.left(), 100.);
        Ok(())
    }
}
