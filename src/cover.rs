use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, Rgba};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::config::CoverMode;
use crate::library::load_cover_bytes;
use crate::theme::Theme;

#[derive(Default)]
pub struct CoverCache {
    loaded_track_id: Option<usize>,
    image: Option<DynamicImage>,
    cached_dims: (u16, u16),
    cached_mode: Option<CoverMode>,
    cached_accent: Color,
    cached_lines: Vec<Line<'static>>,
}

impl CoverCache {
    pub fn clear(&mut self) {
        self.loaded_track_id = None;
        self.image = None;
        self.cached_dims = (0, 0);
        self.cached_mode = None;
        self.cached_lines.clear();
    }

    pub fn set_track(&mut self, track_id: usize, path: &Path) {
        if self.loaded_track_id == Some(track_id) {
            return;
        }
        self.loaded_track_id = Some(track_id);
        self.cached_dims = (0, 0);
        self.cached_mode = None;
        self.cached_lines.clear();
        // Downscale immediately to max 128x128 (~64 KB RAM) instead of keeping full multi-MB art.
        self.image = load_cover_bytes(path)
            .and_then(|bytes| decode_cover(&bytes))
            .map(|img| img.thumbnail(128, 128));
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn image(&self) -> Option<&DynamicImage> {
        self.image.as_ref()
    }

    /// Returns borrowed `Line<'_>` slices referencing `self.cached_lines` with zero per-frame String clones.
    pub fn render_borrowed(
        &mut self,
        width: u16,
        height: u16,
        mode: CoverMode,
        theme: &Theme,
    ) -> Vec<Line<'_>> {
        if width == 0 || height == 0 {
            return Vec::new();
        }

        if self.cached_dims != (width, height)
            || self.cached_mode != Some(mode)
            || self.cached_accent != theme.accent
            || self.cached_lines.is_empty()
        {
            self.cached_dims = (width, height);
            self.cached_mode = Some(mode);
            self.cached_accent = theme.accent;
            self.cached_lines = match (&self.image, mode) {
                (Some(img), CoverMode::Color) => build_halfblock_lines(img, width, height, false),
                (Some(img), CoverMode::Mono) => build_halfblock_lines(img, width, height, true),
                (None, _) | (_, CoverMode::Hidden) => build_vinyl_fallback(width, height, theme),
            };
        }

        self.cached_lines
            .iter()
            .map(|line| {
                let spans: Vec<Span<'_>> = line
                    .spans
                    .iter()
                    .map(|s| Span::styled(s.content.as_ref(), s.style))
                    .collect();
                Line::from(spans)
            })
            .collect()
    }
}

const MAX_COVER_ALLOC: u64 = 64 * 1024 * 1024;
const MAX_COVER_DIMENSION: u32 = 8192;

fn decode_cover(bytes: &[u8]) -> Option<DynamicImage> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_COVER_ALLOC);
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    decode_cover_with_limits(bytes, limits)
}

fn decode_cover_with_limits(bytes: &[u8], limits: image::Limits) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    reader.decode().ok()
}

fn build_halfblock_lines(
    img: &DynamicImage,
    max_w: u16,
    max_h: u16,
    mono: bool,
) -> Vec<Line<'static>> {
    let (src_w, src_h) = img.dimensions();
    if src_w == 0 || src_h == 0 {
        return Vec::new();
    }

    let target_max_w = max_w as f32;
    let target_max_h = (max_h as f32) * 2.0;
    let scale = (target_max_w / src_w as f32).min(target_max_h / src_h as f32);

    let dst_w = ((src_w as f32 * scale).round() as u32).clamp(2, max_w as u32);
    let mut dst_h = ((src_h as f32 * scale).round() as u32).clamp(2, (max_h as u32) * 2);
    if dst_h % 2 == 1 && dst_h > 2 {
        dst_h -= 1;
    }

    let resized = img.resize_exact(dst_w, dst_h, FilterType::Triangle).to_rgba8();
    let rows = (dst_h / 2) as usize;
    let pad_top = (max_h as usize).saturating_sub(rows) / 2;
    let pad_left = (max_w as usize).saturating_sub(dst_w as usize) / 2;

    let mut lines = Vec::with_capacity(max_h as usize);
    for _ in 0..pad_top {
        lines.push(Line::raw(""));
    }

    for row in 0..rows {
        let y_top = (row * 2) as u32;
        let y_bot = (row * 2 + 1).min(dst_h as usize - 1) as u32;
        let mut spans = Vec::with_capacity(dst_w as usize + 1);
        if pad_left > 0 {
            spans.push(Span::raw(" ".repeat(pad_left)));
        }

        for x in 0..dst_w {
            let fg = pixel_to_color(*resized.get_pixel(x, y_top), mono);
            let bg = pixel_to_color(*resized.get_pixel(x, y_bot), mono);
            spans.push(Span::styled("▀", Style::default().fg(fg).bg(bg)));
        }
        lines.push(Line::from(spans));
    }

    lines
}

fn pixel_to_color(px: Rgba<u8>, mono: bool) -> Color {
    let [r, g, b, a] = px.0;
    if a < 32 {
        return Color::Reset;
    }
    if !mono {
        return Color::Rgb(r, g, b);
    }

    let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32).round() as u8;
    Color::Rgb(luma, luma, luma)
}

fn build_vinyl_fallback(width: u16, height: u16, theme: &Theme) -> Vec<Line<'static>> {
    let art: &[(&str, Color)] = &[
        ("   ╭──────────╮   ", theme.muted),
        ("  ╱  ╭──────╮  ╲  ", theme.muted),
        (" │  ╱  ╭──╮  ╲  │ ", theme.accent),
        (" │ │  │ ♪♪ │  │ │ ", theme.playing),
        (" │  ╲  ╰──╯  ╱  │ ", theme.accent),
        ("  ╲  ╰──────╯  ╱  ", theme.muted),
        ("   ╰──────────╯   ", theme.muted),
    ];

    let pad_top = (height as usize).saturating_sub(art.len()) / 2;
    let mut lines = Vec::with_capacity(height as usize);
    for _ in 0..pad_top {
        lines.push(Line::raw(""));
    }

    for &(row, color) in art.iter().take(height as usize) {
        let row_chars = row.chars().count();
        let pad_left = (width as usize).saturating_sub(row_chars) / 2;
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad_left)),
            Span::styled(row.to_string(), Style::default().fg(color)),
        ]));
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, ImageFormat, Rgb};
    use std::io::Cursor;

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = DynamicImage::new_rgb8(width, height);
        let mut bytes = Cursor::new(Vec::new());
        img.write_to(&mut bytes, ImageFormat::Png).expect("encode png");
        bytes.into_inner()
    }

    #[test]
    fn decode_cover_accepts_valid_png() {
        let bytes = png_bytes(4, 4);
        let img = decode_cover(&bytes).expect("decode png");
        assert_eq!(img.dimensions(), (4, 4));
    }

    #[test]
    fn decode_cover_rejects_oversized_dimensions() {
        let bytes = png_bytes(4, 4);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(2);
        assert!(decode_cover_with_limits(&bytes, limits).is_none());
    }

    #[test]
    fn decode_cover_rejects_malformed_bytes() {
        assert!(decode_cover(b"not an image").is_none());
        assert!(decode_cover(&[]).is_none());
    }

    #[test]
    fn halfblock_renders_both_color_and_mono() {
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_fn(8, 8, |x, y| {
            Rgb([(x * 30) as u8, (y * 30) as u8, 128])
        }));

        let color_lines = build_halfblock_lines(&img, 12, 6, false);
        assert!(!color_lines.is_empty());

        let mono_lines = build_halfblock_lines(&img, 12, 6, true);
        assert!(!mono_lines.is_empty());
    }
}
