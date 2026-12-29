use crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;
use tui_input::backend::crossterm::EventHandler;
use tui_input::Input;

use crate::api::{ActivityCreate, ApiClient, FieldError};
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::app::screens::{notify_seam_error, open_queued, QueuePaths, ScreenKind, ScreenMode};
use crate::ui::marks::Severity;
use crate::ui::theme::Palette;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

const FIELDS: &[&str] = &["title", "kind", "duration", "notes"];

pub struct ActivityNew {
    title: Input,
    kind: Input,
    duration: Input,
    notes: Input,
    focus: usize,
    mode: ScreenMode,
    errors: Vec<FieldError>,
    pending: bool,
    queue_paths: QueuePaths,
}

impl Default for ActivityNew {
    fn default() -> Self {
        Self {
            title: Input::default(),
            kind: Input::new("study".into()),
            duration: Input::new("30".into()),
            notes: Input::default(),
            focus: 0,
            mode: ScreenMode::Normal,
            errors: vec![],
            pending: false,
            queue_paths: None,
        }
    }
}

impl ActivityNew {
    pub fn on_enter(&mut self, _api: &ApiClient, _tx: &UnboundedSender<Action>) {}

    pub fn intercept_key(&mut self, key: crossterm::event::KeyEvent) -> Option<Action> {
        if self.mode != ScreenMode::Insert {
            return None;
        }
        Some(match key.code {
            KeyCode::Esc => Action::ActivityLeaveInsert,
            _ => Action::ActivityKey(key),
        })
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::ActivityFieldNext => {
                self.focus = (self.focus + 1) % FIELDS.len();
            }
            Action::ActivityFieldPrev => {
                self.focus = (self.focus + FIELDS.len() - 1) % FIELDS.len();
            }
            Action::ActivityEnterInsert => self.mode = ScreenMode::Insert,
            Action::ActivityLeaveInsert => self.mode = ScreenMode::Normal,
            Action::ActivityKey(key) => {
                let evt = crossterm::event::Event::Key(key);
                match self.focus {
                    0 => {
                        self.title.handle_event(&evt);
                    }
                    1 => {
                        self.kind.handle_event(&evt);
                    }
                    2 => {
                        if let KeyCode::Char(c) = key.code {
                            if !c.is_ascii_digit() {
                                return None;
                            }
                        }
                        self.duration.handle_event(&evt);
                    }
                    3 => {
                        self.notes.handle_event(&evt);
                    }
                    _ => {}
                }
            }
            Action::ActivitySubmit => {
                if self.pending {
                    return Some((Level::Warning, "already submitting…".into()));
                }
                let body = ActivityCreate {
                    title: self.title.value().to_string(),
                    kind: opt_str(self.kind.value()),
                    duration_minutes: self.duration.value().parse().ok(),
                    started_at: Some(jiff::Timestamp::now()),
                    notes_generated: opt_str(self.notes.value()),
                    ..Default::default()
                };
                if body.title.trim().is_empty() {
                    self.errors = vec![FieldError {
                        field: "title".into(),
                        detail: "can't be blank".into(),
                    }];
                    return Some((Level::Warning, "title required".into()));
                }
                self.pending = true;
                let api = api.clone();
                let tx = tx.clone();
                let paths = self.queue_paths.clone();
                tokio::spawn(async move {
                    let queued = match open_queued(&api, &paths) {
                        Ok(q) => q,
                        Err(e) => {
                            let _ = tx.send(Action::ActivityFailed {
                                errors: vec![],
                                detail: e.to_string(),
                            });
                            return notify_seam_error(&tx, "log failed", e);
                        }
                    };
                    match queued.create_activity(&body).await {
                        Ok(out) => {
                            let (level, text) = if out.is_provisional() {
                                (
                                    Level::Info,
                                    "activity logged · queued (offline) — will sync".to_string(),
                                )
                            } else {
                                (Level::Success, "activity logged".to_string())
                            };
                            let _ = tx.send(Action::ActivityCreated);
                            let _ = tx.send(Action::Notify { level, text });
                            let _ = tx.send(Action::Goto(ScreenKind::Home));
                        }
                        Err(e) => {
                            let errors = e.field_errors().to_vec();
                            let _ = tx.send(Action::ActivityFailed {
                                errors,
                                detail: e.to_string(),
                            });
                        }
                    }
                });
            }
            Action::ActivityCreated => {
                self.pending = false;
            }
            Action::ActivityFailed { errors, detail } => {
                self.pending = false;
                self.errors = errors;
                return Some((Level::Error, detail));
            }
            _ => {}
        }
        None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let outer = bordered("New activity", Focus::Idle, palette);
        let inner = outer.inner(area);
        frame.render_widget(outer, area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Min(0),
            ])
            .split(inner);

        for (i, name) in FIELDS.iter().enumerate() {
            let value = match i {
                0 => self.title.value(),
                1 => self.kind.value(),
                2 => self.duration.value(),
                3 => self.notes.value(),
                _ => "",
            };
            let is_focus = i == self.focus;
            let err = self.errors.iter().find(|e| e.field == *name);
            let failed = if err.is_some() {
                Severity::Error.mark().text(palette)
            } else {
                ""
            };
            let title = format!(" {name} {failed} ");
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(if is_focus {
                    palette.emphasis()
                } else {
                    ratatui::style::Style::default().fg(palette.rule())
                })
                .title(Span::styled(
                    title,
                    if err.is_some() {
                        ratatui::style::Style::default().fg(palette.error())
                    } else {
                        palette.muted()
                    },
                ));
            let body = if let Some(e) = err {
                Line::from(vec![
                    Span::raw(value.to_string()),
                    Span::raw("    "),
                    Span::styled(
                        format!("{} {}", Severity::Warn.mark().text(palette), e.detail),
                        ratatui::style::Style::default().fg(palette.error()),
                    ),
                ])
            } else {
                Line::from(value.to_string())
            };
            frame.render_widget(Paragraph::new(body).block(block), chunks[i]);
        }
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        vec![ActivityNew {
            mode: ScreenMode::Insert,
            ..Self::default()
        }]
    }

    pub fn keys(&self) -> Keys {
        if matches!(self.mode, ScreenMode::Insert) {
            return Keys::owned().mode("INSERT").always("esc", "leave");
        }
        Keys::new()
            .motion("j/k", "field")
            .act("i", "edit")
            .act(":w", "submit")
            .always("esc", "back")
    }
}

fn opt_str(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use tokio::sync::mpsc;
    use url::Url;

    #[tokio::test]
    async fn the_duration_field_accepts_only_digits() {
        let api = ApiClient::with_token(Url::parse("http://localhost").unwrap(), "tok".into());
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut s = ActivityNew::default();
        s.handle(Action::ActivityFieldNext, &api, &tx).await;
        s.handle(Action::ActivityFieldNext, &api, &tx).await;
        for c in ['4', 'x', '5', ' '] {
            let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
            s.handle(Action::ActivityKey(key), &api, &tx).await;
        }
        assert_eq!(s.duration.value(), "3045");
    }
}
