//! Connect — opting an assisted-capture source in, so its drafts reach the inbox.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::{ApiClient, ApiError, CaptureSource};
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::messages;
use crate::ui::marks::{CHOICE_POINTER, CURSOR};
use crate::ui::panel::{render_panel_state, PanelFailure, PanelState};
use crate::ui::theme::Palette;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

enum Prompt {
    /// `feed` is `Some` for a source whose `connect` takes a feed URL.
    Connect {
        source: CaptureSource,
        feed: Option<String>,
    },
    /// GitHub OAuth is web-only (engineer's repositories-and-github record), so
    /// an unmet requirement is pointed at, never worked around.
    Requirement {
        source: CaptureSource,
    },
    Disconnect {
        source: CaptureSource,
    },
}

enum Verb {
    Connect { key: String, feed: Option<String> },
    Disconnect { key: String },
    Sync { key: String },
}

#[derive(Default)]
pub struct Connect {
    sources: Vec<CaptureSource>,
    selected: usize,
    loading: bool,
    failure: Option<PanelFailure>,
    prompt: Option<Prompt>,
    in_flight: bool,
}

impl Connect {
    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.loading = true;
        self.fetch(api, tx);
    }

    fn fetch(&self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let (api, tx) = (api.clone(), tx.clone());
        tokio::spawn(async move {
            match api.list_capture_sources().await {
                Ok(sources) => {
                    let _ = tx.send(Action::ConnectLoaded(sources));
                }
                Err(ApiError::Unauthorized) => {
                    let _ = tx.send(Action::SessionExpired);
                }
                Err(e) => {
                    let _ = tx.send(Action::ConnectLoadFailed(messages::fail_reason(
                        api.host(),
                        &e,
                    )));
                }
            }
        });
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        let prompt = self.prompt.as_ref()?;
        match prompt {
            Prompt::Connect { feed: Some(_), .. } => Some(match key.code {
                KeyCode::Enter => Action::ConnectPromptSubmit,
                KeyCode::Esc => Action::ConnectPromptCancel,
                KeyCode::Backspace => Action::ConnectFeedBackspace,
                KeyCode::Char(c) => Action::ConnectFeedInput(c),
                _ => return None,
            }),
            Prompt::Connect { feed: None, .. } | Prompt::Disconnect { .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('y') => Some(Action::ConnectPromptSubmit),
                KeyCode::Esc | KeyCode::Char('n') => Some(Action::ConnectPromptCancel),
                _ => None,
            },
            Prompt::Requirement { .. } => match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('h') => {
                    Some(Action::ConnectPromptCancel)
                }
                _ => None,
            },
        }
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::ConnectLoaded(sources) => {
                self.sources = sources;
                self.loading = false;
                self.failure = None;
                self.in_flight = false;
                self.clamp_selection();
            }
            Action::ConnectLoadFailed(reason) => {
                self.loading = false;
                self.failure = Some(PanelFailure {
                    headline: messages::load_failed("sources"),
                    reason,
                    retry_key: "r",
                    cached: false,
                });
            }
            Action::RefreshConnect => {
                self.loading = true;
                self.prompt = None;
                self.in_flight = false;
                self.fetch(api, tx);
            }
            Action::ConnectMove(delta) => {
                if self.prompt.is_none() {
                    self.move_selection(delta);
                }
            }
            Action::ConnectBegin => {
                if self.prompt.is_some() {
                    return None;
                }
                if let Some(source) = self.current().cloned() {
                    if source.connected {
                        return Some((
                            Level::Info,
                            format!("{} is already connected · d to disconnect", source.name),
                        ));
                    }
                    self.prompt = Some(if !source.connectable {
                        Prompt::Requirement { source }
                    } else {
                        let feed = source.wants_feed_url().then(String::new);
                        Prompt::Connect { source, feed }
                    });
                }
            }
            Action::ConnectDisconnectBegin => {
                if self.prompt.is_some() {
                    return None;
                }
                if let Some(source) = self.current().cloned() {
                    if source.connected {
                        self.prompt = Some(Prompt::Disconnect { source });
                    } else {
                        return Some((Level::Info, format!("{} isn't connected", source.name)));
                    }
                }
            }
            Action::ConnectSync => {
                if self.prompt.is_some() {
                    return None;
                }
                if let Some(source) = self.current().cloned() {
                    if source.connected {
                        self.fire(Verb::Sync { key: source.key }, api, tx);
                    } else {
                        return Some((
                            Level::Info,
                            format!("connect {} before syncing it", source.name),
                        ));
                    }
                }
            }
            Action::ConnectPromptSubmit => match self.prompt.take() {
                Some(Prompt::Connect { source, feed }) => {
                    self.fire(
                        Verb::Connect {
                            key: source.key,
                            feed,
                        },
                        api,
                        tx,
                    );
                }
                Some(Prompt::Disconnect { source }) => {
                    self.fire(Verb::Disconnect { key: source.key }, api, tx);
                }
                other => self.prompt = other,
            },
            Action::ConnectPromptCancel => self.prompt = None,
            Action::ConnectFeedInput(c) => {
                if let Some(Prompt::Connect { feed: Some(s), .. }) = self.prompt.as_mut() {
                    s.push(c);
                }
            }
            Action::ConnectFeedBackspace => {
                if let Some(Prompt::Connect { feed: Some(s), .. }) = self.prompt.as_mut() {
                    s.pop();
                }
            }
            Action::ConnectActionFailed => self.in_flight = false,
            _ => {}
        }
        None
    }

    /// Live-only: offline, a connect can't be synthesized — the opt-in never
    /// happened.
    fn fire(&mut self, verb: Verb, api: &ApiClient, tx: &UnboundedSender<Action>) {
        if self.in_flight {
            return;
        }
        self.in_flight = true;
        let (api, tx) = (api.clone(), tx.clone());
        tokio::spawn(async move {
            let outcome: Result<String, ApiError> = match verb {
                Verb::Connect { key, feed } => api
                    .connect_capture_source(&key, feed.as_deref())
                    .await
                    .map(|s| format!("connected · {} — drafts flow into your inbox", s.name)),
                Verb::Disconnect { key } => api
                    .disconnect_capture_source(&key)
                    .await
                    .map(|s| format!("disconnected · {} — captured drafts kept", s.name)),
                Verb::Sync { key } => api
                    .sync_capture_source(&key)
                    .await
                    .map(|q| format!("sync queued · {}", q.key)),
            };
            match outcome {
                Ok(text) => {
                    let _ = tx.send(Action::Notify {
                        level: Level::Success,
                        text,
                    });
                    let _ = tx.send(Action::RefreshConnect);
                }
                Err(ApiError::Transport(_)) => {
                    let _ = tx.send(Action::Notify {
                        level: Level::Error,
                        text: messages::offline("connecting"),
                    });
                    let _ = tx.send(Action::ConnectActionFailed);
                }
                Err(e) => {
                    let _ = tx.send(Action::Notify {
                        level: Level::Error,
                        text: problem_text(&e),
                    });
                    let _ = tx.send(Action::ConnectActionFailed);
                }
            }
        });
    }

    fn current(&self) -> Option<&CaptureSource> {
        self.sources.get(self.selected)
    }

    fn move_selection(&mut self, delta: i32) {
        let len = self.sources.len();
        if len == 0 {
            return;
        }
        let next = (self.selected as i32 + delta).clamp(0, len as i32 - 1);
        self.selected = next as usize;
    }

    fn clamp_selection(&mut self) {
        let len = self.sources.len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        match self.prompt.as_ref() {
            Some(Prompt::Connect { source, feed }) => {
                render_connect(frame, area, source, feed.as_deref(), palette)
            }
            Some(Prompt::Requirement { source }) => {
                render_requirement(frame, area, source, palette)
            }
            Some(Prompt::Disconnect { source }) => render_disconnect(frame, area, source, palette),
            None => self.render_list(frame, area, palette),
        }
    }

    fn render_list(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let block = bordered("Connect · sources", Focus::Idle, palette);

        if self.sources.is_empty() {
            let state = if let Some(f) = &self.failure {
                PanelState::Failed(f.clone())
            } else if self.loading {
                PanelState::Loading
            } else {
                PanelState::Empty {
                    hint: Some("no capture sources".into()),
                }
            };
            render_panel_state(frame, area, block, &state, palette);
            return;
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(block.inner(area));
        frame.render_widget(block, area);

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "point engineer at what you already do",
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ·  drafts appear in your inbox", palette.muted()),
            ])),
            chunks[0],
        );

        let rows: Vec<Row> = self
            .sources
            .iter()
            .map(|s| source_row(s, palette))
            .collect();
        let table = Table::new(
            rows,
            [
                Constraint::Length(16), // state pill
                Constraint::Length(20), // source name
                Constraint::Min(20),    // reads / requirement
            ],
        )
        .header(Row::new(vec!["STATE", "SOURCE", "READS"]).style(palette.emphasis()))
        .row_highlight_style(palette.selection())
        .highlight_symbol(CHOICE_POINTER);
        let mut state = TableState::default();
        state.select(Some(self.selected));
        frame.render_stateful_widget(table, chunks[1], &mut state);
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        let source = || -> CaptureSource {
            serde_json::from_value(serde_json::json!({
                "key": "git", "name": "Git activity",
                "connected": false, "connectable": true, "requirement": null,
                "trust": { "reads": "r", "never_reads": "n", "promise": "p" },
                "params": []
            }))
            .unwrap()
        };
        [
            Prompt::Connect {
                source: source(),
                feed: None,
            },
            Prompt::Connect {
                source: source(),
                feed: Some(String::new()),
            },
            Prompt::Requirement { source: source() },
            Prompt::Disconnect { source: source() },
        ]
        .into_iter()
        .map(|prompt| Self {
            prompt: Some(prompt),
            ..Self::default()
        })
        .collect()
    }

    pub fn keys(&self) -> Keys {
        match self.prompt.as_ref() {
            Some(Prompt::Connect { feed: Some(_), .. }) => Keys::owned()
                .act("enter", "connect")
                .always("esc", "cancel"),
            Some(Prompt::Connect { feed: None, .. }) => Keys::owned()
                .act("enter", "connect")
                .always("esc", "cancel")
                .quits(),
            Some(Prompt::Requirement { .. }) => Keys::owned().always("esc", "back").quits(),
            Some(Prompt::Disconnect { .. }) => Keys::owned()
                .act("enter", "disconnect")
                .always("esc", "cancel")
                .quits(),
            None => Keys::new()
                .motion("j/k", "move")
                .act("c", "connect")
                .act("d", "disconnect")
                .act("s", "sync")
                .act("h", "back"),
        }
    }
}

fn problem_text(e: &ApiError) -> String {
    match e {
        ApiError::Unauthorized => messages::not_authenticated().to_string(),
        ApiError::Problem { detail, .. } if !detail.is_empty() => format!("refused · {detail}"),
        ApiError::Problem { title, .. } => format!("refused · {title}"),
        other => other.to_string(),
    }
}

fn source_row(s: &CaptureSource, palette: &Palette) -> Row<'static> {
    let state = if s.connected {
        Span::styled(
            " connected ",
            Style::default()
                .fg(palette.text_inverse())
                .bg(palette.notice_success()),
        )
    } else if !s.connectable {
        Span::styled(
            " needs GitHub ",
            Style::default()
                .fg(palette.text_inverse())
                .bg(palette.notice_warning()),
        )
    } else {
        Span::styled("not connected", palette.muted())
    };
    let reads = s
        .requirement
        .as_ref()
        .map(|r| r.detail.clone())
        .unwrap_or_else(|| s.trust.reads.clone());
    Row::new(vec![
        Cell::from(Line::from(state)),
        Cell::from(s.name.clone()),
        Cell::from(reads).style(palette.muted()),
    ])
}

fn render_connect(
    frame: &mut Frame,
    area: Rect,
    source: &CaptureSource,
    feed: Option<&str>,
    palette: &Palette,
) {
    let mut lines = trust_lines(source, palette);
    lines.push(Line::from(""));
    if let Some(url) = feed {
        lines.push(Line::from(Span::styled(
            "calendar feed url",
            palette.muted(),
        )));
        lines.push(Line::from(vec![
            Span::raw(url.to_string()),
            Span::styled(CURSOR, palette.muted()),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "enter connects with this feed · Esc cancels — nothing connects until you say so",
            palette.muted(),
        )));
    } else {
        lines.push(Line::from(vec![
            Span::styled(
                format!("Connect {}?", source.name),
                Style::default()
                    .fg(palette.accent())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  y/enter to connect · Esc to cancel — nothing connects until you say so.",
                palette.muted(),
            ),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(bordered(
                format!("Connect · {}", source.name),
                Focus::Idle,
                palette,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_requirement(frame: &mut Frame, area: Rect, source: &CaptureSource, palette: &Palette) {
    let mut lines = vec![
        Line::from(Span::styled(
            format!("{} needs GitHub connected first", source.name),
            Style::default()
                .fg(palette.notice_warning())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    if let Some(req) = &source.requirement {
        lines.push(Line::from(Span::raw(req.detail.clone())));
        if let Some(url) = &req.url {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("connect it on the web  ", palette.muted()),
                Span::styled(url.clone(), Style::default().fg(palette.accent())),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "GitHub sign-in happens in the browser — the CLI never asks for it here. Esc to go back.",
        palette.muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(bordered(
                format!("Connect · {}", source.name),
                Focus::Idle,
                palette,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_disconnect(frame: &mut Frame, area: Rect, source: &CaptureSource, palette: &Palette) {
    let lines = vec![
        Line::from(Span::styled(
            format!("Disconnect {}?", source.name),
            Style::default()
                .fg(palette.error())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "It stops producing new drafts. Drafts already in your inbox are kept —",
            palette.muted(),
        )),
        Line::from(Span::styled(
            "disconnect turns the source off, it doesn't delete what it captured.",
            palette.muted(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "y/enter to disconnect · Esc to keep it connected.",
            palette.muted(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(bordered("Connect · disconnect", Focus::Idle, palette))
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// Verbatim from the payload: the copy is contract (engineer's api-wire
/// record), so changing it is an API change, never a client edit.
fn trust_lines(source: &CaptureSource, palette: &Palette) -> Vec<Line<'static>> {
    vec![
        Line::from(Span::styled(
            "What this reads — and never reads",
            palette.emphasis(),
        )),
        Line::from(""),
        trust_row("reads", &source.trust.reads, palette),
        trust_row("never reads", &source.trust.never_reads, palette),
        trust_row("promise", &source.trust.promise, palette),
    ]
}

fn trust_row(label: &str, value: &str, palette: &Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<12}"), palette.muted()),
        Span::raw(value.to_string()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::marks::Severity;
    use crate::ui::theme::tests::on_screen;
    use std::time::Duration;
    use tokio::sync::mpsc;
    use url::Url;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn setup() -> (Connect, ApiClient, mpsc::UnboundedSender<Action>) {
        let api = ApiClient::with_token(Url::parse("http://localhost").unwrap(), "tok".into());
        let (tx, rx) = mpsc::unbounded_channel();
        Box::leak(Box::new(rx));
        (Connect::default(), api, tx)
    }

    async fn feed(
        s: &mut Connect,
        api: &ApiClient,
        tx: &mpsc::UnboundedSender<Action>,
        action: Action,
    ) {
        s.handle(action, api, tx).await;
    }

    fn git(connected: bool, connectable: bool) -> CaptureSource {
        let requirement = if connectable {
            serde_json::Value::Null
        } else {
            serde_json::json!({
                "kind": "github_connection",
                "detail": "Connect GitHub first — the scan uses your own connection.",
                "url": "https://engineer.example/github/connect"
            })
        };
        serde_json::from_value(serde_json::json!({
            "key": "git", "name": "Git activity",
            "connected": connected, "connectable": connectable, "requirement": requirement,
            "trust": {
                "reads": "Commit times and counts on repositories your activities anchor.",
                "never_reads": "Never messages, never code.",
                "promise": "Private, and nothing counts until you say so."
            },
            "params": []
        }))
        .unwrap()
    }

    fn calendar(connected: bool) -> CaptureSource {
        serde_json::from_value(serde_json::json!({
            "key": "calendar", "name": "Study calendar",
            "connected": connected, "connectable": true, "requirement": null,
            "trust": {
                "reads": "The titles and times of past events on this one calendar.",
                "never_reads": "Never descriptions, never attendees.",
                "promise": "Private, and nothing counts until you say so."
            },
            "params": ["feed_url"]
        }))
        .unwrap()
    }

    fn render(s: &mut Connect) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|f| s.render(f, f.area(), palette)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    async fn recv_matching(
        rx: &mut mpsc::UnboundedReceiver<Action>,
        pred: impl Fn(&Action) -> bool,
    ) -> bool {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Some(a)) if pred(&a) => return true,
                Ok(Some(_)) => continue,
                _ => return false,
            }
        }
    }

    // ---- list: load, render, move ----

    #[tokio::test]
    async fn loaded_lists_the_sources_with_their_state() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, false), calendar(false)]),
        )
        .await;
        assert_eq!(s.sources.len(), 2);
        assert!(!s.loading);
        let text = render(&mut s);
        assert!(text.contains("Git activity"), "git row: {text}");
        assert!(text.contains("Study calendar"), "calendar row: {text}");
        assert!(text.contains("needs GitHub"), "git state pill: {text}");
    }

    #[tokio::test]
    async fn a_load_failure_renders_the_loud_panel_not_an_empty_list() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoadFailed("identity.test → HTTP 500".into()),
        )
        .await;
        assert!(s.failure.is_some(), "the failure is recorded");
        assert!(s.sources.is_empty(), "no rows are invented on failure");
        let text = render(&mut s);
        assert!(
            text.contains(&format!(
                "{} couldn't load sources",
                on_screen(Severity::Error.mark())
            )),
            "loud failure: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the reason: {text}");
        assert!(
            !text.contains("no capture sources"),
            "failed is never dressed up as empty: {text}"
        );
    }

    #[tokio::test]
    async fn an_empty_result_renders_the_calm_no_sources_state() {
        let (mut s, api, tx) = setup();
        feed(&mut s, &api, &tx, Action::ConnectLoaded(vec![])).await;
        let text = render(&mut s);
        assert!(text.contains("no capture sources"), "calm empty: {text}");
        assert!(
            !text.contains(on_screen(Severity::Error.mark())),
            "no failure glyph on an empty list: {text}"
        );
    }

    #[tokio::test]
    async fn move_clamps_at_both_ends() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, true), calendar(false)]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ConnectMove(-1)).await; // already at top
        assert_eq!(s.selected, 0);
        feed(&mut s, &api, &tx, Action::ConnectMove(1)).await;
        feed(&mut s, &api, &tx, Action::ConnectMove(1)).await; // clamps at last
        assert_eq!(s.selected, 1);
    }

    // ---- the trust gate: statement before the connect ----

    #[tokio::test]
    async fn connect_git_renders_the_trust_statement_before_connecting() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, true)]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ConnectBegin).await;
        assert!(matches!(s.prompt, Some(Prompt::Connect { feed: None, .. })));
        let text = render(&mut s);
        assert!(
            text.contains("Commit times and counts"),
            "reads verbatim: {text}"
        );
        assert!(
            text.contains("Never messages, never code"),
            "never_reads verbatim: {text}"
        );
        assert!(
            text.contains("nothing counts until you say so"),
            "promise verbatim: {text}"
        );
        assert!(text.contains("Connect Git activity?"), "confirm: {text}");
    }

    // ---- the requirement path: GitHub not connected ----

    #[tokio::test]
    async fn connect_git_without_github_shows_the_requirement_pointer_not_a_connect() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, false)]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ConnectBegin).await;
        assert!(matches!(s.prompt, Some(Prompt::Requirement { .. })));
        let text = render(&mut s);
        assert!(text.contains("needs GitHub connected first"), "{text}");
        assert!(text.contains("Connect GitHub first"), "detail: {text}");
        assert!(
            text.contains("engineer.example/github/connect"),
            "url: {text}"
        );
    }

    // ---- disconnect confirm ----

    #[tokio::test]
    async fn disconnect_arms_a_confirm_only_for_a_connected_source() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(true, true)]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ConnectDisconnectBegin).await;
        assert!(matches!(s.prompt, Some(Prompt::Disconnect { .. })));
        let text = render(&mut s);
        assert!(text.contains("Disconnect Git activity?"), "{text}");
        assert!(
            text.contains("kept") || text.contains("doesn't delete"),
            "{text}"
        );
        feed(&mut s, &api, &tx, Action::ConnectPromptCancel).await;
        assert!(s.prompt.is_none());
    }

    #[tokio::test]
    async fn disconnect_on_a_disconnected_source_is_a_noop_note() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, true)]),
        )
        .await;
        let note = s.handle(Action::ConnectDisconnectBegin, &api, &tx).await;
        assert!(s.prompt.is_none());
        assert!(matches!(note, Some((Level::Info, _))));
    }

    // ---- the calendar feed-url capture ----

    #[tokio::test]
    async fn calendar_connect_captures_a_feed_url_then_posts_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/connect"))
            .and(body_json(
                serde_json::json!({ "feed_url": "https://cal.example/basic.ics" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "calendar", "name": "Study calendar",
                "connected": true, "connectable": true, "requirement": null,
                "trust": { "reads": "…", "never_reads": "…", "promise": "…" },
                "params": ["feed_url"]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![calendar(false)]), &api, &tx)
            .await;
        s.handle(Action::ConnectBegin, &api, &tx).await;
        assert!(matches!(
            s.prompt,
            Some(Prompt::Connect { feed: Some(_), .. })
        ));
        for c in "https://cal.example/basic.ics".chars() {
            s.handle(Action::ConnectFeedInput(c), &api, &tx).await;
        }
        s.handle(Action::ConnectPromptSubmit, &api, &tx).await;
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::RefreshConnect)).await);
    }

    // ---- the verbs: connect / disconnect / sync end-to-end ----

    #[tokio::test]
    async fn connect_git_fires_and_rereads() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/git/connect"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "git", "name": "Git activity",
                "connected": true, "connectable": true, "requirement": null,
                "trust": { "reads": "…", "never_reads": "…", "promise": "…" },
                "params": []
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![git(false, true)]), &api, &tx)
            .await;
        s.handle(Action::ConnectBegin, &api, &tx).await;
        s.handle(Action::ConnectPromptSubmit, &api, &tx).await;
        assert!(s.in_flight);
        assert!(
            recv_matching(&mut rx, |a| matches!(
                a,
                Action::Notify { level: Level::Success, text } if text.contains("connected")
            ))
            .await
        );
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::RefreshConnect)).await);
    }

    #[tokio::test]
    async fn disconnect_fires_and_rereads() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/capture/sources/git/connect"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "git", "name": "Git activity",
                "connected": false, "connectable": true, "requirement": null,
                "trust": { "reads": "…", "never_reads": "…", "promise": "…" },
                "params": []
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![git(true, true)]), &api, &tx)
            .await;
        s.handle(Action::ConnectDisconnectBegin, &api, &tx).await;
        s.handle(Action::ConnectPromptSubmit, &api, &tx).await;
        assert!(
            recv_matching(&mut rx, |a| matches!(
                a,
                Action::Notify { level: Level::Success, text } if text.contains("disconnected")
            ))
            .await
        );
    }

    #[tokio::test]
    async fn sync_a_connected_source_queues_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/sync"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "queued": true, "key": "calendar"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![calendar(true)]), &api, &tx)
            .await;
        s.handle(Action::ConnectSync, &api, &tx).await;
        assert!(
            recv_matching(&mut rx, |a| matches!(
                a,
                Action::Notify { level: Level::Success, text } if text.contains("sync queued")
            ))
            .await
        );
    }

    #[tokio::test]
    async fn sync_a_disconnected_source_refuses_without_a_call() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, true)]),
        )
        .await;
        let note = s.handle(Action::ConnectSync, &api, &tx).await;
        assert!(matches!(note, Some((Level::Info, _))));
        assert!(!s.in_flight);
    }

    // ---- live-only: an offline verb refuses, never synthesizes ----

    #[tokio::test]
    async fn offline_connect_refuses_and_clears_the_guard() {
        // No server: the request is a transport failure.
        let api = ApiClient::with_token(Url::parse("http://127.0.0.1:1").unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![git(false, true)]), &api, &tx)
            .await;
        s.handle(Action::ConnectBegin, &api, &tx).await;
        s.handle(Action::ConnectPromptSubmit, &api, &tx).await;
        assert!(
            recv_matching(&mut rx, |a| matches!(
                a,
                Action::Notify { level: Level::Error, text } if text.contains("offline")
            ))
            .await
        );
        s.handle(Action::ConnectActionFailed, &api, &tx).await;
        assert!(!s.in_flight);
    }

    // ---- intercept: prompts own their keys ----

    #[test]
    fn intercept_owns_prompt_keys_only_while_a_prompt_is_open() {
        let mut s = Connect::default();
        use crossterm::event::KeyModifiers;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        // Closed: keys fall through to the global keymap.
        assert!(s.intercept_key(press(KeyCode::Char('y'))).is_none());
        // A git confirm owns y/⏎/Esc.
        s.prompt = Some(Prompt::Connect {
            source: git(false, true),
            feed: None,
        });
        assert!(matches!(
            s.intercept_key(press(KeyCode::Char('y'))),
            Some(Action::ConnectPromptSubmit)
        ));
        assert!(matches!(
            s.intercept_key(press(KeyCode::Esc)),
            Some(Action::ConnectPromptCancel)
        ));
        // The feed field types characters into the URL.
        s.prompt = Some(Prompt::Connect {
            source: calendar(false),
            feed: Some(String::new()),
        });
        assert!(matches!(
            s.intercept_key(press(KeyCode::Char('h'))),
            Some(Action::ConnectFeedInput('h'))
        ));
    }

    #[tokio::test]
    async fn the_requirement_pointer_offers_no_connect() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ConnectLoaded(vec![git(false, false)]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ConnectBegin).await;
        feed(&mut s, &api, &tx, Action::ConnectPromptSubmit).await;
        assert!(
            matches!(s.prompt, Some(Prompt::Requirement { .. })),
            "submit leaves the pointer up"
        );
        assert!(!s.in_flight, "nothing fired");
    }

    #[tokio::test]
    async fn a_second_verb_while_one_is_in_flight_does_not_fire() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/sync"))
            .respond_with(
                ResponseTemplate::new(202)
                    .set_body_json(serde_json::json!({ "queued": true, "key": "calendar" }))
                    .set_delay(Duration::from_millis(200)),
            )
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Connect::default();
        s.handle(Action::ConnectLoaded(vec![calendar(true)]), &api, &tx)
            .await;
        s.handle(Action::ConnectSync, &api, &tx).await;
        s.handle(Action::ConnectSync, &api, &tx).await;
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::RefreshConnect)).await);
        server.verify().await;
    }
}
