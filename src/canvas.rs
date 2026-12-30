// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A small drawing surface for charts, styled after the nexte.st home page.

use ab_glyph::{Font as _, FontRef, GlyphId, PxScale, point};
use anyhow::{Context, Result};
use camino::Utf8Path;
use harfrust::{Buffer, Font, ShapeOptions, ShaperFont};
use image::{RgbImage, imageops};
use plotters::{coord::Shift, prelude::*, style::text_anchor::HPos};

// Plotters doesn't antialias thick lines, so we draw everything at a larger size and then
// scale the image down.
const SCALE: u32 = 3;

// The top of the page has a soft teal glow, like the nexte.st home page.
const GLOW_COLOR: [f64; 3] = [0.0, 110.0, 140.0];
const GLOW_RADIUS_Y: f64 = 380.0;

/// A position in pixels, from the top left of the final image.
pub type Point = (f64, f64);

/// A surface to draw on. All positions and sizes are in pixels of the final image.
pub struct Canvas<'a> {
    background: RGBColor,
    area: DrawingArea<BitMapBackend<'a>, Shift>,
}

impl Canvas<'_> {
    /// Creates a PNG file at `output_path` with whatever `draw` draws.
    pub fn render<F>(background: &Background, output_path: &Utf8Path, draw: F) -> Result<()>
    where
        F: FnOnce(&Canvas<'_>) -> Result<()>,
    {
        let mut pixels = background.pixels.clone();
        let (width, height) = pixels.dimensions();

        {
            let canvas = Canvas {
                background: background.color,
                area: BitMapBackend::with_buffer(&mut pixels, (width, height)).into_drawing_area(),
            };
            draw(&canvas)?;
            canvas.area.present()?;
        }

        imageops::thumbnail(&pixels, width / SCALE, height / SCALE)
            .save(output_path)
            .with_context(|| format!("failed to write chart to {output_path}"))
    }

    /// Draws a connected line through `points`.
    pub fn line(&self, points: &[Point], color: RGBColor, width: f64) -> Result<()> {
        let points: Vec<_> = points.iter().copied().map(scale_point).collect();
        self.area.draw(&PathElement::new(
            points,
            color.stroke_width(scale(width) as u32),
        ))?;
        Ok(())
    }

    /// Fills the polygon with corners at `points`.
    pub fn fill(&self, points: &[Point], color: RGBAColor) -> Result<()> {
        let points: Vec<_> = points.iter().copied().map(scale_point).collect();
        self.area.draw(&Polygon::new(points, color))?;
        Ok(())
    }

    /// Draws a dot with a ring in the background color, which separates it from the line that it's on.
    pub fn dot(&self, center: Point, color: RGBColor, radius: f64) -> Result<()> {
        let center = scale_point(center);
        self.area.draw(&Circle::new(
            center,
            scale(radius * 1.6),
            self.background.filled(),
        ))?;
        self.area
            .draw(&Circle::new(center, scale(radius), color.filled()))?;
        Ok(())
    }

    /// Draws a line of text, with its baseline at `position.1`.
    ///
    /// `size` is the em size, like `font-size` in CSS.
    pub fn text(
        &self,
        text: &str,
        position: Point,
        align: HPos,
        typeface: Typeface,
        size: f64,
        color: RGBColor,
    ) -> Result<()> {
        // Plotters can draw text too, but it ignores the kerning and side bearings in these
        // fonts, so letters end up unevenly spaced.
        let font = FontRef::try_from_slice(typeface.bytes())
            .with_context(|| format!("failed to parse built-in font {typeface:?}"))?;
        let units_per_em = font
            .units_per_em()
            .with_context(|| format!("built-in font {typeface:?} has no em size"))?;
        let pixels_per_unit = (size * f64::from(SCALE)) as f32 / units_per_em;
        let glyph_scale = PxScale::from(font.height_unscaled() * pixels_per_unit);

        let glyphs = typeface.shape(text)?;
        let width: i32 = glyphs
            .glyph_positions()
            .iter()
            .map(|position| position.x_advance)
            .sum();
        let width = width as f32 * pixels_per_unit;

        let (x, baseline) = scale_point(position);
        let mut x = x as f32
            - match align {
                HPos::Left => 0.0,
                HPos::Center => width / 2.0,
                HPos::Right => width,
            };

        for (info, position) in glyphs.glyph_infos().iter().zip(glyphs.glyph_positions()) {
            let glyph_id =
                u16::try_from(info.glyph_id).context("glyph ID is out of range for the font")?;
            let origin = point(
                x + position.x_offset as f32 * pixels_per_unit,
                baseline as f32 - position.y_offset as f32 * pixels_per_unit,
            );
            x += position.x_advance as f32 * pixels_per_unit;

            // Some glyphs, such as spaces, have no outline.
            let glyph = GlyphId(glyph_id).with_scale_and_position(glyph_scale, origin);
            let Some(outline) = font.outline_glyph(glyph) else {
                continue;
            };
            let corner = outline.px_bounds().min;
            let mut pixels = Vec::new();
            outline.draw(|x, y, coverage| pixels.push((x, y, coverage)));
            for (x, y, coverage) in pixels {
                let pixel = (corner.x as i32 + x as i32, corner.y as i32 + y as i32);
                self.area
                    .draw_pixel(pixel, &color.mix(f64::from(coverage.min(1.0))))?;
            }
        }
        Ok(())
    }
}

/// What a chart is drawn on top of.
///
/// Filling this in takes longer than anything else, so charts with the same colors should share it.
pub struct Background {
    color: RGBColor,
    pixels: RgbImage,
}

impl Background {
    /// Creates a background for images of the given size.
    pub fn new(width: f64, height: f64, color: RGBColor, glow_opacity: f64) -> Self {
        let glow_radius_x = width * 0.75;
        let pixels = RgbImage::from_fn(width as u32 * SCALE, height as u32 * SCALE, |x, y| {
            let x = f64::from(x) / f64::from(SCALE);
            let y = f64::from(y) / f64::from(SCALE);
            let distance = ((x - width / 2.0) / glow_radius_x).hypot(y / GLOW_RADIUS_Y);
            let opacity = glow_opacity * (1.0 - distance).max(0.0);
            let blend = |base: u8, glow: f64| {
                let base = f64::from(base);
                (base + (glow - base) * opacity).round() as u8
            };
            image::Rgb([
                blend(color.0, GLOW_COLOR[0]),
                blend(color.1, GLOW_COLOR[1]),
                blend(color.2, GLOW_COLOR[2]),
            ])
        });
        Self { color, pixels }
    }
}

/// The fonts used on nexte.st.
///
/// These are built into the binary, so that charts look the same on every machine.
#[derive(Clone, Copy, Debug)]
pub enum Typeface {
    /// Used for headings and large numbers.
    FigtreeLight,
    /// Used for all other text.
    Inter,
}

impl Typeface {
    /// Converts text to glyphs, with positions in font units.
    fn shape(self, text: &str) -> Result<Buffer> {
        let font = Font::new(self.bytes(), 0)
            .with_context(|| format!("failed to parse built-in font {self:?}"))?;
        let mut buffer = Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        harfrust::shape(&ShaperFont::new(&font), &mut buffer, ShapeOptions::new())
            .with_context(|| format!("failed to shape text `{text}`"))?;
        Ok(buffer)
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::FigtreeLight => include_bytes!("../fonts/Figtree-Light.ttf"),
            Self::Inter => include_bytes!("../fonts/Inter-Regular.ttf"),
        }
    }
}

fn scale(length: f64) -> i32 {
    (length * f64::from(SCALE)).round() as i32
}

fn scale_point((x, y): Point) -> (i32, i32) {
    (scale(x), scale(y))
}
