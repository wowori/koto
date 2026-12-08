use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, Rgba};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::config::CoverMode;
use crate::library::load_cover_bytes;
use crate::theme::Theme;

/// Width/height ratio of a terminal cell assumed by the half-block renderer.
///
/// `▀` stacks two vertical pixels per cell, so a cell twice as tall as it is
/// wide (`0.5`) renders square art as square.
pub const DEFAULT_CELL_ASPECT: f32 = 0.5;

/// Narrow/wide font guard rails; anything outside is a broken terminal report.
const MIN_CELL_ASPECT: f32 = 0.2;
const MAX_CELL_ASPECT: f32 = 1.0;

/// Reads the real cell size from the terminal. kitty, foot, and wezterm fill the
/// `TIOCGWINSZ` pixel fields; terminals that leave them at zero return `None`.
pub fn detect_cell_aspect() -> Option<f32> {
    let size = ratatui::crossterm::terminal::window_size().ok()?;
    cell_aspect_from_pixels(size.columns, size.rows, size.width, size.height)
}

fn cell_aspect_from_pixels(columns: u16, rows: u16, width: u16, height: u16) -> Option<f32> {
    if columns == 0 || rows == 0 || width == 0 || height == 0 {
        return None;
    }
    let cell_w = width as f32 / columns as f32;
    let cell_h = height as f32 / rows as f32;
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return None;
    }
    let ratio = cell_w / cell_h;
    (MIN_CELL_ASPECT..=MAX_CELL_ASPECT)
        .contains(&ratio)
        .then_some(ratio)
}

/// Config override wins, then the detected cell size, then the classic 1:2 cell.
pub fn resolve_cell_aspect(override_aspect: Option<f32>) -> f32 {
    override_aspect
        .map(|aspect| aspect.clamp(MIN_CELL_ASPECT, MAX_CELL_ASPECT))
        .or_else(detect_cell_aspect)
        .unwrap_or(DEFAULT_CELL_ASPECT)
}

#[derive(Default)]
pub struct CoverCache {
    loaded_track_id: Option<usize>,
    image: Option<DynamicImage>,
    cached_dims: (u16, u16),
    cached_mode: Option<CoverMode>,
    cached_accent: Color,
    cached_aspect: f32,
    cached_lines: Vec<Line<'static>>,
}

impl CoverCache {
    pub fn clear(&mut self) {
        self.loaded_track_id = None;
        self.image = None;
        self.cached_dims = (0, 0);
        self.cached_mode = None;
        self.cached_aspect = 0.0;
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
    ///
    /// `cell_aspect` is the terminal cell width/height ratio; it keeps art square
    /// under narrow or wide fonts instead of assuming 1:2 cells.
    pub fn render_borrowed(
        &mut self,
        width: u16,
        height: u16,
        mode: CoverMode,
        theme: &Theme,
        cell_aspect: f32,
    ) -> Vec<Line<'_>> {
        if width == 0 || height == 0 {
            return Vec::new();
        }

        if self.cached_dims != (width, height)
            || self.cached_mode != Some(mode)
            || self.cached_accent != theme.accent
            || self.cached_aspect != cell_aspect
            || self.cached_lines.is_empty()
        {
            self.cached_dims = (width, height);
            self.cached_mode = Some(mode);
            self.cached_accent = theme.accent;
            self.cached_aspect = cell_aspect;
            self.cached_lines = match (&self.image, mode) {
                (Some(img), CoverMode::Color) => {
                    build_halfblock_lines(img, width, height, false, cell_aspect)
                }
                (Some(img), CoverMode::Mono) => {
                    build_halfblock_lines(img, width, height, true, cell_aspect)
                }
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

/// Fits art into a `max_w × max_h` cell box, returning the half-block pixel
/// grid (`x` = cells, `y` = half cells) whose physical shape matches the source.
///
/// A `▀` pixel is one cell wide and half a cell tall, so it is `2 × cell_aspect`
/// times wider than tall; dividing the source aspect by that factor compensates
/// for narrow fonts (Iosevka ≈ 0.4) and wide ones instead of assuming 1:2 cells.
fn fit_cover_pixels(src_w: u32, src_h: u32, max_w: u16, max_h: u16, cell_aspect: f32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (0, 0);
    }

    let cell_aspect = cell_aspect.clamp(MIN_CELL_ASPECT, MAX_CELL_ASPECT);
    let max_px_w = max_w as f32;
    let max_px_h = (max_h as f32) * 2.0;
    let ratio = (src_w as f32 / src_h as f32) / (2.0 * cell_aspect);

    let (mut dst_w, mut dst_h) = (max_px_w, max_px_w / ratio);
    if dst_h > max_px_h {
        dst_h = max_px_h;
        dst_w = max_px_h * ratio;
    }

    let dst_w = (dst_w.round() as u32).clamp(2, (max_w as u32).max(2));
    // Round to whole cell rows (two pixels each) so a square cover never loses
    // a full row to the even-height requirement.
    let rows = (dst_h / 2.0).round().clamp(1.0, max_h as f32) as u32;
    (dst_w, rows * 2)
}

fn build_halfblock_lines(
    img: &DynamicImage,
    max_w: u16,
    max_h: u16,
    mono: bool,
    cell_aspect: f32,
) -> Vec<Line<'static>> {
    let (src_w, src_h) = img.dimensions();
    let (dst_w, dst_h) = fit_cover_pixels(src_w, src_h, max_w, max_h, cell_aspect);
    if dst_w < 2 || dst_h < 2 {
        return Vec::new();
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

        let color_lines = build_halfblock_lines(&img, 12, 6, false, DEFAULT_CELL_ASPECT);
        assert!(!color_lines.is_empty());

        let mono_lines = build_halfblock_lines(&img, 12, 6, true, DEFAULT_CELL_ASPECT);
        assert!(!mono_lines.is_empty());
    }

    #[test]
    fn cell_aspect_comes_from_reported_pixel_size() {
        // 100x40 cells on an 800x800 px terminal => 8x20 px cells => 0.4
        assert_eq!(cell_aspect_from_pixels(100, 40, 800, 800), Some(0.4));
        assert_eq!(cell_aspect_from_pixels(100, 40, 800, 1000), Some(0.32));
        assert_eq!(cell_aspect_from_pixels(0, 40, 800, 800), None);
        assert_eq!(cell_aspect_from_pixels(100, 40, 0, 0), None);
        // 0.1 is outside any real font: treat as broken report.
        assert_eq!(cell_aspect_from_pixels(10, 1, 100, 100), None);
    }

    #[test]
    fn explicit_cell_aspect_overrides_detection() {
        assert_eq!(resolve_cell_aspect(Some(0.42)), 0.42);
        assert_eq!(resolve_cell_aspect(Some(0.01)), MIN_CELL_ASPECT);
        assert_eq!(resolve_cell_aspect(Some(9.0)), MAX_CELL_ASPECT);
    }

    #[test]
    fn cover_pixels_compensate_for_narrow_cells() {
        // Standard 1:2 cell: square art fills the box exactly.
        assert_eq!(fit_cover_pixels(8, 8, 20, 10, 0.5), (20, 20));
        // Narrow Iosevka-like cell: same width needs fewer rows to stay square.
        assert_eq!(fit_cover_pixels(8, 8, 20, 10, 0.4), (20, 16));
        // Wide art still respects both bounds.
        assert_eq!(fit_cover_pixels(16, 8, 20, 10, 0.5), (20, 10));

        let (w, h) = fit_cover_pixels(7, 5, 13, 7, 0.37);
        assert!((2..=13).contains(&w));
        assert!((2..=14).contains(&h));
        assert_eq!(h % 2, 0, "half-block rows need an even pixel height");

        assert_eq!(fit_cover_pixels(0, 5, 20, 10, 0.5), (0, 0));
        assert_eq!(fit_cover_pixels(8, 8, 0, 10, 0.5), (0, 0));
    }

    #[test]
    fn halfblock_geometry_follows_cell_aspect() {
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_fn(8, 8, |_, _| Rgb([30, 60, 90])));

        let standard = build_halfblock_lines(&img, 20, 10, false, 0.5);
        assert_eq!(standard.len(), 10);
        assert!(standard.iter().all(|line| line.width() == 20));

        let narrow = build_halfblock_lines(&img, 20, 10, false, 0.4);
        assert_eq!(narrow.len(), 9); // one centering row + 8 art rows
        assert_eq!(narrow[0].width(), 0);
        assert!(narrow[1..].iter().all(|line| line.width() == 20));
    }
}
