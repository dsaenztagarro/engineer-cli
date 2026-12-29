//! Notes browser — lists, searches, reads and archives notes; edits hand back to
//! the capture overlay in `src/app/capture.rs`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::{ApiClient, ApiError, Note, NoteFilters};
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::messages;
use crate::queue::WriteOutcome;
use crate::ui::marks::{Severity, CHOICE_POINTER};
use crate::ui::panel::{render_panel_state, PanelFailure, PanelState};
use crate::ui::search::{self, SearchBox};
use crate::ui::theme::Palette;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

use super::{notify_seam_error, open_queued, QueuePaths};

pub struct Notes {
    items: Vec<Note>,
    state: ListState,
    search: SearchBox,
    show_archived: bool,
    loading: bool,
    failure: Option<PanelFailure>,
    detail: Option<Note>,
    delete_armed: bool,
    /// `None` = the shared XDG queue; tests inject a scratch dir.
    queue_paths: QueuePaths,
}

impl Default for Notes {
    fn default() -> Self {
        let mut state = ListState::default();
        state.select(Some(0));
        Self {
            items: vec![],
            state,
            search: SearchBox::default(),
            show_archived: false,
            loading: false,
            failure: None,
            detail: None,
            delete_armed: false,
            queue_paths: None,
        }
    }
}

impl Notes {
    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.loading = true;
        self.fetch(api, tx);
    }

    fn fetch(&self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let (api, tx) = (api.clone(), tx.clone());
        let filters = NoteFilters {
            q: if self.search.is_empty() {
                None
            } else {
                Some(self.search.query.clone())
            },
            archived: self.show_archived.then(|| "all".to_string()),
            ..Default::default()
        };
        tokio::spawn(async move {
            match api.list_notes(&filters).await {
                Ok(list) => {
                    let _ = tx.send(Action::NotesLoaded(list.data));
                }
                Err(ApiError::Unauthorized) => {
                    let _ = tx.send(Action::SessionExpired);
                }
                Err(e) => {
                    let _ = tx.send(Action::NotesLoadFailed(messages::fail_reason(
                        api.host(),
                        &e,
                    )));
                }
            }
        });
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        if self.detail.is_some() {
            if self.delete_armed {
                return Some(if key.code == KeyCode::Char('X') {
                    Action::NotesDeleteConfirm
                } else {
                    Action::NotesDeleteDisarm
                });
            }
            return match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('h') | KeyCode::Char('q') => {
                    Some(Action::NotesCloseDetail)
                }
                KeyCode::Char('e') => Some(Action::NotesEditSelected),
                KeyCode::Char('a') => Some(Action::NotesArchiveSelected),
                KeyCode::Char('u') => Some(Action::NotesUnlinkSelected),
                KeyCode::Char('X') => Some(Action::NotesDeleteArm),
                _ => None,
            };
        }
        if !self.search.active {
            if matches!(key.code, KeyCode::Char('/')) {
                self.search.open();
                return Some(Action::Notify {
                    level: Level::Info,
                    text: "search: type then Enter".into(),
                });
            }
            if !self.search.is_empty() {
                match key.code {
                    KeyCode::Char('n') => return Some(Action::NotesMatchStep(1)),
                    KeyCode::Char('N') => return Some(Action::NotesMatchStep(-1)),
                    _ => {}
                }
            }
            return None;
        }
        match key.code {
            KeyCode::Esc => Some(Action::NotesSearchCancel),
            KeyCode::Enter => Some(Action::NotesSearchSubmit),
            KeyCode::Backspace => Some(Action::NotesSearchBackspace),
            KeyCode::Down => Some(Action::NotesMove(1)),
            KeyCode::Up => Some(Action::NotesMove(-1)),
            KeyCode::Char(c) => Some(Action::NotesSearchInput(c)),
            _ => None,
        }
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::NotesLoaded(notes) => {
                self.items = notes;
                self.loading = false;
                self.failure = None;
                let len = self.items.len();
                if self.state.selected().unwrap_or(0) >= len {
                    self.state
                        .select(if len == 0 { None } else { Some(len - 1) });
                } else if len > 0 && self.state.selected().is_none() {
                    self.state.select(Some(0));
                }
            }
            Action::NotesLoadFailed(reason) => {
                self.loading = false;
                self.failure = Some(PanelFailure {
                    headline: messages::load_failed("notes"),
                    reason,
                    retry_key: "r",
                    cached: false,
                });
            }
            Action::NotesMove(d) => self.move_cursor(d),
            Action::NotesMatchStep(d) => self.step_match(d),
            Action::NotesJumpStart => {
                self.state
                    .select(if self.items.is_empty() { None } else { Some(0) });
            }
            Action::NotesJumpEnd => {
                if !self.items.is_empty() {
                    self.state.select(Some(self.items.len() - 1));
                }
            }
            Action::NotesSearchInput(c) => self.search.input(c),
            Action::NotesSearchBackspace => self.search.backspace(),
            Action::NotesSearchSubmit => {
                self.search.apply();
                self.loading = true;
                self.fetch(api, tx);
            }
            Action::NotesSearchCancel => {
                self.search.cancel();
                self.loading = true;
                self.fetch(api, tx);
            }
            Action::NotesToggleArchived => {
                self.show_archived = !self.show_archived;
                self.loading = true;
                self.fetch(api, tx);
            }
            Action::RefreshNotes => {
                self.loading = true;
                self.fetch(api, tx);
            }
            Action::NotesOpenDetail => {
                if let Some(note) = self.selected().cloned() {
                    let id = note.id;
                    self.detail = Some(note);
                    let (api, tx) = (api.clone(), tx.clone());
                    tokio::spawn(async move {
                        if let Ok(full) = api.get_note(id).await {
                            let _ = tx.send(Action::NotesDetailLoaded(Box::new(full)));
                        }
                    });
                }
            }
            Action::NotesDetailLoaded(note) => {
                if self.detail.is_some() {
                    self.detail = Some(*note);
                }
            }
            Action::NotesCloseDetail => {
                self.detail = None;
                self.delete_armed = false;
            }
            Action::NotesArchiveSelected => {
                if let Some(note) = self.selected().cloned() {
                    let archived = note.archived_at.is_some();
                    let (api, tx) = (api.clone(), tx.clone());
                    let paths = self.queue_paths.clone();
                    tokio::spawn(async move {
                        let queued = match open_queued(&api, &paths) {
                            Ok(q) => q,
                            Err(e) => return notify_seam_error(&tx, "archive failed", e),
                        };
                        let res = if archived {
                            queued.unarchive_note(note.id).await
                        } else {
                            queued.archive_note(note.id).await
                        };
                        match res {
                            Ok(WriteOutcome::Confirmed(_)) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Success,
                                    text: if archived {
                                        "note unarchived".into()
                                    } else {
                                        "note archived".into()
                                    },
                                });
                                let _ = tx.send(Action::RefreshNotes);
                            }
                            Ok(WriteOutcome::Provisional(_)) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Info,
                                    text: if archived {
                                        "unarchived · queued (offline) — will sync".into()
                                    } else {
                                        "archived · queued (offline) — will sync".into()
                                    },
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Error,
                                    text: format!("archive failed: {e}"),
                                });
                            }
                        }
                    });
                }
            }
            Action::NotesEditSelected => {
                if let Some(note) = self.selected().cloned() {
                    let _ = tx.send(Action::CaptureOpenEdit(Box::new(note)));
                }
            }
            Action::NotesUnlinkSelected => {
                let note = self.detail.as_ref().or_else(|| self.selected());
                match note {
                    Some(n) if n.book_id.is_some() || n.book_title.is_some() => {
                        let id = n.id;
                        let (api, tx) = (api.clone(), tx.clone());
                        let paths = self.queue_paths.clone();
                        tokio::spawn(async move {
                            let queued = match open_queued(&api, &paths) {
                                Ok(q) => q,
                                Err(e) => return notify_seam_error(&tx, "unlink failed", e),
                            };
                            match queued.unlink_note(id).await {
                                Ok(WriteOutcome::Confirmed(_)) => {
                                    let _ = tx.send(Action::Notify {
                                        level: Level::Success,
                                        text: "detached from book".into(),
                                    });
                                    let _ = tx.send(Action::NotesCloseDetail);
                                    let _ = tx.send(Action::RefreshNotes);
                                }
                                Ok(WriteOutcome::Provisional(_)) => {
                                    let _ = tx.send(Action::Notify {
                                        level: Level::Info,
                                        text: "detached · queued (offline) — will sync".into(),
                                    });
                                    let _ = tx.send(Action::NotesCloseDetail);
                                }
                                Err(e) => {
                                    let _ = tx.send(Action::Notify {
                                        level: Level::Error,
                                        text: format!("unlink failed: {e}"),
                                    });
                                }
                            }
                        });
                    }
                    Some(_) => {
                        return Some((Level::Warning, "not linked to a book".into()));
                    }
                    None => {}
                }
            }
            Action::NotesDeleteArm => {
                self.delete_armed = true;
                return Some((
                    Level::Warning,
                    "delete (permanent) — press X again to confirm".into(),
                ));
            }
            Action::NotesDeleteDisarm => {
                self.delete_armed = false;
                return Some((Level::Info, "delete cancelled".into()));
            }
            Action::NotesDeleteConfirm => {
                self.delete_armed = false;
                // Live-only on purpose: a queued "deleted" would be a lie the
                // queue could never walk back.
                if let Some(note) = self.detail.as_ref().or_else(|| self.selected()) {
                    let id = note.id;
                    let (api, tx) = (api.clone(), tx.clone());
                    tokio::spawn(async move {
                        match api.delete_note(id).await {
                            Ok(()) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Success,
                                    text: "deleted (permanent)".into(),
                                });
                                let _ = tx.send(Action::NotesCloseDetail);
                                let _ = tx.send(Action::RefreshNotes);
                            }
                            Err(crate::api::ApiError::Transport(_)) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Error,
                                    text: "offline — delete needs the server; retry online".into(),
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(Action::Notify {
                                    level: Level::Error,
                                    text: format!("delete failed: {e}"),
                                });
                            }
                        }
                    });
                }
            }
            _ => {}
        }
        None
    }

    fn move_cursor(&mut self, delta: i32) {
        if self.items.is_empty() {
            return;
        }
        let cur = self.state.selected().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, self.items.len() as i32 - 1);
        self.state.select(Some(next as usize));
    }

    fn selected(&self) -> Option<&Note> {
        self.state.selected().and_then(|i| self.items.get(i))
    }

    fn step_match(&mut self, dir: i32) {
        let labels: Vec<String> = self.items.iter().map(note_headline).collect();
        let matches = search::match_indices(labels.iter().map(String::as_str), &self.search.query);
        let cur = self.state.selected().unwrap_or(0);
        if let Some(next) = search::step_match(&matches, cur, dir) {
            self.state.select(Some(next));
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        if let Some(note) = self.detail.clone() {
            self.render_detail(frame, area, &note, palette);
            return;
        }

        let base = if self.show_archived {
            "Notes · incl. archived".to_string()
        } else {
            "Notes".to_string()
        };
        let title = search::title_with_query(&base, &self.search);
        let block = bordered(title, Focus::Idle, palette);

        if self.items.is_empty() {
            let state = if let Some(f) = &self.failure {
                PanelState::Failed(f.clone())
            } else if self.loading {
                PanelState::Loading
            } else if !self.search.is_empty() {
                PanelState::Empty {
                    hint: Some(format!("no notes match \"{}\"", self.search.query)),
                }
            } else {
                PanelState::Empty {
                    hint: Some("No notes yet. Press <Space>c anywhere to capture one.".into()),
                }
            };
            render_panel_state(frame, area, block, &state, palette);
            return;
        }

        let query = self.search.query.clone();
        let items: Vec<ListItem> = self
            .items
            .iter()
            .map(|n| note_list_item(n, &query, palette))
            .collect();
        let list = List::new(items)
            .block(block)
            .highlight_style(palette.selection())
            .highlight_symbol(CHOICE_POINTER);
        frame.render_stateful_widget(list, area, &mut self.state);
    }

    fn render_detail(&self, frame: &mut Frame, area: Rect, note: &Note, palette: &Palette) {
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            note_headline(note),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        match anchor_line(note) {
            Some(anchor) => lines.push(Line::from(Span::styled(anchor, palette.emphasis()))),
            None => lines.push(Line::from(Span::styled("loose note", palette.muted()))),
        }
        if note.archived_at.is_some() {
            lines.push(Line::from(Span::styled("archived", palette.muted())));
        }
        if self.delete_armed {
            lines.push(Line::from(Span::styled(
                format!(
                    "{} delete (permanent) — X again to confirm, cannot be undone",
                    Severity::Error.mark().text(palette)
                ),
                Style::default()
                    .fg(palette.error())
                    .add_modifier(Modifier::BOLD),
            )));
        }
        lines.push(Line::from(""));
        for raw in note.content.as_deref().unwrap_or("").split('\n') {
            lines.push(Line::from(raw.to_string()));
        }
        let cites: Vec<&str> = note
            .citations
            .iter()
            .filter_map(|c| c.address_label.as_deref())
            .collect();
        if !cites.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled("citations", palette.muted())));
            for c in cites {
                lines.push(Line::from(Span::styled(
                    format!("  · {c}"),
                    palette.muted(),
                )));
            }
        }
        frame.render_widget(
            Paragraph::new(lines)
                .block(bordered("Note", Focus::Idle, palette))
                .wrap(Wrap { trim: false }),
            area,
        );
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        let note = || -> Option<Note> {
            Some(serde_json::from_value(serde_json::json!({ "id": 1, "title": "a" })).unwrap())
        };
        let detail = Self {
            detail: note(),
            ..Self::default()
        };
        let armed = Self {
            detail: note(),
            delete_armed: true,
            ..Self::default()
        };
        let mut search = Self::default();
        search.search.open();
        vec![detail, armed, search]
    }

    pub fn keys(&self) -> Keys {
        if self.delete_armed {
            return Keys::owned()
                .act("X", "delete for good")
                .always("esc", "cancel");
        }
        if self.detail.is_some() {
            return Keys::owned()
                .act("e", "edit")
                .act("a", "archive")
                .act("u", "detach book")
                .act("X", "delete")
                .always("q", "back");
        }
        if self.search.active {
            return Keys::search();
        }
        let keys = Keys::new()
            .motion("j/k", "move")
            .act("enter", "open")
            .act("/", "search");
        let keys = match self.search.is_empty() {
            true => keys,
            false => keys.motion("n/N", "match"),
        };
        keys.act("a", "archive")
            .act("e", "edit")
            .act("t", "archived")
            .act("h", "back")
    }
}

pub(crate) fn note_headline(note: &Note) -> String {
    let title = note.title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    note.content
        .as_deref()
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(empty note)")
        .to_string()
}

pub(crate) fn anchor_line(note: &Note) -> Option<String> {
    if note.book_id.is_none() && note.book_title.is_none() {
        return None;
    }
    let book = note.book_title.as_deref().unwrap_or("book");
    let place = note.citations.first().and_then(|c| {
        c.address_label
            .clone()
            .or_else(|| c.page.map(|p| format!("p.{p}")))
    });
    Some(match place {
        Some(p) => format!("{book} · {p}"),
        None => book.to_string(),
    })
}

fn note_list_item(note: &Note, query: &str, palette: &Palette) -> ListItem<'static> {
    let archived = note.archived_at.is_some();
    let head_style = if archived {
        palette.muted()
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    };
    let mut head_spans = search::highlight(&note_headline(note), query, head_style, palette);
    if archived {
        head_spans.push(Span::styled("  (archived)", palette.muted()));
    }
    let mut lines = vec![Line::from(head_spans)];
    if let Some(anchor) = anchor_line(note) {
        lines.push(Line::from(Span::styled(
            format!("  {anchor}"),
            palette.muted(),
        )));
    }
    ListItem::new(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Environment};
    use crate::ui::theme::tests::on_screen;
    use tokio::sync::mpsc;

    fn setup() -> (Notes, ApiClient, mpsc::UnboundedSender<Action>) {
        let config = Config::for_environment(Environment::Development);
        let api = ApiClient::with_token(config.api_url.clone(), "tok".into());
        let (tx, rx) = mpsc::unbounded_channel();
        Box::leak(Box::new(rx));
        (Notes::default(), api, tx)
    }

    fn note(json: serde_json::Value) -> Note {
        serde_json::from_value(json).unwrap()
    }

    async fn feed(
        s: &mut Notes,
        api: &ApiClient,
        tx: &mpsc::UnboundedSender<Action>,
        action: Action,
    ) {
        s.handle(action, api, tx).await;
    }

    #[tokio::test]
    async fn loaded_sets_items_and_clamps_selection() {
        let (mut s, api, tx) = setup();
        s.state.select(Some(9)); // stale selection past the new list
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![
                note(serde_json::json!({ "id": 1, "title": "a" })),
                note(serde_json::json!({ "id": 2, "title": "b" })),
            ]),
        )
        .await;
        assert_eq!(s.items.len(), 2);
        assert_eq!(s.state.selected(), Some(1));
    }

    #[tokio::test]
    async fn loaded_empty_deselects() {
        let (mut s, api, tx) = setup();
        feed(&mut s, &api, &tx, Action::NotesLoaded(vec![])).await;
        assert_eq!(s.state.selected(), None);
    }

    #[tokio::test]
    async fn move_clamps_within_bounds() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![
                note(serde_json::json!({ "id": 1, "title": "a" })),
                note(serde_json::json!({ "id": 2, "title": "b" })),
            ]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::NotesMove(-5)).await;
        assert_eq!(s.state.selected(), Some(0));
        feed(&mut s, &api, &tx, Action::NotesMove(5)).await;
        assert_eq!(s.state.selected(), Some(1));
    }

    #[tokio::test]
    async fn search_input_builds_query_then_submit_exits_search() {
        let (mut s, api, tx) = setup();
        s.search.open();
        for c in "blocks".chars() {
            feed(&mut s, &api, &tx, Action::NotesSearchInput(c)).await;
        }
        assert_eq!(s.search.query, "blocks");
        feed(&mut s, &api, &tx, Action::NotesSearchSubmit).await;
        assert!(!s.search.active);
        assert_eq!(s.search.query, "blocks"); // submit keeps the term applied
    }

    #[tokio::test]
    async fn cancel_search_clears_query() {
        let (mut s, api, tx) = setup();
        s.search.open();
        s.search.query = "x".into();
        feed(&mut s, &api, &tx, Action::NotesSearchCancel).await;
        assert!(!s.search.active);
        assert!(s.search.is_empty());
    }

    fn render_notes(s: &mut Notes) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal.draw(|f| s.render(f, f.area(), palette)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    #[tokio::test]
    async fn a_load_failure_renders_the_loud_panel_not_an_empty_list() {
        let (mut s, api, tx) = setup();
        s.handle(
            Action::NotesLoadFailed("identity.test → HTTP 500".into()),
            &api,
            &tx,
        )
        .await;
        assert!(s.failure.is_some(), "the failure is recorded");
        assert!(s.items.is_empty(), "no rows are invented on failure");
        let text = render_notes(&mut s);
        assert!(
            text.contains(&format!(
                "{} couldn't load notes",
                on_screen(Severity::Error.mark())
            )),
            "loud failure: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the reason: {text}");
        assert!(
            !text.contains("No notes yet"),
            "failed is never dressed up as empty: {text}"
        );
    }

    #[tokio::test]
    async fn an_empty_result_renders_the_calm_empty_state() {
        let (mut s, api, tx) = setup();
        feed(&mut s, &api, &tx, Action::NotesLoaded(vec![])).await;
        let text = render_notes(&mut s);
        assert!(text.contains("No notes yet"), "calm empty: {text}");
        assert!(
            !text.contains(on_screen(Severity::Error.mark())),
            "no failure glyph: {text}"
        );
    }

    #[tokio::test]
    async fn a_successful_load_clears_a_prior_failure() {
        let (mut s, api, tx) = setup();
        s.handle(Action::NotesLoadFailed("boom".into()), &api, &tx)
            .await;
        assert!(s.failure.is_some());
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![note(serde_json::json!({ "id": 1, "title": "a" }))]),
        )
        .await;
        assert!(s.failure.is_none(), "a good read clears the Tier-2 failure");
        assert!(!render_notes(&mut s).contains(on_screen(Severity::Error.mark())));
    }

    #[tokio::test]
    async fn n_steps_between_matches_over_loaded_rows() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![
                note(serde_json::json!({ "id": 1, "title": "Rust ownership" })),
                note(serde_json::json!({ "id": 2, "title": "Go channels" })),
                note(serde_json::json!({ "id": 3, "title": "Rust lifetimes" })),
            ]),
        )
        .await;
        // A live query (as if `/rust` had been applied server-side and the
        // matching rows returned) — `n`/`N` step within the loaded set.
        s.search.query = "rust".into();
        s.state.select(Some(0));
        s.handle(Action::NotesMatchStep(1), &api, &tx).await;
        assert_eq!(s.state.selected(), Some(2), "n jumps to the next match");
        s.handle(Action::NotesMatchStep(1), &api, &tx).await;
        assert_eq!(
            s.state.selected(),
            Some(0),
            "n wraps back to the first match"
        );
        s.handle(Action::NotesMatchStep(-1), &api, &tx).await;
        assert_eq!(s.state.selected(), Some(2), "N steps backward with wrap");
    }

    #[tokio::test]
    async fn toggle_archived_flips_the_flag() {
        let (mut s, api, tx) = setup();
        assert!(!s.show_archived);
        feed(&mut s, &api, &tx, Action::NotesToggleArchived).await;
        assert!(s.show_archived);
        feed(&mut s, &api, &tx, Action::NotesToggleArchived).await;
        assert!(!s.show_archived);
    }

    #[tokio::test]
    async fn open_then_close_detail_transitions() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![note(serde_json::json!({ "id": 7, "title": "a" }))]),
        )
        .await;
        feed(&mut s, &api, &tx, Action::NotesOpenDetail).await;
        assert!(s.detail.is_some());
        feed(&mut s, &api, &tx, Action::NotesCloseDetail).await;
        assert!(s.detail.is_none());
    }

    #[tokio::test]
    async fn edit_selected_dispatches_capture_open_edit() {
        let (mut s, api, tx) = setup();
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        feed(
            &mut s,
            &api,
            &tx2,
            Action::NotesLoaded(vec![note(
                serde_json::json!({ "id": 42, "title": "edit me" }),
            )]),
        )
        .await;
        s.handle(Action::NotesEditSelected, &api, &tx2).await;
        let got = rx2.try_recv().expect("an action was dispatched");
        match got {
            Action::CaptureOpenEdit(n) => assert_eq!(n.id, 42),
            other => panic!("expected CaptureOpenEdit, got {other:?}"),
        }
        drop(tx);
    }

    #[test]
    fn anchor_line_reads_back_book_and_address_label() {
        let n = note(serde_json::json!({
            "id": 1, "title": "closures",
            "book_id": 3, "book_title": "SICP",
            "citations": [{ "id": 1, "address_label": "ch 3 · p.142", "page": 142 }]
        }));
        assert_eq!(anchor_line(&n).as_deref(), Some("SICP · ch 3 · p.142"));
    }

    #[test]
    fn anchor_line_falls_back_to_bare_page() {
        let n = note(serde_json::json!({
            "id": 1, "title": "t", "book_title": "TAPL",
            "citations": [{ "id": 1, "page": 88 }]
        }));
        assert_eq!(anchor_line(&n).as_deref(), Some("TAPL · p.88"));
    }

    #[test]
    fn anchor_line_is_none_for_a_loose_note() {
        let n = note(serde_json::json!({ "id": 1, "title": "just a thought" }));
        assert_eq!(anchor_line(&n), None);
    }

    #[test]
    fn headline_falls_back_to_content_head_when_title_blank() {
        let n = note(serde_json::json!({
            "id": 1, "title": "", "content": "\n  first real line\nsecond"
        }));
        assert_eq!(note_headline(&n), "first real line");
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::from(KeyCode::Char(c))
    }

    #[test]
    fn detail_maps_unlink_and_delete_keys_only_while_open() {
        let mut s = Notes {
            detail: Some(note(
                serde_json::json!({ "id": 4, "title": "t", "book_id": 11 }),
            )),
            ..Notes::default()
        };
        assert!(matches!(
            s.intercept_key(key('u')),
            Some(Action::NotesUnlinkSelected)
        ));
        assert!(matches!(
            s.intercept_key(key('X')),
            Some(Action::NotesDeleteArm)
        ));
        assert!(matches!(
            s.intercept_key(key('q')),
            Some(Action::NotesCloseDetail)
        ));
        // In the browse list, the delete key is inert — never a bare list delete.
        s.detail = None;
        assert!(s.intercept_key(key('X')).is_none());
        assert!(s.intercept_key(key('u')).is_none());
    }

    #[tokio::test]
    async fn delete_arms_then_a_second_press_confirms() {
        let (mut s, api, tx) = setup();
        s.detail = Some(note(serde_json::json!({ "id": 9, "title": "doomed" })));

        // First X arms and warns; the note is not yet touched.
        assert!(matches!(
            s.intercept_key(key('X')),
            Some(Action::NotesDeleteArm)
        ));
        let out = s.handle(Action::NotesDeleteArm, &api, &tx).await;
        assert!(matches!(out, Some((Level::Warning, _))));
        assert!(s.delete_armed);

        // A second X (while armed) confirms → the wire call fires; disarmed after.
        assert!(matches!(
            s.intercept_key(key('X')),
            Some(Action::NotesDeleteConfirm)
        ));
        s.handle(Action::NotesDeleteConfirm, &api, &tx).await;
        assert!(!s.delete_armed);
    }

    #[tokio::test]
    async fn delete_disarms_on_any_other_key() {
        let (mut s, api, tx) = setup();
        s.detail = Some(note(serde_json::json!({ "id": 9, "title": "doomed" })));
        s.intercept_key(key('X'));
        s.handle(Action::NotesDeleteArm, &api, &tx).await;
        assert!(s.delete_armed);

        // Any non-X key while armed cancels — the note survives.
        assert!(matches!(
            s.intercept_key(key('j')),
            Some(Action::NotesDeleteDisarm)
        ));
        let out = s.handle(Action::NotesDeleteDisarm, &api, &tx).await;
        assert!(matches!(out, Some((Level::Info, _))));
        assert!(!s.delete_armed);
    }

    #[tokio::test]
    async fn closing_the_detail_disarms_a_pending_delete() {
        let (mut s, api, tx) = setup();
        s.detail = Some(note(serde_json::json!({ "id": 9, "title": "doomed" })));
        s.handle(Action::NotesDeleteArm, &api, &tx).await;
        assert!(s.delete_armed);
        s.handle(Action::NotesCloseDetail, &api, &tx).await;
        assert!(!s.delete_armed);
        assert!(s.detail.is_none());
    }

    #[tokio::test]
    async fn unlink_a_loose_note_refuses_honestly() {
        let (mut s, api, tx) = setup();
        // A note with no book can't be detached — refuse rather than call.
        s.detail = Some(note(serde_json::json!({ "id": 5, "title": "loose" })));
        let out = s.handle(Action::NotesUnlinkSelected, &api, &tx).await;
        assert!(matches!(out, Some((Level::Warning, _))));
        // The note stays open (nothing was severed).
        assert!(s.detail.is_some());
    }

    #[tokio::test]
    async fn t_reveals_archived_notes_through_the_all_filter() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/notes"))
            .and(query_param("archived", "all"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "meta": {}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(url::Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes::default();
        s.handle(Action::NotesToggleArchived, &api, &tx).await;
        let got = await_notify(&mut rx).await;
        assert!(
            matches!(got, Action::NotesLoaded(_)),
            "active and archived come back together: {got:?}"
        );
    }

    #[tokio::test]
    async fn an_archived_note_is_dimmed_in_place_not_hidden() {
        let palette = &crate::ui::theme::tests::coloured();
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let (mut s, api, tx) = setup();
        s.show_archived = true;
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesLoaded(vec![
                note(serde_json::json!({ "id": 1, "title": "kept" })),
                note(serde_json::json!({
                    "id": 2, "title": "shelved", "archived_at": "2026-07-01T00:00:00Z"
                })),
            ]),
        )
        .await;
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal.draw(|f| s.render(f, f.area(), palette)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let cell_of = |word: &str| {
            let text: Vec<&str> = buffer.content().iter().map(|c| c.symbol()).collect();
            let at = text
                .windows(word.len())
                .position(|w| w.concat() == word)
                .unwrap_or_else(|| panic!("{word} is on screen"));
            buffer.content()[at].clone()
        };
        assert_eq!(cell_of("shelved").fg, palette.muted().fg.unwrap());
        assert_eq!(cell_of("(archived)").fg, palette.muted().fg.unwrap());
        assert!(cell_of("kept").modifier.contains(Modifier::BOLD));
    }

    #[tokio::test]
    async fn archive_on_an_archived_note_unarchives_it() {
        let dir = scratch("unarchive");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes {
            items: vec![note(serde_json::json!({
                "id": 42, "title": "shelved", "archived_at": "2026-07-01T00:00:00Z"
            }))],
            queue_paths: Some((dir.join("queue.json"), dir.join("timer-cache.json"))),
            ..Notes::default()
        };
        s.handle(Action::NotesArchiveSelected, &dead_api(), &tx)
            .await;
        await_notify(&mut rx).await;

        let intents = crate::queue::QueueStore::at(dir.join("queue.json"))
            .pending()
            .unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(
            intents[0].kind.word(),
            "unarchive",
            "the same key reverses the archive"
        );
    }

    #[tokio::test]
    async fn a_401_from_the_notes_read_routes_to_reauth() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let api = ApiClient::with_token(url::Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes::default();
        s.handle(Action::RefreshNotes, &api, &tx).await;
        let got = await_notify(&mut rx).await;
        assert!(matches!(got, Action::SessionExpired), "got {got:?}");
    }

    #[tokio::test]
    async fn an_offline_delete_refuses_rather_than_queue() {
        let dir = scratch("delete");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes {
            detail: Some(note(serde_json::json!({ "id": 9, "title": "doomed" }))),
            queue_paths: Some((dir.join("queue.json"), dir.join("timer-cache.json"))),
            ..Notes::default()
        };
        s.handle(Action::NotesDeleteConfirm, &dead_api(), &tx).await;
        match await_notify(&mut rx).await {
            Action::Notify {
                level: Level::Error,
                text,
            } => assert!(text.contains("delete needs the server"), "{text}"),
            other => panic!("expected an error notify, got {other:?}"),
        }
        assert!(crate::queue::QueueStore::at(dir.join("queue.json"))
            .pending()
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_late_full_record_never_reopens_a_closed_detail() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::NotesDetailLoaded(Box::new(note(serde_json::json!({ "id": 7, "title": "a" })))),
        )
        .await;
        assert!(s.detail.is_none());
    }

    #[test]
    fn match_stepping_is_advertised_only_while_a_query_is_live() {
        let mut s = Notes::default();
        let hints = |s: &Notes| -> String { s.keys().text() };
        assert!(!hints(&s).contains("match"));
        s.search.query = "rust".into();
        assert!(hints(&s).contains("match"));
    }

    // --- offline write seam: archive / unlink queue through QueuedClient ---

    /// A base URL nothing listens on — reqwest fails before any response, which
    /// is exactly `ApiError::Transport`, the offline seam's trigger.
    fn dead_api() -> ApiClient {
        ApiClient::with_token(
            url::Url::parse("http://127.0.0.1:1/").unwrap(),
            "tok".into(),
        )
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "engineer-notes-screen-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Wait for the spawned offline write's Notify (its enqueue completes just
    /// before it), so the queue read below is race-free.
    async fn await_notify(rx: &mut mpsc::UnboundedReceiver<Action>) -> Action {
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("a notify within 5s")
            .expect("an action")
    }

    #[tokio::test]
    async fn offline_archive_queues_a_note_archive_intent() {
        let dir = scratch("archive");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes {
            items: vec![note(serde_json::json!({ "id": 42, "title": "shelve me" }))],
            queue_paths: Some((dir.join("queue.json"), dir.join("timer-cache.json"))),
            ..Notes::default()
        };
        s.handle(Action::NotesArchiveSelected, &dead_api(), &tx)
            .await;

        // Offline → the Provisional arm fires an Info "queued" notify.
        let got = await_notify(&mut rx).await;
        assert!(matches!(
            got,
            Action::Notify {
                level: Level::Info,
                ..
            }
        ));

        let intents = crate::queue::QueueStore::at(dir.join("queue.json"))
            .pending()
            .unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].kind.word(), "archive");
        assert_eq!(intents[0].stream, "note:42");
    }

    #[tokio::test]
    async fn offline_unlink_queues_a_note_unlink_intent() {
        let dir = scratch("unlink");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Notes {
            detail: Some(note(
                serde_json::json!({ "id": 4, "title": "linked", "book_id": 11 }),
            )),
            queue_paths: Some((dir.join("queue.json"), dir.join("timer-cache.json"))),
            ..Notes::default()
        };
        s.handle(Action::NotesUnlinkSelected, &dead_api(), &tx)
            .await;

        let got = await_notify(&mut rx).await;
        assert!(matches!(
            got,
            Action::Notify {
                level: Level::Info,
                ..
            }
        ));

        let intents = crate::queue::QueueStore::at(dir.join("queue.json"))
            .pending()
            .unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].kind.word(), "unlink");
        assert_eq!(intents[0].stream, "note:4");
    }
}
