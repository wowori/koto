use std::ops::Range;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, MainTab, Modal, PlaylistFocus, PromptPurpose, RepeatMode, VisualizerStyle};
use crate::config::{Action, CoverMode};
use crate::theme::Theme;

const BAR_CHARS: &[char] = &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub fn draw(frame: &mut Frame, app: &mut App) -> usize {
    let area = frame.area();
    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(8), Constraint::Length(1)])
        .split(area);

    let main_area = root_chunks[0];
    let footer_area = root_chunks[1];

    let viz_bands = if main_area.width >= 88 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(sidebar_width(main_area.width)),
                Constraint::Length(1),
                Constraint::Min(36),
            ])
            .split(main_area);

        let bands = draw_now_playing(frame, app, cols[0], true);
        draw_vertical_divider(frame, cols[1], app.theme.muted);
        draw_main_panel(frame, app, cols[2]);
        bands
    } else {
        let top_h = if main_area.height >= 20 { 10 } else { 7 };
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(top_h),
                Constraint::Length(1),
                Constraint::Min(6),
            ])
            .split(main_area);

        let bands = draw_now_playing_compact(frame, app, rows[0]);
        draw_horizontal_divider(frame, rows[1], app.theme.muted);
        draw_main_panel(frame, app, rows[2]);
        bands
    };

    draw_footer(frame, app, footer_area);

    if let Some(modal) = app.modal.clone() {
        draw_modal(frame, app, &modal, area);
    }

    viz_bands
}

fn sidebar_width(total_w: u16) -> u16 {
    ((total_w as f32 * 0.34).round() as u16).clamp(30, 42)
}

fn draw_vertical_divider(frame: &mut Frame, area: Rect, color: Color) {
    let lines: Vec<Line> = (0..area.height)
        .map(|_| Line::from(Span::styled("│", Style::default().fg(color))))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_horizontal_divider(frame: &mut Frame, area: Rect, color: Color) {
    let line = Line::from(Span::styled(
        "─".repeat(area.width as usize),
        Style::default().fg(color),
    ));
    frame.render_widget(Paragraph::new(line), area);
}

fn draw_now_playing(frame: &mut Frame, app: &mut App, area: Rect, show_cover: bool) -> usize {
    let container = Block::default()
        .padding(Padding::new(1, 1, 0, 0))
        .style(Style::default().bg(Color::Reset).fg(Color::Reset));
    let inner = container.inner(area);
    frame.render_widget(container, area);

    if inner.width < 8 || inner.height < 4 {
        return 16;
    }

    let header_h = 1;
    let show_viz = app.visualizer_style != VisualizerStyle::Off && inner.height >= 10;
    let viz_height = if show_viz {
        if inner.height >= 24 { 5 } else { 3 }
    } else {
        0
    };
    let info_height = 3;
    let controls_height = 3;

    if show_cover && app.cover_mode != CoverMode::Hidden && inner.height >= 14 {
        let cover_avail_h = inner
            .height
            .saturating_sub(header_h + viz_height + info_height + controls_height + 1);
        let ideal_cover_h = (inner.width / 2).clamp(6, 18);
        let cover_h = cover_avail_h.min(ideal_cover_h);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_h),
                Constraint::Length(cover_h),
                Constraint::Length(1),
                Constraint::Length(info_height),
                Constraint::Length(viz_height),
                Constraint::Min(controls_height),
            ])
            .split(inner);

        frame.render_widget(
            Paragraph::new(Span::styled(
                "♪ koto",
                Style::default()
                    .fg(app.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            chunks[0],
        );

        let cover_lines = app.cover_cache.render_borrowed(
            chunks[1].width,
            chunks[1].height,
            app.cover_mode,
            &app.theme,
            app.cell_aspect,
        );
        frame.render_widget(
            Paragraph::new(cover_lines).style(Style::default().bg(Color::Reset)),
            chunks[1],
        );

        draw_track_info(frame, app, chunks[3]);
        let bands = if show_viz {
            draw_visualizer(frame, app, chunks[4])
        } else {
            16
        };
        draw_controls(frame, app, chunks[5]);
        bands
    } else {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_h),
                Constraint::Length(info_height),
                Constraint::Length(viz_height),
                Constraint::Min(controls_height),
            ])
            .split(inner);

        frame.render_widget(
            Paragraph::new(Span::styled(
                "♪ koto",
                Style::default()
                    .fg(app.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            chunks[0],
        );

        draw_track_info(frame, app, chunks[1]);
        let bands = if show_viz {
            draw_visualizer(frame, app, chunks[2])
        } else {
            16
        };
        draw_controls(frame, app, chunks[3]);
        bands
    }
}

fn draw_now_playing_compact(frame: &mut Frame, app: &mut App, area: Rect) -> usize {
    let container = Block::default()
        .padding(Padding::new(1, 1, 0, 0))
        .style(Style::default().bg(Color::Reset).fg(Color::Reset));
    let inner = container.inner(area);
    frame.render_widget(container, area);

    if inner.width < 12 || inner.height < 3 {
        return 16;
    }

    let show_cover =
        app.cover_mode != CoverMode::Hidden && inner.width >= 48 && inner.height >= 6;
    let right_area = if show_cover {
        let cover_w = (inner.height * 2).clamp(12, 20);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(cover_w),
                Constraint::Length(2),
                Constraint::Min(20),
            ])
            .split(inner);

        let cover_lines = app.cover_cache.render_borrowed(
            cols[0].width,
            cols[0].height,
            app.cover_mode,
            &app.theme,
            app.cell_aspect,
        );
        frame.render_widget(
            Paragraph::new(cover_lines).style(Style::default().bg(Color::Reset)),
            cols[0],
        );
        cols[2]
    } else {
        inner
    };

    let show_viz = app.visualizer_style != VisualizerStyle::Off && right_area.height >= 7;
    let viz_h = if show_viz {
        right_area.height.saturating_sub(6).clamp(2, 4)
    } else {
        0
    };

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(viz_h),
            Constraint::Min(3),
        ])
        .split(right_area);

    draw_track_info(frame, app, rows[0]);
    let bands = if show_viz {
        draw_visualizer(frame, app, rows[1])
    } else {
        16
    };
    draw_controls(frame, app, rows[2]);
    bands
}

fn draw_track_info(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let lines = if let Some(track) = app.current_track_ref() {
        let status_icon = if app.is_paused() {
            Span::styled("⏸ ", Style::default().fg(theme.secondary))
        } else if app.is_playing() {
            Span::styled("▶ ", Style::default().fg(theme.playing))
        } else {
            Span::styled("■ ", Style::default().fg(theme.muted))
        };

        vec![
            Line::from(vec![
                status_icon,
                Span::styled(
                    truncate_width(&track.title, area.width.saturating_sub(2) as usize),
                    Style::default().fg(Color::Reset).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                truncate_width(track.display_artist(), area.width as usize),
                Style::default().fg(theme.accent),
            )),
            Line::from(Span::styled(
                truncate_width(track.display_album(), area.width as usize),
                Style::default().fg(theme.muted),
            )),
        ]
    } else {
        vec![
            Line::from(Span::styled(
                "Nothing playing",
                Style::default().fg(theme.muted).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Enter — play track",
                Style::default().fg(theme.muted),
            )),
            Line::from(Span::styled(
                format!("{} — quick search", app.config.keys.primary(Action::Search)),
                Style::default().fg(theme.muted),
            )),
        ]
    };

    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Left), area);
}

fn draw_visualizer(frame: &mut Frame, app: &App, area: Rect) -> usize {
    let band_count = (area.width as usize / 2).clamp(8, 32);
    if area.width < 4 || area.height == 0 {
        return band_count;
    }

    let bars = &app.bars;
    let theme = &app.theme;
    let total_w = area.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);

    match app.visualizer_style {
        VisualizerStyle::Bars => {
            let h = area.height as usize;
            for row in 0..h {
                let row_from_bottom = h - 1 - row;
                let mut spans = Vec::with_capacity(band_count * 2);
                let used_w = band_count * 2 - 1;
                let left_pad = total_w.saturating_sub(used_w) / 2;
                if left_pad > 0 {
                    spans.push(Span::raw(" ".repeat(left_pad)));
                }

                for b in 0..band_count {
                    let level = bars.get(b).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    let scaled = level * h as f32;
                    let cell_fill = (scaled - row_from_bottom as f32).clamp(0.0, 1.0);

                    let ch = if cell_fill <= 0.02 {
                        if row_from_bottom == 0 { '▁' } else { ' ' }
                    } else {
                        let idx = ((cell_fill * (BAR_CHARS.len() - 1) as f32).round() as usize)
                            .min(BAR_CHARS.len() - 1);
                        BAR_CHARS[idx]
                    };

                    let color = bar_color(row_from_bottom, h, cell_fill > 0.02, theme);
                    spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
                    if b + 1 < band_count {
                        spans.push(Span::raw(" "));
                    }
                }
                lines.push(Line::from(spans));
            }
        }
        VisualizerStyle::Mirror => {
            let h = area.height as usize;
            let mid = h as f32 / 2.0;
            for row in 0..h {
                let dist = ((row as f32 + 0.5) - mid).abs() / mid.max(0.5);
                let mut spans = Vec::with_capacity(band_count * 2);
                let used_w = band_count * 2 - 1;
                let left_pad = total_w.saturating_sub(used_w) / 2;
                if left_pad > 0 {
                    spans.push(Span::raw(" ".repeat(left_pad)));
                }

                for b in 0..band_count {
                    let level = bars.get(b).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                    let active = level >= dist;
                    let ch = if active {
                        if dist < 0.35 { '█' } else { '▓' }
                    } else if (row as f32 + 0.5 - mid).abs() < 0.6 {
                        '─'
                    } else {
                        ' '
                    };
                    let color = if active {
                        if dist > 0.72 {
                            theme.viz_high
                        } else if dist > 0.4 {
                            theme.viz_mid
                        } else {
                            theme.viz_low
                        }
                    } else {
                        theme.muted
                    };
                    spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
                    if b + 1 < band_count {
                        spans.push(Span::raw(" "));
                    }
                }
                lines.push(Line::from(spans));
            }
        }
        VisualizerStyle::Off => {}
    }

    frame.render_widget(Paragraph::new(lines), area);
    band_count
}

fn bar_color(row_from_bottom: usize, total_rows: usize, active: bool, theme: &Theme) -> Color {
    if !active {
        return theme.muted;
    }
    let ratio = (row_from_bottom + 1) as f32 / total_rows.max(1) as f32;
    if ratio > 0.78 {
        theme.viz_high
    } else if ratio > 0.45 {
        theme.viz_mid
    } else {
        theme.viz_low
    }
}

fn draw_controls(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let pos = app.position();
    let dur = app.duration();

    let pos_str = format_duration(pos);
    let dur_str = dur.map(format_duration).unwrap_or_else(|| "--:--".into());
    let time_label = format!("{pos_str} / {dur_str}");

    let bar_w = area.width.saturating_sub(1) as usize;
    let ratio = match dur {
        Some(d) if !d.is_zero() => (pos.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0),
        _ => 0.0,
    };

    let progress_line = if bar_w >= 6 {
        let filled = ((bar_w as f32 * ratio).round() as usize).min(bar_w);
        let remaining = bar_w.saturating_sub(filled + usize::from(filled < bar_w));
        let mut spans = vec![Span::styled(
            "━".repeat(filled),
            Style::default().fg(theme.accent),
        )];
        if filled < bar_w {
            spans.push(Span::styled(
                "●",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                "─".repeat(remaining),
                Style::default().fg(theme.muted),
            ));
        }
        Line::from(spans)
    } else {
        Line::raw("")
    };

    let shuffle_style = if app.shuffle {
        Style::default().fg(theme.playing).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.muted)
    };
    let repeat_style = if app.repeat != RepeatMode::Off {
        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.muted)
    };
    let repeat_icon = match app.repeat {
        RepeatMode::Off => "↻ Off",
        RepeatMode::All => "↻ Playlist",
        RepeatMode::One => "↻ One",
    };

    let status_line = Line::from(vec![
        Span::styled(
            format!("Vol {}% ", app.volume_percent()),
            Style::default().fg(theme.secondary),
        ),
        Span::styled("│ ", Style::default().fg(theme.muted)),
        Span::styled("⇄ Shuffle ", shuffle_style),
        Span::styled("│ ", Style::default().fg(theme.muted)),
        Span::styled(repeat_icon, repeat_style),
    ]);

    let controls_hint = format!(
        "  ⏮ {}  ⏯ {}  ⏭ {}",
        app.config.keys.primary(Action::Prev),
        app.config.keys.primary(Action::PlayPause),
        app.config.keys.primary(Action::Next),
    );
    let time_line = Line::from(vec![
        Span::styled(time_label, Style::default().fg(theme.secondary)),
        Span::styled(controls_hint, Style::default().fg(theme.muted)),
    ]);

    let lines = vec![progress_line, time_line, status_line];
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_main_panel(frame: &mut Frame, app: &mut App, area: Rect) {
    let container = Block::default()
        .padding(Padding::new(1, 1, 0, 0))
        .style(Style::default().bg(Color::Reset).fg(Color::Reset));

    let inner = container.inner(area);
    frame.render_widget(container, area);

    if inner.width < 10 || inner.height < 4 {
        return;
    }

    let show_search_bar = app.search_active || !app.search_query.is_empty();
    let chunks = if show_search_bar {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(3),
            ])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(3),
            ])
            .split(inner)
    };

    draw_tabs(frame, app, chunks[0]);
    draw_horizontal_divider(frame, chunks[1], app.theme.muted);

    let content_area = if show_search_bar {
        draw_search_bar(frame, app, chunks[2]);
        chunks[3]
    } else {
        chunks[2]
    };

    if app.search_active {
        draw_search_results(frame, app, content_area);
        return;
    }

    match app.active_tab {
        MainTab::Library => draw_library(frame, app, content_area),
        MainTab::Queue => draw_queue(frame, app, content_area),
        MainTab::Playlists => draw_playlists(frame, app, content_area),
    }
}

fn draw_tabs(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let tab_style = |active: bool| {
        if active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        }
    };

    let line = Line::from(vec![
        Span::styled(
            format!("[1] Library ({}) ", app.tracks.len()),
            tab_style(!app.search_active && app.active_tab == MainTab::Library),
        ),
        Span::styled("│", Style::default().fg(theme.muted)),
        Span::styled(
            format!(" [2] Queue ({}) ", app.up_next.len()),
            tab_style(!app.search_active && app.active_tab == MainTab::Queue),
        ),
        Span::styled("│", Style::default().fg(theme.muted)),
        Span::styled(
            format!(" [3] Playlists ({}) ", app.playlists.len()),
            tab_style(!app.search_active && app.active_tab == MainTab::Playlists),
        ),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}

fn draw_search_bar(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let cursor = if app.search_active { "█" } else { "" };
    let line1 = Line::from(vec![
        Span::styled(
            "🔍 ",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{}{}", app.search_query, cursor),
            Style::default().fg(Color::Reset).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  ({} found)", app.filtered_indices.len()),
            Style::default().fg(theme.muted),
        ),
    ]);

    let hint = if app.search_active {
        "Enter: play now │ Ctrl+a: queue │ Ctrl+i: play next │ Esc: close"
    } else {
        "Filter active │ /: edit search │ Esc: clear"
    };
    let line2 = Line::from(Span::styled(hint, Style::default().fg(theme.muted)));

    frame.render_widget(Paragraph::new(vec![line1, line2]), area);
}

/// Computes the visible `[start..end)` range and updates `state.offset_mut()` so we only build
/// `ListItem`s for the rows actually visible on screen (O(height) instead of O(N)).
fn visible_slice(total: usize, state: &mut ListState, height: usize) -> Range<usize> {
    if total == 0 || height == 0 {
        *state.offset_mut() = 0;
        return 0..0;
    }

    let selected = state.selected().map(|s| s.min(total - 1));
    let mut offset = state.offset().min(total.saturating_sub(1));

    if let Some(sel) = selected {
        if sel < offset {
            offset = sel;
        } else if sel >= offset + height {
            offset = sel + 1 - height;
        }
    }
    let max_offset = total.saturating_sub(height);
    offset = offset.min(max_offset);
    *state.offset_mut() = offset;

    let end = (offset + height).min(total);
    offset..end
}

fn render_viewport_list(
    frame: &mut Frame,
    area: Rect,
    state: &mut ListState,
    total: usize,
    highlight_fg: Color,
    build_item: impl Fn(usize) -> ListItem<'static>,
) {
    let range = visible_slice(total, state, area.height as usize);
    let items: Vec<ListItem> = range.clone().map(build_item).collect();

    let mut local_state = ListState::default();
    if let Some(sel) = state.selected()
        && sel >= range.start
        && sel < range.end
    {
        local_state.select(Some(sel - range.start));
    }

    let list = List::new(items)
        .highlight_style(
            Style::default()
                .fg(highlight_fg)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
        .highlight_symbol("▸ ");

    frame.render_stateful_widget(list, area, &mut local_state);
}

fn draw_library(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.tracks.is_empty() {
        let msg = vec![
            Line::raw(""),
            Line::from(Span::styled(
                format!("No audio files found in \"{}\".", app.root_label),
                Style::default().fg(app.theme.accent),
            )),
            Line::from(Span::styled(
                "Run: koto /path/to/music",
                Style::default().fg(app.theme.muted),
            )),
        ];
        frame.render_widget(Paragraph::new(msg).alignment(Alignment::Center), area);
        return;
    }

    if app.filtered_indices.is_empty() {
        let msg = Paragraph::new(Line::from(Span::styled(
            "No tracks match your search",
            Style::default().fg(app.theme.muted),
        )))
        .alignment(Alignment::Center);
        frame.render_widget(msg, area);
        return;
    }

    let list_w = area.width.saturating_sub(2);
    let total = app.filtered_indices.len();
    let current = app.current_track;
    let theme = app.theme.clone();
    let tracks = &app.tracks;
    let filtered = &app.filtered_indices;

    render_viewport_list(
        frame,
        area,
        &mut app.library_state,
        total,
        theme.accent,
        |idx| {
            let id = filtered[idx];
            format_track_item(&tracks[id], current == Some(id), list_w, &theme)
        },
    );
}

fn draw_search_results(frame: &mut Frame, app: &mut App, area: Rect) {
    if app.filtered_indices.is_empty() {
        let msg = Paragraph::new(Line::from(Span::styled(
            "No matches",
            Style::default().fg(app.theme.muted),
        )))
        .alignment(Alignment::Center);
        frame.render_widget(msg, area);
        return;
    }

    let list_w = area.width.saturating_sub(2);
    let total = app.filtered_indices.len();
    let current = app.current_track;
    let theme = app.theme.clone();
    let tracks = &app.tracks;
    let filtered = &app.filtered_indices;

    render_viewport_list(
        frame,
        area,
        &mut app.search_state,
        total,
        theme.accent,
        |idx| {
            let id = filtered[idx];
            format_track_item(&tracks[id], current == Some(id), list_w, &theme)
        },
    );
}

fn draw_queue(frame: &mut Frame, app: &mut App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(3)])
        .split(area);

    let header_line = if let Some(track) = app.current_track_ref() {
        Line::from(vec![
            Span::styled(
                "▶ Now: ",
                Style::default()
                    .fg(app.theme.playing)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                truncate_width(
                    &format!("{} — {}", track.title, track.display_artist()),
                    chunks[0].width.saturating_sub(8) as usize,
                ),
                Style::default().fg(Color::Reset),
            ),
        ])
    } else {
        Line::from(Span::styled(
            "▶ Nothing playing",
            Style::default().fg(app.theme.muted),
        ))
    };

    let sub_hint = Line::from(Span::styled(
        "Enter: play │ d: remove │ J/K: move │ c: clear │ S: save as playlist",
        Style::default().fg(app.theme.muted),
    ));
    frame.render_widget(Paragraph::new(vec![header_line, sub_hint]), chunks[0]);

    if app.up_next.is_empty() {
        let empty_msg = vec![
            Line::raw(""),
            Line::from(Span::styled(
                "Queue is empty",
                Style::default()
                    .fg(app.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(
                    "Press [{}] on any track to queue it, or [{}] to play it next.",
                    app.config.keys.primary(Action::QueueAdd),
                    app.config.keys.primary(Action::QueueNext),
                ),
                Style::default().fg(app.theme.muted),
            )),
        ];
        frame.render_widget(
            Paragraph::new(empty_msg)
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
            chunks[1],
        );
        return;
    }

    let list_w = chunks[1].width.saturating_sub(2);
    let total = app.up_next.len();
    let accent = app.theme.accent;
    let muted = app.theme.muted;
    let tracks = &app.tracks;
    let up_next = &app.up_next;

    render_viewport_list(
        frame,
        chunks[1],
        &mut app.queue_state,
        total,
        accent,
        |idx| {
            let id = up_next[idx];
            if let Some(track) = tracks.get(id) {
                let dur = track
                    .duration
                    .map(format_duration)
                    .unwrap_or_else(|| "--:--".into());
                let max_text = (list_w as usize).saturating_sub(dur.len() + 3);
                let raw_label = format!("{}. {} — {}", idx + 1, track.title, track.display_artist());
                let clipped = truncate_width(&raw_label, max_text);
                let pad = max_text.saturating_sub(clipped.width());
                ListItem::new(Line::from(vec![
                    Span::raw(" "),
                    Span::raw(clipped),
                    Span::raw(" ".repeat(pad + 1)),
                    Span::styled(dur, Style::default().fg(muted)),
                ]))
            } else {
                ListItem::new("")
            }
        },
    );
}

fn draw_playlists(frame: &mut Frame, app: &mut App, area: Rect) {
    let panes = if area.width >= 60 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(35),
                Constraint::Length(1),
                Constraint::Min(20),
            ])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage(38),
                Constraint::Length(1),
                Constraint::Min(4),
            ])
            .split(area)
    };

    if area.width >= 60 {
        draw_vertical_divider(frame, panes[1], app.theme.muted);
    } else {
        draw_horizontal_divider(frame, panes[1], app.theme.muted);
    }

    let left_accent = if app.playlist_focus == PlaylistFocus::List {
        app.theme.accent
    } else {
        app.theme.muted
    };
    let right_accent = if app.playlist_focus == PlaylistFocus::Tracks {
        app.theme.accent
    } else {
        app.theme.muted
    };

    let left_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(2)])
        .split(panes[0]);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "Playlists [P play │ N new │ D del]",
            Style::default().fg(left_accent).add_modifier(Modifier::BOLD),
        )),
        left_chunks[0],
    );

    if app.playlists.is_empty() {
        frame.render_widget(
            Paragraph::new("No playlists.\nPress [N] to create one.")
                .style(Style::default().fg(app.theme.muted))
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
            left_chunks[1],
        );
    } else {
        let total = app.playlists.len();
        let muted = app.theme.muted;
        let accent = app.theme.accent;
        let playlists = &app.playlists;

        render_viewport_list(
            frame,
            left_chunks[1],
            &mut app.playlist_list_state,
            total,
            accent,
            |idx| {
                let pl = &playlists[idx];
                let tag = if pl.editable { "" } else { " (r/o)" };
                ListItem::new(Line::from(vec![
                    Span::raw(format!("{} ", pl.name)),
                    Span::styled(
                        format!("({}){}", pl.track_ids.len(), tag),
                        Style::default().fg(muted),
                    ),
                ]))
            },
        );
    }

    let right_container = Block::default().padding(Padding::new(1, 0, 0, 0));
    let right_inner = right_container.inner(panes[2]);
    frame.render_widget(right_container, panes[2]);

    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(2)])
        .split(right_inner);

    let right_title = match app.selected_playlist() {
        Some(pl) => format!("{} [Enter play │ a queue │ d remove]", pl.name),
        None => "Playlist tracks".to_string(),
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_width(&right_title, right_chunks[0].width as usize),
            Style::default().fg(right_accent).add_modifier(Modifier::BOLD),
        )),
        right_chunks[0],
    );

    if let Some(pl) = app.selected_playlist().cloned() {
        if pl.track_ids.is_empty() {
            frame.render_widget(
                Paragraph::new("Playlist is empty.\nPress [p] on any track in Library to add it here.")
                    .style(Style::default().fg(app.theme.muted))
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true }),
                right_chunks[1],
            );
        } else {
            let list_w = right_chunks[1].width.saturating_sub(2);
            let total = pl.track_ids.len();
            let current = app.current_track;
            let theme = app.theme.clone();
            let tracks = &app.tracks;

            render_viewport_list(
                frame,
                right_chunks[1],
                &mut app.playlist_tracks_state,
                total,
                theme.accent,
                |idx| {
                    let id = pl.track_ids[idx];
                    tracks
                        .get(id)
                        .map(|t| format_track_item(t, current == Some(id), list_w, &theme))
                        .unwrap_or_else(|| ListItem::new(""))
                },
            );
        }
    }
}

fn format_track_item(
    track: &crate::library::Track,
    is_current: bool,
    width: u16,
    theme: &Theme,
) -> ListItem<'static> {
    let dur = track
        .duration
        .map(format_duration)
        .unwrap_or_else(|| "--:--".into());

    let prefix = if is_current { "♪ " } else { "  " };
    let usable_w = (width as usize).saturating_sub(dur.width() + 2);
    let artist = track.display_artist();
    let full_label = format!("{prefix}{} — {artist}", track.title);
    let clipped = truncate_width(&full_label, usable_w);
    let clipped_w = clipped.width();
    let pad = usable_w.saturating_sub(clipped_w);

    let title_style = if is_current {
        Style::default()
            .fg(theme.playing)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Reset)
    };

    ListItem::new(Line::from(vec![
        Span::styled(clipped, title_style),
        Span::raw(" ".repeat(pad + 1)),
        Span::styled(dur, Style::default().fg(theme.muted)),
    ]))
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    if let Some((msg, is_error)) = app.active_toast() {
        let color = if is_error {
            app.theme.error
        } else {
            app.theme.playing
        };
        let line = Line::from(Span::styled(
            format!(" ● {msg}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        frame.render_widget(Paragraph::new(line), area);
        return;
    }

    if app.is_scanning() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_width(" ⟳ Scanning library…", area.width as usize),
                Style::default()
                    .fg(app.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            area,
        );
        return;
    }

    let k = &app.config.keys;
    let hints = format!(
        " {} pause │ {}/{} prev/next │ {} queue │ {} search │ {} theme ({}) │ {} help │ {} quit",
        k.primary(Action::PlayPause),
        k.primary(Action::Prev),
        k.primary(Action::Next),
        k.primary(Action::QueueAdd),
        k.primary(Action::Search),
        k.primary(Action::CycleTheme),
        app.theme.name,
        k.primary(Action::Help),
        k.primary(Action::Quit),
    );
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_width(&hints, area.width as usize),
            Style::default().fg(app.theme.muted),
        )),
        area,
    );
}

fn draw_modal(frame: &mut Frame, app: &App, modal: &Modal, area: Rect) {
    let theme = &app.theme;
    match modal {
        Modal::Help => {
            let popup = centered_rect(66, 25, area);
            frame.render_widget(Clear, popup);
            let block = Block::default()
                .title(Span::styled(
                    " Keybindings (~/.config/koto/config.toml) ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.accent))
                .style(Style::default().bg(Color::Reset).fg(Color::Reset));
            let inner = block.inner(popup);
            frame.render_widget(block, popup);

            let k = &app.config.keys;
            let help_rows = [
                (k.display(Action::PlayPause), "Play / Pause"),
                ("Enter".to_string(), "Play selected track / open playlist"),
                ("↑/↓, j/k".to_string(), "Navigate list"),
                (k.display(Action::Search), "Search (Enter: play now, Ctrl+a: queue)"),
                (
                    format!("{} / {}", k.primary(Action::QueueAdd), k.primary(Action::QueueNext)),
                    "Add to queue / Play next",
                ),
                (k.display(Action::Next), "Next track (skip)"),
                (k.display(Action::Prev), "Previous track"),
                (
                    format!("{} / {}", k.primary(Action::SeekBackward), k.primary(Action::SeekForward)),
                    "Seek backward / forward",
                ),
                (
                    format!("{} / {}", k.primary(Action::VolumeUp), k.primary(Action::VolumeDown)),
                    "Volume up / down",
                ),
                (
                    format!("{} / {}", k.primary(Action::Shuffle), k.primary(Action::Repeat)),
                    "Shuffle / Repeat (Off → Playlist → One)",
                ),
                (
                    format!(
                        "{} / {} / {}",
                        k.primary(Action::Visualizer),
                        k.primary(Action::CoverMode),
                        k.primary(Action::CycleTheme)
                    ),
                    "Visualizer / Cover mode / Theme",
                ),
                (
                    format!(
                        "{}/{}/{}",
                        k.primary(Action::TabLibrary),
                        k.primary(Action::TabQueue),
                        k.primary(Action::TabPlaylists)
                    ),
                    "Library / Queue / Playlists",
                ),
                (
                    format!("{} / {}", k.primary(Action::AddToPlaylist), k.primary(Action::PlayPlaylist)),
                    "Add to playlist / Play whole playlist",
                ),
                (
                    format!("{} / {}", k.primary(Action::NewPlaylist), k.primary(Action::DeletePlaylist)),
                    "New / Delete playlist",
                ),
                (
                    k.primary(Action::DeleteTrack).to_string(),
                    "Delete track file, with confirmation",
                ),
                (
                    format!(
                        "{} / {} / {}",
                        k.primary(Action::SaveQueue),
                        k.primary(Action::ClearQueue),
                        k.primary(Action::RemoveItem)
                    ),
                    "Save queue / Clear / Remove item",
                ),
                (
                    format!("{} / {}", k.primary(Action::MoveDown), k.primary(Action::MoveUp)),
                    "Move track down / up in queue",
                ),
                (k.primary(Action::Rescan).to_string(), "Rescan library"),
                (
                    format!("{} / {}", k.primary(Action::Help), k.primary(Action::Quit)),
                    "Close help / Quit",
                ),
            ];

            let lines: Vec<Line> = help_rows
                .iter()
                .map(|(key_str, desc)| {
                    Line::from(vec![
                        Span::styled(
                            format!(" {:<18} ", truncate_width(key_str, 18)),
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(*desc),
                    ])
                })
                .collect();

            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
        }
        Modal::AddToPlaylist { track_id, selected } => {
            let track_title = app
                .tracks
                .get(*track_id)
                .map(|t| t.title.as_str())
                .unwrap_or("Track");
            let popup = centered_rect(50, 14, area);
            frame.render_widget(Clear, popup);
            let block = Block::default()
                .title(Span::styled(
                    format!(" Add \"{}\" to playlist ", truncate_width(track_title, 22)),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.accent))
                .style(Style::default().bg(Color::Reset).fg(Color::Reset));
            let inner = block.inner(popup);
            frame.render_widget(block, popup);

            let mut options: Vec<String> = app
                .playlists
                .iter()
                .filter(|p| p.editable)
                .map(|p| format!("{} ({})", p.name, p.track_ids.len()))
                .collect();
            options.push("+ New playlist...".to_string());

            let lines: Vec<Line> = options
                .iter()
                .enumerate()
                .map(|(idx, label)| {
                    let style = if idx == *selected {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        Style::default().fg(Color::Reset)
                    };
                    let prefix = if idx == *selected { "▸ " } else { "  " };
                    Line::from(Span::styled(format!("{prefix}{label}"), style))
                })
                .collect();

            frame.render_widget(Paragraph::new(lines), inner);
        }
        Modal::ConfirmDeleteTrack { track_id } => {
            let (title, path) = app
                .tracks
                .get(*track_id)
                .map(|t| {
                    (
                        t.title.as_str(),
                        t.path.display().to_string(),
                    )
                })
                .unwrap_or(("Track", String::new()));
            let popup = centered_rect(56, 8, area);
            frame.render_widget(Clear, popup);
            let block = Block::default()
                .title(Span::styled(
                    " Delete track file ",
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.error))
                .style(Style::default().bg(Color::Reset).fg(Color::Reset));
            let inner = block.inner(popup);
            frame.render_widget(block, popup);

            let lines = vec![
                Line::from(Span::styled(
                    format!("Delete \"{}\"?", truncate_width(title, 44)),
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    truncate_width(&path, 52),
                    Style::default().fg(theme.muted),
                )),
                Line::from(Span::styled(
                    "This permanently deletes the file from disk.",
                    Style::default().fg(theme.muted),
                )),
                Line::from(Span::styled(
                    "Enter — delete │ Esc — cancel",
                    Style::default().fg(theme.accent),
                )),
            ];
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Modal::InputPrompt { purpose, buffer } => {
            let title = match purpose {
                PromptPurpose::NewPlaylist { .. } => " New playlist ",
                PromptPurpose::SaveQueueAsPlaylist => " Save queue as playlist ",
            };
            let popup = centered_rect(48, 6, area);
            frame.render_widget(Clear, popup);
            let block = Block::default()
                .title(Span::styled(
                    title,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.accent))
                .style(Style::default().bg(Color::Reset).fg(Color::Reset));
            let inner = block.inner(popup);
            frame.render_widget(block, popup);

            let lines = vec![
                Line::from(Span::styled("Name:", Style::default().fg(theme.muted))),
                Line::from(Span::styled(
                    format!("{buffer}█"),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "Enter — save │ Esc — cancel",
                    Style::default().fg(theme.muted),
                )),
            ];
            frame.render_widget(Paragraph::new(lines), inner);
        }
    }
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(10);
    let h = height.min(area.height.saturating_sub(2)).max(4);
    Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    }
}

pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins:02}:{rem:02}")
}

/// Truncates `s` to fit strictly within `max_cols` terminal display columns
/// and strips control characters (like `\n`/`\t`) that could break single-line layout.
pub(crate) fn truncate_width(s: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }

    let sanitized: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();

    if sanitized.width() <= max_cols {
        return sanitized;
    }

    if max_cols == 1 {
        return "…".to_string();
    }

    let limit = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in sanitized.chars() {
        let cw = ch.width().unwrap_or(0);
        if used + cw > limit {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::library::{LibraryData, Playlist, Track};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;

    fn sample_app() -> App {
        let tracks = (0..5)
            .map(|i| Track {
                id: i,
                path: PathBuf::from(format!("/music/track_{i}.flac")),
                title: format!("Cozy Track {i}"),
                artist: format!("LoFi Artist {i}"),
                album: "Late Night".to_string(),
                track_number: Some(i as u32 + 1),
                duration: Some(Duration::from_secs(195)),
                search_haystack: format!("cozy track {i} lofi artist {i} late night"),
                title_lower: format!("cozy track {i}"),
            })
            .collect();

        let playlists = vec![Playlist {
            name: "Night Vibes".into(),
            file_path: PathBuf::from("/tmp/night_vibes.m3u8"),
            track_ids: vec![0, 2, 4],
            editable: true,
        }];

        let mut app = App::new(
            LibraryData {
                tracks,
                playlists,
                root_label: "/music".into(),
            },
            None,
            Config::default(),
            Vec::new(),
        );
        app.current_track = Some(0);
        app.up_next.push_back(1);
        app.up_next.push_back(2);
        app.bars = vec![0.2, 0.5, 0.8, 0.4, 0.7, 0.9, 0.3, 0.1];
        app
    }

    #[test]
    fn renders_all_tabs_and_sizes_without_panicking() {
        let mut app = sample_app();

        for (w, h) in [(120, 36), (76, 24), (60, 18), (24, 10)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();

            for tab in [MainTab::Library, MainTab::Queue, MainTab::Playlists] {
                app.active_tab = tab;
                terminal
                    .draw(|f| {
                        draw(f, &mut app);
                    })
                    .unwrap();
            }

            app.visualizer_style = VisualizerStyle::Mirror;
            app.search_active = true;
            app.search_query = "Cozy".into();
            terminal
                .draw(|f| {
                    draw(f, &mut app);
                })
                .unwrap();
            app.search_active = false;
            app.search_query.clear();

            app.modal = Some(Modal::Help);
            terminal
                .draw(|f| {
                    draw(f, &mut app);
                })
                .unwrap();
            app.modal = Some(Modal::ConfirmDeleteTrack { track_id: 1 });
            terminal
                .draw(|f| {
                    draw(f, &mut app);
                })
                .unwrap();
            app.modal = None;
        }
    }

    #[test]
    fn truncate_width_respects_cjk_and_emoji_columns() {
        let s = "どう考えても私は悪くない 💜";
        let truncated = truncate_width(s, 10);
        assert!(truncated.width() <= 10);
        assert!(truncated.ends_with('…'));
    }
}
