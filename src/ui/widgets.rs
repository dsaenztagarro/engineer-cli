use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::api::BookStatus;
use crate::ui::marks::{TimerState, PIP_DONE, PIP_NOW};
use crate::ui::theme::Palette;
use cli_ui::{Styles, Theme};

pub fn status_pill(status: BookStatus, palette: &Palette) -> Span<'static> {
    let (label, fg) = match status {
        BookStatus::Reading => (" reading ", palette.accent()),
        BookStatus::Completed => (" done ", palette.notice_success()),
        BookStatus::Unread => (" unread ", palette.text_secondary()),
        BookStatus::OnHold => (" hold ", palette.notice_warning()),
        BookStatus::Abandoned => (" stop ", palette.error()),
    };
    Span::styled(label, Style::default().fg(palette.text_inverse()).bg(fg))
}

pub fn activity_status_pill(status: Option<&str>, palette: &Palette) -> Span<'static> {
    let s = status.unwrap_or("").trim().to_ascii_lowercase();
    let (label, fg): (String, Color) = if s.is_empty() {
        (" logged ".into(), palette.text_secondary())
    } else if s.contains("complet") || s == "done" {
        (" done ".into(), palette.notice_success())
    } else if s.contains("progress") || s.contains("started") || s.contains("active") {
        (" active ".into(), palette.accent())
    } else if s.contains("plan") || s.contains("pending") || s.contains("todo") {
        (" planned ".into(), palette.text_secondary())
    } else if s.contains("abandon") || s.contains("cancel") || s.contains("drop") {
        (" stopped ".into(), palette.error())
    } else {
        (
            format!(" {} ", s.replace('_', " ")),
            palette.text_secondary(),
        )
    };
    Span::styled(label, Style::default().fg(palette.text_inverse()).bg(fg))
}

pub fn progress_bar(pct: f32, width: usize, palette: &Palette) -> Line<'static> {
    let pct = pct.clamp(0.0, 100.0);
    let filled = (pct / 100.0) * width as f32;
    let full = filled.floor() as usize;
    let frac = filled - full as f32;
    let partial = match (frac * 8.0) as usize {
        0 => "",
        1 => "▏",
        2 => "▎",
        3 => "▍",
        4 => "▌",
        5 => "▋",
        6 => "▊",
        _ => "▉",
    };
    let empty = width.saturating_sub(full + if partial.is_empty() { 0 } else { 1 });
    let bar = format!("{}{}{}", "█".repeat(full), partial, "·".repeat(empty));
    Line::from(vec![
        Span::styled(bar, Style::default().fg(palette.accent())),
        Span::raw(format!("  {pct:>3.0}%")),
    ])
}

pub fn pace_bar(
    fraction: f64,
    now_fraction: f64,
    width: usize,
    color: Color,
    show_tick: bool,
    palette: &Palette,
) -> Vec<Span<'static>> {
    let filled = (fraction.clamp(0.0, 1.0) * width as f64).round() as usize;
    let now_col = if show_tick && width > 0 {
        Some((now_fraction.clamp(0.0, 1.0) * width as f64).floor() as usize)
            .map(|c| c.min(width - 1))
    } else {
        None
    };
    let fill_style = Style::default().fg(color);
    let empty_style = Style::default().fg(palette.rule());
    let tick_style = palette.muted();

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buf = String::new();
    let mut buf_style = empty_style;
    for i in 0..width {
        let (ch, style) = if now_col == Some(i) {
            ("╎", tick_style)
        } else if i < filled {
            ("█", fill_style)
        } else {
            ("·", empty_style)
        };
        if style != buf_style && !buf.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut buf), buf_style));
        }
        buf_style = style;
        buf.push_str(ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, buf_style));
    }
    spans
}

pub fn fmt_elapsed(total_secs: i64) -> String {
    let total = total_secs.max(0);
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn timer_cell(
    t: &crate::api::Timer,
    elapsed_secs: i64,
    narrow: bool,
    offer: bool,
    palette: &Palette,
) -> Option<Vec<Span<'static>>> {
    if !t.running {
        return None;
    }
    let time = fmt_elapsed(elapsed_secs);
    let focus = t.mode.as_deref() == Some("focus");
    let on_break = focus && t.phase.as_deref() == Some("break");
    let bold = |c| Style::default().fg(c).add_modifier(Modifier::BOLD);
    let lead = |state: TimerState| {
        let mark = state.mark();
        Span::styled(
            format!("{} ", mark.text(palette)),
            bold(mark.colour(palette)),
        )
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    if t.idle == Some(true) {
        spans.push(lead(TimerState::Idle));
        spans.push(Span::styled(time, bold(palette.notice_warning())));
        if !narrow {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                " idle ",
                Style::default()
                    .fg(palette.text_inverse())
                    .bg(palette.notice_warning()),
            ));
        }
    } else if t.paused {
        spans.push(lead(TimerState::Paused));
        spans.push(Span::styled(time, bold(palette.text_secondary())));
        if !narrow {
            spans.push(Span::styled(" paused", palette.muted()));
        }
    } else if on_break {
        spans.push(lead(TimerState::Break));
        spans.push(Span::styled(
            format!("break {time}"),
            bold(palette.text_secondary()),
        ));
        if offer && !narrow {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                " work? ",
                Style::default()
                    .fg(palette.text_inverse())
                    .bg(palette.accent()),
            ));
        } else if !narrow {
            spans.push(Span::styled(" not counting", palette.muted()));
        }
    } else if t.over {
        spans.push(lead(TimerState::Over));
        spans.push(Span::styled(time, bold(palette.notice_warning())));
        if !narrow {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                " over ",
                Style::default()
                    .fg(palette.text_inverse())
                    .bg(palette.notice_warning()),
            ));
            if let Some(label) = t.label.as_deref() {
                spans.push(Span::styled(
                    format!(" {}", truncate_label(label, 24, palette)),
                    palette.muted(),
                ));
            }
        }
    } else if focus {
        spans.push(lead(TimerState::Work));
        spans.push(Span::styled(
            time,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        if offer && !narrow {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                " break? ",
                Style::default()
                    .fg(palette.text_inverse())
                    .bg(palette.accent()),
            ));
        }
        if !narrow {
            // No empty remainder dots: the round length is a settings knob the
            // API does not expose yet.
            let done = t.intervals_completed.unwrap_or(0) as usize;
            spans.push(Span::styled(
                format!(" {}", PIP_DONE.text(palette).repeat(done)),
                Style::default().fg(PIP_DONE.colour(palette)),
            ));
            spans.push(PIP_NOW.span(palette));
        }
    } else {
        spans.push(lead(TimerState::Running));
        spans.push(Span::styled(
            time,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        if !narrow {
            if t.bound {
                if let Some(label) = t.label.as_deref() {
                    spans.push(Span::styled(
                        format!(" {}", truncate_label(label, 24, palette)),
                        palette.muted(),
                    ));
                }
            } else {
                spans.push(Span::styled(
                    " untitled",
                    Style::default()
                        .fg(palette.text_secondary())
                        .add_modifier(Modifier::ITALIC),
                ));
            }
        }
    }
    Some(spans)
}

/// `label` cut to `max` cells, ending in the palette's ellipsis.
pub fn truncate_label(label: &str, max: usize, palette: &Palette) -> String {
    if label.chars().count() <= max {
        label.to_string()
    } else {
        let cut: String = label.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}{}", palette.ellipsis())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{coloured, piped};
    use crate::ui::tokens;

    #[test]
    fn fmt_elapsed_uses_mm_ss_under_an_hour() {
        assert_eq!(fmt_elapsed(0), "00:00");
        assert_eq!(fmt_elapsed(59), "00:59");
        assert_eq!(fmt_elapsed(60), "01:00");
        assert_eq!(fmt_elapsed(272), "04:32");
        assert_eq!(fmt_elapsed(3599), "59:59");
    }

    #[test]
    fn fmt_elapsed_widens_to_h_mm_ss_at_one_hour() {
        assert_eq!(fmt_elapsed(3600), "1:00:00");
        assert_eq!(fmt_elapsed(3661), "1:01:01");
        assert_eq!(fmt_elapsed(36_000), "10:00:00");
    }

    #[test]
    fn fmt_elapsed_floors_negatives_to_zero() {
        assert_eq!(fmt_elapsed(-5), "00:00");
    }

    fn cell_text(cell: Option<Vec<Span<'static>>>) -> String {
        cell.map(|spans| spans.iter().map(|s| s.content.to_string()).collect())
            .unwrap_or_default()
    }

    fn snap(json: serde_json::Value) -> crate::api::Timer {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn timer_cell_running_shows_green_dot_time_and_title() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({
                "running": true, "bound": true, "label": "Read DDIA ch.7"
            })),
            272,
            false,
            false,
            palette,
        )
        .expect("running renders a cell");
        assert_eq!(cell[0].style.fg, Some(palette.notice_success()));
        assert_eq!(
            cell_text(Some(cell)),
            format!(
                "{} 04:32 Read DDIA ch.7",
                TimerState::Running.mark().text(palette)
            )
        );
    }

    #[test]
    fn timer_cell_unbound_reads_untitled_in_italics() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({ "running": true, "bound": false })),
            849,
            false,
            false,
            palette,
        )
        .unwrap();
        let last = cell.last().unwrap();
        assert_eq!(last.content, " untitled");
        assert!(last.style.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn timer_cell_paused_freezes_the_clock_muted() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({ "running": true, "paused": true })),
            3661,
            false,
            false,
            palette,
        )
        .unwrap();
        assert_eq!(cell[0].style.fg, Some(palette.notice_warning()));
        assert_eq!(cell[1].style.fg, Some(palette.text_secondary()));
        assert_eq!(
            cell_text(Some(cell)),
            format!("{} 1:01:01 paused", TimerState::Paused.mark().text(palette))
        );
    }

    #[test]
    fn timer_cell_idle_wears_the_amber_pill() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({ "running": true, "idle": true })),
            9660,
            false,
            false,
            palette,
        )
        .unwrap();
        let text = cell_text(Some(cell.clone()));
        assert!(
            text.contains(TimerState::Idle.mark().text(palette)),
            "{text}"
        );
        assert!(text.contains(" idle "), "{text}");
        assert_eq!(
            cell.last().unwrap().style.bg,
            Some(palette.notice_warning())
        );
    }

    #[test]
    fn timer_cell_focus_work_counts_pomodoro_dots() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({
                "running": true, "mode": "focus", "phase": "work",
                "intervals_completed": 2
            })),
            1928,
            false,
            false,
            palette,
        )
        .unwrap();
        let text = cell_text(Some(cell));
        assert!(
            text.starts_with(&format!("{} ", TimerState::Work.mark().text(palette))),
            "{text}"
        );
        assert!(
            text.ends_with(&PIP_DONE.text(palette).repeat(3)),
            "two banked intervals and the one under way: {text}"
        );
    }

    #[test]
    fn timer_cell_offer_pills_flag_the_finished_phase() {
        let palette = &crate::ui::theme::tests::coloured();
        let work = timer_cell(
            &snap(serde_json::json!({
                "running": true, "mode": "focus", "phase": "work"
            })),
            3000,
            false,
            true,
            palette,
        )
        .unwrap();
        assert!(cell_text(Some(work)).contains(" break? "));

        let brk = timer_cell(
            &snap(serde_json::json!({
                "running": true, "mode": "focus", "phase": "break"
            })),
            600,
            false,
            true,
            palette,
        )
        .unwrap();
        assert!(cell_text(Some(brk)).contains(" work? "));
    }

    #[test]
    fn timer_cell_over_wears_the_amber_pill() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({
                "running": true, "bound": true, "label": "Raft",
                "over": true, "elapsed_seconds": 8320
            })),
            8320,
            false,
            false,
            palette,
        )
        .unwrap();
        let text = cell_text(Some(cell.clone()));
        assert!(text.contains(" over "), "{text}");
        assert_eq!(cell[0].style.fg, Some(palette.notice_warning()));
    }

    #[test]
    fn timer_cell_break_is_muted_and_not_counting() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({
                "running": true, "mode": "focus", "phase": "break"
            })),
            252,
            false,
            false,
            palette,
        )
        .unwrap();
        assert_eq!(
            cell_text(Some(cell)),
            format!(
                "{} break 04:12 not counting",
                TimerState::Break.mark().text(palette)
            )
        );
    }

    #[test]
    fn timer_cell_narrow_is_glyph_and_clock_only() {
        let palette = &crate::ui::theme::tests::coloured();
        let cell = timer_cell(
            &snap(serde_json::json!({
                "running": true, "bound": true, "label": "Read DDIA ch.7"
            })),
            3134,
            true,
            false,
            palette,
        )
        .unwrap();
        assert_eq!(
            cell_text(Some(cell)),
            format!("{} 52:14", TimerState::Running.mark().text(palette))
        );
    }

    #[test]
    fn timer_cell_absent_is_nothing() {
        let palette = &crate::ui::theme::tests::coloured();
        assert!(timer_cell(
            &snap(serde_json::json!({ "running": false })),
            0,
            false,
            false,
            palette,
        )
        .is_none());
    }

    #[test]
    fn long_labels_truncate_with_an_ellipsis() {
        assert_eq!(
            truncate_label("Implement Raft leader election end to end", 24, &piped()),
            "Implement Raft leader e…"
        );
        assert_eq!(truncate_label("short", 24, &piped()), "short");
    }

    #[test]
    fn a_cut_text_ends_in_the_ellipsis_of_the_chosen_form() {
        let long = "Implement Raft leader election end to end";
        for palette in [piped(), coloured()] {
            assert!(
                truncate_label(long, 24, &palette).ends_with(palette.ellipsis()),
                "{palette:?}"
            );
        }
        assert!(truncate_label(long, 24, &coloured()).ends_with(tokens::GLYPH_PUNCT_ELLIPSIS.nerd));
    }

    #[test]
    fn an_absent_activity_status_reads_logged() {
        let palette = &crate::ui::theme::tests::coloured();
        assert_eq!(activity_status_pill(None, palette).content, " logged ");
        assert_eq!(
            activity_status_pill(Some("  "), palette).content,
            " logged "
        );
    }

    #[test]
    fn an_unrecognised_activity_status_renders_literally_rather_than_dropped() {
        let palette = &crate::ui::theme::tests::coloured();
        let pill = activity_status_pill(Some("Under_Review"), palette);
        assert_eq!(pill.content, " under review ");
        assert_eq!(pill.style.bg, Some(palette.text_secondary()));
    }

    #[test]
    fn known_activity_statuses_fold_onto_the_pill_vocabulary() {
        let palette = &crate::ui::theme::tests::coloured();
        assert_eq!(
            activity_status_pill(Some("completed"), palette).content,
            " done "
        );
        assert_eq!(
            activity_status_pill(Some("in_progress"), palette).content,
            " active "
        );
        assert_eq!(
            activity_status_pill(Some("planned"), palette).content,
            " planned "
        );
        assert_eq!(
            activity_status_pill(Some("abandoned"), palette).content,
            " stopped "
        );
    }

    fn bar_text(spans: &[Span<'static>]) -> String {
        spans.iter().map(|s| s.content.to_string()).collect()
    }

    #[test]
    fn the_pace_bar_fills_to_actual_and_ticks_where_the_week_sits() {
        let palette = &crate::ui::theme::tests::coloured();
        let bar = pace_bar(0.5, 0.8, 10, palette.notice_success(), true, palette);
        assert_eq!(bar_text(&bar), "█████···╎·");
    }

    #[test]
    fn the_pace_bar_without_a_tick_is_fill_and_track_only() {
        let palette = &crate::ui::theme::tests::coloured();
        let bar = pace_bar(1.0, 0.8, 10, palette.notice_success(), false, palette);
        assert_eq!(bar_text(&bar), "██████████");
    }

    #[test]
    fn the_progress_bar_draws_partial_cells_and_the_percent() {
        let palette = &crate::ui::theme::tests::coloured();
        let line = progress_bar(42.0, 10, palette);
        let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
        assert_eq!(text, "████▏·····   42%");
    }
}
