//! The Tier-2 inline panel state of the error model (the terminal-surface record).
//!
//! There is no generic `LoadState<T>` wrapper: the screens are too heterogeneous
//! (some map one read to many panels) for one container to fit without fighting
//! the `ListState` borrow.

use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

use crate::ui::marks::Severity;
use crate::ui::theme::Palette;
use cli_ui::{Styles, Theme};

pub enum PanelState {
    Loading,
    Empty { hint: Option<String> },
    Failed(PanelFailure),
}

/// Build `headline` and `reason` from [`crate::messages`].
#[derive(Clone)]
pub struct PanelFailure {
    pub headline: String,
    pub reason: String,
    pub retry_key: &'static str,
    /// True only where a read really keeps a cache: offering one that isn't
    /// there would be a lie.
    pub cached: bool,
}

/// Only for a region with no rows; a live region renders its own widget.
pub fn render_panel_state(
    frame: &mut Frame,
    area: Rect,
    block: Block<'static>,
    state: &PanelState,
    palette: &Palette,
) {
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines: Vec<Line> = match state {
        PanelState::Loading => vec![Line::styled("loading…", palette.muted())],
        PanelState::Empty { hint } => vec![Line::styled(
            hint.clone().unwrap_or_else(|| "nothing here yet".into()),
            palette.muted(),
        )],
        PanelState::Failed(f) => failure_lines(f, palette),
    };

    let content_h = lines.len() as u16;
    let top = inner.height.saturating_sub(content_h) / 2;
    let body = Rect {
        x: inner.x,
        y: inner.y.saturating_add(top),
        width: inner.width,
        height: content_h.min(inner.height),
    };
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), body);
}

fn failure_lines(f: &PanelFailure, palette: &Palette) -> Vec<Line<'static>> {
    let danger = Style::default()
        .fg(palette.error())
        .add_modifier(Modifier::BOLD);
    let key = Style::default()
        .fg(palette.accent())
        .add_modifier(Modifier::BOLD);

    let mut recovery: Vec<Span<'static>> = vec![
        Span::styled(format!(" {} ", f.retry_key), key),
        Span::styled("retry", palette.muted()),
    ];
    if f.cached {
        recovery.push(Span::styled("  ·  ", palette.muted()));
        recovery.push(Span::styled(" o ", key));
        recovery.push(Span::styled("open last-cached", palette.muted()));
    }

    vec![
        Line::styled(
            format!("{} {}", Severity::Error.mark().text(palette), f.headline),
            danger,
        ),
        Line::styled(f.reason.clone(), palette.muted()),
        Line::from(recovery),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::on_screen;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::Borders;
    use ratatui::Terminal;

    fn draw(state: &PanelState) -> String {
        draw_in(state, &crate::ui::theme::tests::coloured())
    }

    fn draw_in(state: &PanelState, palette: &Palette) -> String {
        let mut terminal = Terminal::new(TestBackend::new(48, 8)).unwrap();
        terminal
            .draw(|f| {
                let block = Block::default().borders(Borders::ALL).title(" Books ");
                render_panel_state(f, f.area(), block, state, palette);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[test]
    fn a_failure_levels_mark_is_drawn_in_the_chosen_form() {
        use crate::ui::theme::tests::terminal_declaring;
        use crate::ui::tokens::GLYPH_LEVEL_ERROR;
        use cli_ui::GlyphForm;
        let failed = PanelState::Failed(PanelFailure {
            headline: "couldn't load books".into(),
            reason: "HTTP 500".into(),
            retry_key: "r",
            cached: false,
        });
        for (declared, mark) in [
            (None, GLYPH_LEVEL_ERROR.nerd),
            (Some(GlyphForm::Unicode), GLYPH_LEVEL_ERROR.unicode),
            (Some(GlyphForm::Ascii), GLYPH_LEVEL_ERROR.ascii),
        ] {
            let text = draw_in(&failed, &terminal_declaring(declared));
            assert!(
                text.contains(&format!("{mark} couldn't load books")),
                "{declared:?}: {text}"
            );
        }
    }

    #[test]
    fn failed_is_loud_with_reason_and_retry_key() {
        let text = draw(&PanelState::Failed(PanelFailure {
            headline: "couldn't load books".into(),
            reason: "identity.dev → HTTP 500".into(),
            retry_key: "r",
            cached: false,
        }));
        assert!(
            text.contains(&format!(
                "{} couldn't load books",
                on_screen(Severity::Error.mark())
            )),
            "{text}"
        );
        assert!(text.contains("identity.dev → HTTP 500"), "{text}");
        assert!(text.contains("retry"), "{text}");
        assert!(!text.contains("open last-cached"), "{text}");
    }

    #[test]
    fn cached_failure_offers_open_last_cached() {
        let text = draw(&PanelState::Failed(PanelFailure {
            headline: "couldn't load books".into(),
            reason: "offline".into(),
            retry_key: "r",
            cached: true,
        }));
        assert!(text.contains("open last-cached"), "{text}");
    }

    #[test]
    fn empty_is_calm_and_shows_the_hint() {
        let text = draw(&PanelState::Empty {
            hint: Some("Log one with `a`".into()),
        });
        assert!(text.contains("Log one with `a`"), "{text}");
        assert!(!text.contains(on_screen(Severity::Error.mark())), "{text}");
    }

    #[test]
    fn loading_reads_as_loading() {
        assert!(draw(&PanelState::Loading).contains("loading…"));
    }

    #[test]
    fn an_empty_region_without_a_hint_reads_nothing_here_yet() {
        let text = draw(&PanelState::Empty { hint: None });
        assert!(text.contains("nothing here yet"), "{text}");
    }
}
