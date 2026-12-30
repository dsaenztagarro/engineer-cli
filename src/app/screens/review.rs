//! Review screen — spaced repetition over topics: the dashboard, the sitting,
//! and the browse catalogue.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::{ApiClient, ApiError, Dashboard, Topic, TopicFilters};
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::messages;
use crate::ui::marks::{Severity, CHOICE_POINTER};
use crate::ui::panel::{render_panel_state, PanelFailure, PanelState};
use crate::ui::search::{self, SearchBox};
use crate::ui::theme::Palette;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Forgot,
    Fuzzy,
    Solid,
    Instant,
}

impl Rating {
    pub fn as_str(self) -> &'static str {
        match self {
            Rating::Forgot => "forgot",
            Rating::Fuzzy => "fuzzy",
            Rating::Solid => "solid",
            Rating::Instant => "instant",
        }
    }

    fn key(self) -> char {
        match self {
            Rating::Forgot => 'f',
            Rating::Fuzzy => 'z',
            Rating::Solid => 's',
            Rating::Instant => 'i',
        }
    }

    /// `s` is solid here — the rating contexts have moved past the dashboard's
    /// `s` start.
    pub fn from_char(c: char) -> Option<Rating> {
        [
            Rating::Forgot,
            Rating::Fuzzy,
            Rating::Solid,
            Rating::Instant,
        ]
        .into_iter()
        .find(|r| r.key() == c)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Dashboard,
    Sitting,
    Browse,
}

const SORTS: [(&str, &str); 6] = [
    ("urgency", "urgency"),
    ("recent", "recent"),
    ("most_reviewed", "most reviewed"),
    ("least_reviewed", "least reviewed"),
    ("longest_interval", "longest interval"),
    ("az", "a–z"),
];

/// Fallback divisor for "page N of M" when the server omits `per_page`.
const PER_PAGE: u32 = 25;

pub struct Review {
    stage: Stage,

    // ---- dashboard ----
    dashboard: Option<Dashboard>,
    loading: bool,
    /// Shared by the dashboard and browse bodies.
    failure: Option<PanelFailure>,

    // ---- sitting ----
    current: Option<Topic>,
    rated: u32,
    done: bool,
    rating_in_flight: bool,

    // ---- browse ----
    topics: Vec<Topic>,
    browse_state: TableState,
    page: u32,
    per_page: u32,
    total: u32,
    sort_idx: usize,
    search: SearchBox,
    browse_loading: bool,
    detail: Option<Topic>,
}

impl Default for Review {
    fn default() -> Self {
        let mut browse_state = TableState::default();
        browse_state.select(Some(0));
        Self {
            stage: Stage::Dashboard,
            dashboard: None,
            loading: false,
            failure: None,
            current: None,
            rated: 0,
            done: false,
            rating_in_flight: false,
            topics: vec![],
            browse_state,
            page: 1,
            per_page: PER_PAGE,
            total: 0,
            sort_idx: 0,
            search: SearchBox::default(),
            browse_loading: false,
            detail: None,
        }
    }
}

impl Review {
    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.loading = true;
        self.fetch_dashboard(api, tx);
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    fn fetch_dashboard(&self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let (api, tx) = (api.clone(), tx.clone());
        tokio::spawn(async move {
            match api.review_dashboard().await {
                Ok(d) => {
                    let _ = tx.send(Action::ReviewDashboardLoaded(Box::new(d)));
                }
                Err(ApiError::Unauthorized) => {
                    let _ = tx.send(Action::SessionExpired);
                }
                Err(e) => {
                    let _ = tx.send(Action::ReviewLoadFailed(messages::fail_reason(
                        api.host(),
                        &e,
                    )));
                }
            }
        });
    }

    fn fetch_browse(&self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let (api, tx) = (api.clone(), tx.clone());
        let filters = TopicFilters {
            sort: Some(SORTS[self.sort_idx].0.to_string()),
            q: (!self.search.is_empty()).then(|| self.search.query.clone()),
            page: Some(self.page),
            ..Default::default()
        };
        tokio::spawn(async move {
            match api.list_topics(&filters).await {
                Ok(list) => {
                    let _ = tx.send(Action::ReviewBrowseLoaded {
                        items: list.data,
                        page: list.meta.page,
                        per_page: list.meta.per_page,
                        total: list.meta.total,
                    });
                }
                Err(ApiError::Unauthorized) => {
                    let _ = tx.send(Action::SessionExpired);
                }
                Err(e) => {
                    let _ = tx.send(Action::ReviewLoadFailed(messages::fail_reason(
                        api.host(),
                        &e,
                    )));
                }
            }
        });
    }

    fn spawn_rate(
        &self,
        subdomain_id: i64,
        rating: Rating,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) {
        let (api, tx) = (api.clone(), tx.clone());
        let wire = rating.as_str();
        tokio::spawn(async move {
            match api.rate_topic(subdomain_id, wire).await {
                Ok(res) => {
                    let _ = tx.send(Action::ReviewRated(Box::new(res)));
                }
                Err(e) => {
                    // Live-only on purpose: the server computes the interval a
                    // rating sets, so a queued rating would lie about the schedule.
                    let text = match e {
                        crate::api::ApiError::Transport(_) => {
                            "offline — a rating needs the server to schedule the next review; retry online".into()
                        }
                        other => format!("rate failed: {other}"),
                    };
                    let _ = tx.send(Action::Notify {
                        level: Level::Error,
                        text,
                    });
                    let _ = tx.send(Action::ReviewRateFailed);
                }
            }
        });
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        match self.stage {
            Stage::Sitting => {
                if self.done {
                    return match key.code {
                        KeyCode::Enter | KeyCode::Esc | KeyCode::Char('h') => {
                            Some(Action::ReviewExitSitting)
                        }
                        _ => None,
                    };
                }
                match key.code {
                    KeyCode::Esc => Some(Action::ReviewExitSitting),
                    KeyCode::Char(c) => Rating::from_char(c).map(Action::ReviewRate),
                    _ => None,
                }
            }
            Stage::Browse => {
                if self.detail.is_some() {
                    return match key.code {
                        KeyCode::Char(c) if Rating::from_char(c).is_some() => {
                            Rating::from_char(c).map(Action::ReviewRate)
                        }
                        KeyCode::Esc | KeyCode::Enter | KeyCode::Char('h') => {
                            Some(Action::ReviewBrowseCloseDetail)
                        }
                        _ => None,
                    };
                }
                if self.search.active {
                    return match key.code {
                        KeyCode::Esc => Some(Action::ReviewBrowseSearchCancel),
                        KeyCode::Enter => Some(Action::ReviewBrowseSearchSubmit),
                        KeyCode::Backspace => Some(Action::ReviewBrowseSearchBackspace),
                        KeyCode::Down => Some(Action::ReviewBrowseMove(1)),
                        KeyCode::Up => Some(Action::ReviewBrowseMove(-1)),
                        KeyCode::Char(c) => Some(Action::ReviewBrowseSearchInput(c)),
                        _ => None,
                    };
                }
                if matches!(key.code, KeyCode::Char('/')) {
                    self.search.open();
                    return Some(Action::Notify {
                        level: Level::Info,
                        text: "search topics · Enter to run · Esc clears".into(),
                    });
                }
                if !self.search.is_empty() {
                    match key.code {
                        KeyCode::Char('n') => return Some(Action::ReviewBrowseMatchStep(1)),
                        KeyCode::Char('N') => return Some(Action::ReviewBrowseMatchStep(-1)),
                        _ => {}
                    }
                }
                None
            }
            Stage::Dashboard => None,
        }
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::ReviewDashboardLoaded(d) => {
                self.dashboard = Some(*d);
                self.loading = false;
                self.failure = None;
            }
            Action::ReviewLoadFailed(reason) => {
                self.loading = false;
                self.browse_loading = false;
                let noun = if self.stage == Stage::Browse {
                    "topics"
                } else {
                    "review"
                };
                self.failure = Some(PanelFailure {
                    headline: messages::load_failed(noun),
                    reason,
                    retry_key: "r",
                    cached: false,
                });
            }
            Action::RefreshReview => {
                self.loading = true;
                self.fetch_dashboard(api, tx);
            }
            Action::ReviewOpenDashboard => {
                self.stage = Stage::Dashboard;
                self.failure = None;
                self.loading = true;
                self.fetch_dashboard(api, tx);
            }
            Action::ReviewOpenBrowse => {
                self.stage = Stage::Browse;
                self.detail = None;
                self.search.cancel();
                self.failure = None;
                self.page = 1;
                self.browse_state.select(Some(0));
                self.browse_loading = true;
                self.fetch_browse(api, tx);
            }
            Action::ReviewStartSitting => {
                let head = self
                    .dashboard
                    .as_ref()
                    .and_then(|d| d.queue.first().cloned());
                match head {
                    Some(topic) => {
                        self.stage = Stage::Sitting;
                        self.current = Some(topic);
                        self.rated = 0;
                        self.done = false;
                        self.rating_in_flight = false;
                    }
                    None => {
                        return Some((Level::Info, "nothing due — you're all caught up".into()));
                    }
                }
            }
            Action::ReviewExitSitting => {
                self.stage = Stage::Dashboard;
                self.current = None;
                self.done = false;
                self.rating_in_flight = false;
                self.loading = true;
                self.fetch_dashboard(api, tx);
            }
            Action::ReviewRate(rating) => {
                if self.rating_in_flight {
                    return None;
                }
                let subject = match self.stage {
                    Stage::Sitting => self.current.as_ref().map(|t| t.subdomain_id),
                    Stage::Browse => self.detail.as_ref().map(|t| t.subdomain_id),
                    Stage::Dashboard => None,
                };
                if let Some(id) = subject {
                    self.rating_in_flight = true;
                    self.spawn_rate(id, rating, api, tx);
                }
            }
            Action::ReviewRated(res) => {
                self.rating_in_flight = false;
                match self.stage {
                    Stage::Sitting => {
                        self.rated += 1;
                        match res.next_topic.clone() {
                            Some(next) => self.current = Some(next),
                            None => {
                                self.current = None;
                                self.done = true;
                            }
                        }
                    }
                    Stage::Browse => {
                        self.detail = None;
                        self.browse_loading = true;
                        self.fetch_browse(api, tx);
                        return Some((Level::Success, "rated".into()));
                    }
                    Stage::Dashboard => {}
                }
            }
            Action::ReviewRateFailed => self.rating_in_flight = false,
            Action::ReviewBrowseLoaded {
                items,
                page,
                per_page,
                total,
            } => {
                self.topics = items;
                self.browse_loading = false;
                self.failure = None;
                if page > 0 {
                    self.page = page;
                }
                if per_page > 0 {
                    self.per_page = per_page;
                }
                self.total = total;
                self.clamp_selection();
            }
            Action::ReviewBrowseMove(d) => self.move_cursor(d),
            Action::ReviewBrowseMatchStep(d) => self.step_match(d),
            Action::ReviewBrowseJumpStart => {
                self.browse_state
                    .select((!self.topics.is_empty()).then_some(0));
            }
            Action::ReviewBrowseJumpEnd => {
                if !self.topics.is_empty() {
                    self.browse_state.select(Some(self.topics.len() - 1));
                }
            }
            Action::ReviewBrowsePageNext => {
                if self.page < self.total_pages() {
                    self.page += 1;
                    self.enter_browse_page(api, tx);
                }
            }
            Action::ReviewBrowsePagePrev => {
                if self.page > 1 {
                    self.page -= 1;
                    self.enter_browse_page(api, tx);
                }
            }
            Action::ReviewBrowseCycleSort => {
                self.sort_idx = (self.sort_idx + 1) % SORTS.len();
                self.page = 1;
                self.enter_browse_page(api, tx);
            }
            Action::ReviewBrowseSearchInput(c) => self.search.input(c),
            Action::ReviewBrowseSearchBackspace => self.search.backspace(),
            Action::ReviewBrowseSearchSubmit => {
                self.search.apply();
                self.page = 1;
                self.browse_state.select(Some(0));
                self.browse_loading = true;
                self.fetch_browse(api, tx);
            }
            Action::ReviewBrowseSearchCancel => {
                let had_query = !self.search.is_empty();
                self.search.cancel();
                if had_query {
                    self.page = 1;
                    self.browse_state.select(Some(0));
                    self.browse_loading = true;
                    self.fetch_browse(api, tx);
                }
            }
            Action::ReviewBrowseOpenDetail => {
                if let Some(t) = self.selected_topic() {
                    let id = t.subdomain_id;
                    self.detail = Some(t);
                    let (api, tx) = (api.clone(), tx.clone());
                    tokio::spawn(async move {
                        if let Ok(full) = api.get_topic(id).await {
                            let _ = tx.send(Action::ReviewBrowseDetailLoaded(Box::new(full)));
                        }
                    });
                }
            }
            Action::ReviewBrowseDetailLoaded(t) => {
                if self.detail.is_some() {
                    self.detail = Some(*t);
                }
            }
            Action::ReviewBrowseCloseDetail => self.detail = None,
            _ => {}
        }
        None
    }

    fn enter_browse_page(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.search.apply();
        self.browse_state.select(Some(0));
        self.browse_loading = true;
        self.fetch_browse(api, tx);
    }

    fn total_pages(&self) -> u32 {
        if self.per_page == 0 {
            1
        } else {
            self.total.div_ceil(self.per_page).max(1)
        }
    }

    fn selected_topic(&self) -> Option<Topic> {
        self.browse_state
            .selected()
            .and_then(|i| self.topics.get(i).cloned())
    }

    fn move_cursor(&mut self, delta: i32) {
        let len = self.topics.len();
        if len == 0 {
            return;
        }
        let cur = self.browse_state.selected().unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, len as i32 - 1);
        self.browse_state.select(Some(next as usize));
    }

    fn step_match(&mut self, dir: i32) {
        let names: Vec<String> = self.topics.iter().map(topic_name).collect();
        let matches = search::match_indices(names.iter().map(String::as_str), &self.search.query);
        let cur = self.browse_state.selected().unwrap_or(0);
        if let Some(next) = search::step_match(&matches, cur, dir) {
            self.browse_state.select(Some(next));
        }
    }

    fn clamp_selection(&mut self) {
        let len = self.topics.len();
        match self.browse_state.selected() {
            Some(i) if i >= len => self.browse_state.select(len.checked_sub(1)),
            None if len > 0 => self.browse_state.select(Some(0)),
            _ => {}
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        match self.stage {
            Stage::Dashboard => self.render_dashboard(frame, area, palette),
            Stage::Sitting => self.render_sitting(frame, area, palette),
            Stage::Browse => {
                if let Some(t) = self.detail.clone() {
                    self.render_detail(frame, area, &t, palette);
                } else {
                    self.render_browse(frame, area, palette);
                }
            }
        }
    }

    fn render_dashboard(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let block = bordered("Review", Focus::Idle, palette);
        // No heatmap, though the payload carries one — a decided non-goal
        // (the scope record), not a gap to fill.
        let Some(d) = &self.dashboard else {
            let state = if let Some(f) = &self.failure {
                PanelState::Failed(f.clone())
            } else {
                PanelState::Loading
            };
            render_panel_state(frame, area, block, &state, palette);
            return;
        };

        let mut lines: Vec<Line> = Vec::new();
        let due = d.queue.len();

        if due == 0 {
            lines.push(Line::from(Span::styled(
                format!(
                    "Nothing due — you're all caught up {}",
                    Severity::Success.mark().text(palette)
                ),
                Style::default().fg(palette.notice_success()),
            )));
        } else {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{due} topic{} due", if due == 1 { "" } else { "s" }),
                    palette.emphasis(),
                ),
                Span::styled(
                    format!("  ·  ~{} min", d.est_minutes.max(0)),
                    palette.muted(),
                ),
            ]));
        }

        lines.push(Line::from(""));
        lines.push(stats_line(d, palette));
        lines.push(Line::from(""));

        if due > 0 {
            lines.push(Line::from(Span::styled(
                "QUEUE · urgency order",
                palette.emphasis(),
            )));
            let name_w = d
                .queue
                .iter()
                .map(|t| topic_name(t).chars().count())
                .max()
                .unwrap_or(10)
                .clamp(10, 28);
            for t in &d.queue {
                lines.push(queue_line(t, name_w, palette));
            }
        }

        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    fn render_sitting(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let block = bordered("Review · sitting", Focus::Idle, palette);

        if self.done {
            let lines = vec![
                Line::from(Span::styled(
                    format!(
                        "Sitting complete {}",
                        Severity::Success.mark().text(palette)
                    ),
                    Style::default()
                        .fg(palette.notice_success())
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    format!(
                        "You rated {} topic{}.",
                        self.rated,
                        if self.rated == 1 { "" } else { "s" }
                    ),
                    palette.muted(),
                )),
            ];
            frame.render_widget(Paragraph::new(lines).block(block), area);
            return;
        }

        let Some(t) = &self.current else {
            frame.render_widget(Paragraph::new("loading…").block(block), area);
            return;
        };

        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            topic_name(t),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        if let Some(dn) = &t.domain_name {
            lines.push(Line::from(Span::styled(dn.clone(), palette.muted())));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(context_line(t), palette.muted())));

        if !t.notes.is_empty() {
            lines.push(Line::from(""));
            for n in &t.notes {
                lines.push(Line::from(format!("• {}", n.title)));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "How well did you remember?",
            Style::default().add_modifier(Modifier::BOLD),
        )));
        lines.push(rating_hints_line(t, palette));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("{} rated this sitting", self.rated),
            palette.muted(),
        )));

        frame.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false }),
            area,
        );
    }

    fn render_browse(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let block = bordered(self.browse_title(), Focus::Idle, palette)
            .title_bottom(self.browse_status(palette).right_aligned());

        if self.topics.is_empty() {
            if let Some(f) = &self.failure {
                render_panel_state(frame, area, block, &PanelState::Failed(f.clone()), palette);
            } else if self.browse_loading {
                render_panel_state(frame, area, block, &PanelState::Loading, palette);
            } else if !self.search.is_empty() {
                frame.render_widget(
                    Paragraph::new(search::no_matches_line(&self.search.query, palette))
                        .block(block),
                    area,
                );
            } else {
                render_panel_state(
                    frame,
                    area,
                    block,
                    &PanelState::Empty {
                        hint: Some("No topics.".into()),
                    },
                    palette,
                );
            }
            return;
        }

        let rows: Vec<Row> = self
            .topics
            .iter()
            .map(|t| topic_row(t, &self.search.query, palette))
            .collect();
        let table = Table::new(
            rows,
            [
                Constraint::Min(16),    // topic
                Constraint::Length(18), // domain
                Constraint::Length(10), // state
                Constraint::Length(6),  // reviews
                Constraint::Length(8),  // interval
            ],
        )
        .header(Row::new(vec!["TOPIC", "DOMAIN", "STATE", "REV", "IVL"]).style(palette.emphasis()))
        .block(block)
        .row_highlight_style(palette.selection())
        .highlight_symbol(CHOICE_POINTER);
        frame.render_stateful_widget(table, area, &mut self.browse_state);
    }

    fn render_detail(&self, frame: &mut Frame, area: Rect, t: &Topic, palette: &Palette) {
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            topic_name(t),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        if let Some(dn) = &t.domain_name {
            lines.push(Line::from(Span::styled(dn.clone(), palette.muted())));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(context_line(t), palette.muted())));

        if !t.notes.is_empty() {
            lines.push(Line::from(""));
            for n in &t.notes {
                lines.push(Line::from(format!("• {}", n.title)));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("rate:", palette.muted())));
        lines.push(rating_hints_line(t, palette));

        frame.render_widget(
            Paragraph::new(lines)
                .block(bordered("Review · topic", Focus::Idle, palette))
                .wrap(Wrap { trim: false }),
            area,
        );
    }

    fn browse_title(&self) -> String {
        let sort = SORTS[self.sort_idx].1;
        search::title_with_query(&format!("Review · browse · {sort}"), &self.search)
    }

    fn browse_status(&self, palette: &Palette) -> Line<'static> {
        let total = if self.total > 0 {
            self.total
        } else {
            self.topics.len() as u32
        };
        let mut s = format!(
            " page {} of {} · {} total ",
            self.page.max(1),
            self.total_pages(),
            total
        );
        if self.browse_loading {
            s.push_str("· loading… ");
        }
        Line::from(Span::styled(s, palette.muted()))
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        let topic = || -> Option<Topic> {
            Some(
                serde_json::from_value(serde_json::json!({
                    "subdomain_id": 5, "domain_id": 1, "subdomain_name": "Consensus",
                    "domain_name": "distributed systems", "state": "due", "review_count": 3
                }))
                .unwrap(),
            )
        };
        let sitting = Review {
            stage: Stage::Sitting,
            current: topic(),
            ..Self::default()
        };
        let done = Review {
            stage: Stage::Sitting,
            done: true,
            ..Self::default()
        };
        let detail = Review {
            stage: Stage::Browse,
            detail: topic(),
            ..Self::default()
        };
        let mut search = Review {
            stage: Stage::Browse,
            ..Self::default()
        };
        search.search.open();
        vec![sitting, done, detail, search]
    }

    pub fn keys(&self) -> Keys {
        match self.stage {
            Stage::Dashboard => Keys::new()
                .act("enter", "start")
                .act("b", "browse")
                .act("r", "refresh")
                .act("h", "home"),
            Stage::Sitting if self.done => Keys::owned().always("esc", "done").quits(),
            Stage::Sitting => Keys::owned()
                .act("f", "forgot")
                .act("z", "fuzzy")
                .act("s", "solid")
                .act("i", "instant")
                .always("esc", "exit")
                .quits(),
            Stage::Browse if self.detail.is_some() => Keys::owned()
                .act("f/z/s/i", "rate")
                .always("esc", "close")
                .quits(),
            Stage::Browse if self.search.active => Keys::search(),
            Stage::Browse => {
                let keys = Keys::new()
                    .motion("j/k", "move")
                    .act("enter", "detail")
                    .act("s", "sort")
                    .motion("[/]", "page")
                    .act("/", "find");
                let keys = match self.search.is_empty() {
                    true => keys,
                    false => keys.motion("n/N", "match"),
                };
                keys.act("h", "back")
            }
        }
    }
}

fn stats_line(d: &Dashboard, palette: &Palette) -> Line<'static> {
    let s = &d.stats;
    let weeks = |n: i64| format!("{n} week{}", if n == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if s.current_streak > 0 {
        parts.push(format!("streak {}", weeks(s.current_streak)));
    }
    parts.push(format!("best {}", weeks(s.longest_streak)));
    parts.push(format!("{} this month", s.this_month));
    if let Some(avg) = s.avg_interval {
        parts.push(format!("avg {avg}d interval"));
    }
    Line::from(Span::styled(parts.join("  ·  "), palette.muted()))
}

fn queue_line(t: &Topic, name_w: usize, palette: &Palette) -> Line<'static> {
    let name = super::pad_or_truncate(&topic_name(t), name_w, palette);
    let domain = super::pad_or_truncate(&t.domain_name.clone().unwrap_or_default(), 18, palette);
    Line::from(vec![
        Span::styled(format!("{name}  "), Style::default()),
        Span::styled(format!("{domain}  "), palette.muted()),
        Span::styled(freshness(t), palette.muted()),
    ])
}

fn topic_row(t: &Topic, query: &str, palette: &Palette) -> Row<'static> {
    let iv = t.interval_days.map(|d| format!("{d}d")).unwrap_or_default();
    let title = Line::from(search::highlight(
        &topic_name(t),
        query,
        Style::default(),
        palette,
    ));
    Row::new(vec![
        Cell::from(title),
        Cell::from(t.domain_name.clone().unwrap_or_default()).style(palette.muted()),
        Cell::from(t.state.clone()).style(palette.muted()),
        Cell::from(format!("{}×", t.review_count)).style(palette.muted()),
        Cell::from(iv).style(palette.muted()),
    ])
}

fn rating_hints_line(t: &Topic, palette: &Palette) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (i, r) in [
        Rating::Forgot,
        Rating::Fuzzy,
        Rating::Solid,
        Rating::Instant,
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            format!(" {} ", r.key()),
            Style::default()
                .fg(palette.text_inverse())
                .bg(palette.accent()),
        ));
        spans.push(Span::raw(format!(" {}", r.as_str())));
        if let Some(days) = t.forecasts.get(r.as_str()) {
            spans.push(Span::styled(format!(" →{days}d"), palette.muted()));
        }
    }
    Line::from(spans)
}

fn context_line(t: &Topic) -> String {
    if t.review_count == 0 {
        return "new topic · not yet reviewed".to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(iv) = t.interval_days {
        parts.push(format!("interval {iv}d"));
    }
    parts.push(format!(
        "{} review{}",
        t.review_count,
        if t.review_count == 1 { "" } else { "s" }
    ));
    if let Some(ts) = t.last_reviewed_at {
        parts.push(format!("last {}", ts.strftime("%Y-%m-%d")));
    }
    parts.join("  ·  ")
}

fn freshness(t: &Topic) -> String {
    let mut parts = vec![t.state.clone(), format!("{}×", t.review_count)];
    if let Some(iv) = t.interval_days {
        parts.push(format!("{iv}d"));
    }
    parts.join(" · ")
}

fn topic_name(t: &Topic) -> String {
    t.subdomain_name
        .clone()
        .unwrap_or_else(|| format!("topic #{}", t.subdomain_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Environment};
    use crate::ui::theme::tests::on_screen;
    use crossterm::event::{KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::time::Duration;
    use tokio::sync::mpsc;
    use url::Url;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn setup() -> (Review, ApiClient, mpsc::UnboundedSender<Action>) {
        let config = Config::for_environment(Environment::Development);
        let api = ApiClient::with_token(config.api_url.clone(), "tok".into());
        let (tx, rx) = mpsc::unbounded_channel();
        Box::leak(Box::new(rx));
        (Review::default(), api, tx)
    }

    fn render(s: &mut Review) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        let mut t = Terminal::new(TestBackend::new(80, 20)).unwrap();
        t.draw(|f| s.render(f, f.area(), palette)).unwrap();
        t.backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    async fn feed(
        s: &mut Review,
        api: &ApiClient,
        tx: &mpsc::UnboundedSender<Action>,
        action: Action,
    ) {
        s.handle(action, api, tx).await;
    }

    fn topic(json: serde_json::Value) -> Topic {
        serde_json::from_value(json).unwrap()
    }

    fn dashboard(queue: Vec<Topic>) -> Dashboard {
        let mut d: Dashboard = serde_json::from_value(serde_json::json!({
            "stats": { "current_streak": 3, "longest_streak": 9, "this_month": 12, "avg_interval": 21 },
            "est_minutes": 5,
            "heatmap": { "max": 4, "weeks": [] },
            "queue": []
        }))
        .unwrap();
        d.queue = queue;
        d
    }

    /// A `Review` mid-sitting on `topic` (bypasses the dashboard entry step).
    fn sitting(topic: Topic) -> Review {
        Review {
            stage: Stage::Sitting,
            current: Some(topic),
            ..Default::default()
        }
    }

    fn queue_topics() -> Vec<Topic> {
        vec![
            topic(serde_json::json!({
                "subdomain_id": 5, "domain_id": 1, "subdomain_name": "Consensus",
                "domain_name": "distributed systems", "state": "due", "review_count": 3
            })),
            topic(serde_json::json!({
                "subdomain_id": 6, "domain_id": 2, "subdomain_name": "B-trees",
                "domain_name": "databases", "state": "due", "review_count": 5
            })),
        ]
    }

    // ---- rating keys ----

    #[test]
    fn rating_from_char_maps_the_four_keys() {
        assert_eq!(Rating::from_char('f'), Some(Rating::Forgot));
        assert_eq!(Rating::from_char('z'), Some(Rating::Fuzzy));
        assert_eq!(Rating::from_char('s'), Some(Rating::Solid));
        assert_eq!(Rating::from_char('i'), Some(Rating::Instant));
        assert_eq!(Rating::from_char('r'), None); // the global refresh key is free
        assert_eq!(Rating::from_char('x'), None);
    }

    #[test]
    fn rating_wire_values_match_the_api_contract() {
        assert_eq!(Rating::Forgot.as_str(), "forgot");
        assert_eq!(Rating::Fuzzy.as_str(), "fuzzy");
        assert_eq!(Rating::Solid.as_str(), "solid");
        assert_eq!(Rating::Instant.as_str(), "instant");
    }

    #[test]
    fn sitting_keys_dispatch_ratings_and_exit() {
        let mut s = sitting(queue_topics().remove(0));
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);

        assert!(matches!(
            s.intercept_key(press(KeyCode::Char('z'))),
            Some(Action::ReviewRate(Rating::Fuzzy))
        ));
        assert!(matches!(
            s.intercept_key(press(KeyCode::Char('s'))),
            Some(Action::ReviewRate(Rating::Solid))
        ));
        // A non-rating letter falls through so the global keymap keeps it.
        assert!(s.intercept_key(press(KeyCode::Char('q'))).is_none());
        // Esc exits the sitting cleanly.
        assert!(matches!(
            s.intercept_key(press(KeyCode::Esc)),
            Some(Action::ReviewExitSitting)
        ));
    }

    // ---- dashboard load ----

    #[tokio::test]
    async fn dashboard_loaded_sets_data_and_clears_loading() {
        let (mut s, api, tx) = setup();
        s.loading = true;
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewDashboardLoaded(Box::new(dashboard(queue_topics()))),
        )
        .await;
        assert!(!s.loading);
        let d = s.dashboard.as_ref().unwrap();
        assert_eq!(d.queue.len(), 2);
        assert_eq!(d.stats.current_streak, 3);
        assert_eq!(d.est_minutes, 5);
    }

    // ---- the sitting state machine ----

    #[tokio::test]
    async fn start_sitting_opens_at_the_queue_head() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewDashboardLoaded(Box::new(dashboard(queue_topics()))),
        )
        .await;
        feed(&mut s, &api, &tx, Action::ReviewStartSitting).await;
        assert_eq!(s.stage, Stage::Sitting);
        assert_eq!(s.current.as_ref().unwrap().subdomain_id, 5); // head
        assert_eq!(s.rated, 0);
        assert!(!s.done);
    }

    #[tokio::test]
    async fn start_sitting_with_empty_queue_stays_on_dashboard() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewDashboardLoaded(Box::new(dashboard(vec![]))),
        )
        .await;
        let note = s.handle(Action::ReviewStartSitting, &api, &tx).await;
        assert_eq!(s.stage, Stage::Dashboard);
        assert!(matches!(note, Some((Level::Info, _))));
    }

    #[tokio::test]
    async fn rate_advances_to_next_then_drains_to_done() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Sitting;
        s.current = Some(queue_topics().remove(0));

        // First rating: the server returns the next due topic → advance.
        let next = queue_topics().remove(1);
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewRated(Box::new(rate_result(Some(next)))),
        )
        .await;
        assert_eq!(s.rated, 1);
        assert!(!s.done);
        assert_eq!(s.current.as_ref().unwrap().subdomain_id, 6);

        // Second rating: no next topic → the queue is drained.
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewRated(Box::new(rate_result(None))),
        )
        .await;
        assert_eq!(s.rated, 2);
        assert!(s.done);
        assert!(s.current.is_none());
    }

    #[tokio::test]
    async fn exit_sitting_returns_to_dashboard() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Sitting;
        s.current = Some(queue_topics().remove(0));
        s.rated = 2;
        feed(&mut s, &api, &tx, Action::ReviewExitSitting).await;
        assert_eq!(s.stage, Stage::Dashboard);
        assert!(s.current.is_none());
        assert!(!s.done);
        assert!(s.loading, "the dashboard re-reads what was just rated");
    }

    fn rate_result(next: Option<Topic>) -> crate::api::RateResult {
        let mut r: crate::api::RateResult = serde_json::from_value(serde_json::json!({
            "topic": { "subdomain_id": 5, "domain_id": 1, "state": "fresh", "review_count": 4 },
            "next_topic": null
        }))
        .unwrap();
        r.next_topic = next;
        r
    }

    // ---- browse: pagination + sort ring ----

    fn browse_loaded(items: Vec<Topic>, page: u32, per_page: u32, total: u32) -> Action {
        Action::ReviewBrowseLoaded {
            items,
            page,
            per_page,
            total,
        }
    }

    #[tokio::test]
    async fn browse_loaded_sets_pagination_meta() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(queue_topics(), 2, 25, 60)).await;
        assert_eq!(s.page, 2);
        assert_eq!(s.per_page, 25);
        assert_eq!(s.total, 60);
        assert_eq!(s.total_pages(), 3); // ceil(60/25)
    }

    #[tokio::test]
    async fn browse_page_next_advances_then_clamps_at_last() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(queue_topics(), 1, 25, 60)).await; // 3 pages
        feed(&mut s, &api, &tx, Action::ReviewBrowsePageNext).await;
        assert_eq!(s.page, 2);
        feed(&mut s, &api, &tx, Action::ReviewBrowsePageNext).await;
        assert_eq!(s.page, 3);
        feed(&mut s, &api, &tx, Action::ReviewBrowsePageNext).await;
        assert_eq!(s.page, 3); // clamped
    }

    #[tokio::test]
    async fn browse_page_prev_clamps_at_one() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(queue_topics(), 1, 25, 60)).await;
        feed(&mut s, &api, &tx, Action::ReviewBrowsePagePrev).await;
        assert_eq!(s.page, 1);
    }

    #[tokio::test]
    async fn browse_sort_ring_walks_and_wraps_resetting_the_page() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        s.page = 3;
        assert_eq!(SORTS[s.sort_idx].0, "urgency");
        for expected in [
            "recent",
            "most_reviewed",
            "least_reviewed",
            "longest_interval",
            "az",
            "urgency",
        ] {
            feed(&mut s, &api, &tx, Action::ReviewBrowseCycleSort).await;
            assert_eq!(SORTS[s.sort_idx].0, expected);
        }
        assert_eq!(s.page, 1); // each cycle resets to the first page
    }

    #[tokio::test]
    async fn browse_search_builds_query_and_cancel_clears_it() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        s.search.open();
        for c in "btree".chars() {
            feed(&mut s, &api, &tx, Action::ReviewBrowseSearchInput(c)).await;
        }
        assert_eq!(s.search.query, "btree");
        feed(&mut s, &api, &tx, Action::ReviewBrowseSearchCancel).await;
        assert!(!s.search.active);
        assert!(s.search.is_empty());
    }

    #[tokio::test]
    async fn browse_open_then_close_detail_transitions() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(queue_topics(), 1, 25, 2)).await;
        s.browse_state.select(Some(0));
        feed(&mut s, &api, &tx, Action::ReviewBrowseOpenDetail).await;
        assert!(s.detail.is_some());
        assert_eq!(s.detail.as_ref().unwrap().subdomain_id, 5);
        feed(&mut s, &api, &tx, Action::ReviewBrowseCloseDetail).await;
        assert!(s.detail.is_none());
    }

    // ---- Tier-2 dashboard failure + browse match-stepping ----

    #[tokio::test]
    async fn a_dashboard_load_failure_renders_the_tier2_panel_not_a_blank() {
        let (mut s, api, tx) = setup();
        s.loading = true;
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewLoadFailed("identity.test → HTTP 500".into()),
        )
        .await;
        assert!(s.failure.is_some(), "the failure is recorded");
        assert!(s.dashboard.is_none(), "no dashboard invented on failure");
        let text = render(&mut s);
        assert!(
            text.contains(&format!(
                "{} couldn't load review",
                on_screen(Severity::Error.mark())
            )),
            "loud failure: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the reason: {text}");
    }

    fn rust_topics() -> Vec<Topic> {
        vec![
            topic(serde_json::json!({
                "subdomain_id": 1, "domain_id": 1, "subdomain_name": "Rust ownership",
                "state": "due", "review_count": 1
            })),
            topic(serde_json::json!({
                "subdomain_id": 2, "domain_id": 1, "subdomain_name": "Go routines",
                "state": "due", "review_count": 1
            })),
            topic(serde_json::json!({
                "subdomain_id": 3, "domain_id": 1, "subdomain_name": "Rust atomics",
                "state": "due", "review_count": 1
            })),
        ]
    }

    #[tokio::test]
    async fn browse_n_steps_between_matches_over_loaded_rows() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(rust_topics(), 1, 25, 3)).await;
        // A live query (as if `/rust` had been applied server-side and the
        // matching rows returned) — `n`/`N` step within the loaded set.
        s.search.query = "rust".into();
        s.browse_state.select(Some(0));
        feed(&mut s, &api, &tx, Action::ReviewBrowseMatchStep(1)).await;
        assert_eq!(s.browse_state.selected(), Some(2), "n jumps to next match");
        feed(&mut s, &api, &tx, Action::ReviewBrowseMatchStep(1)).await;
        assert_eq!(s.browse_state.selected(), Some(0), "n wraps to the first");
        feed(&mut s, &api, &tx, Action::ReviewBrowseMatchStep(-1)).await;
        assert_eq!(s.browse_state.selected(), Some(2), "N steps back with wrap");
    }

    #[tokio::test]
    async fn browse_empty_with_a_live_query_shows_the_no_matches_line() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        s.search.query = "zzz".into();
        // The server matched the query to nothing.
        feed(&mut s, &api, &tx, browse_loaded(vec![], 1, 25, 0)).await;
        let text = render(&mut s);
        assert!(
            text.contains("no other matches for \"zzz\""),
            "no-matches line: {text}"
        );
        assert!(
            !text.contains(on_screen(Severity::Error.mark())),
            "empty is never dressed up as a failure: {text}"
        );
    }

    // ---- the rate keystroke → server → advance path ----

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

    #[tokio::test]
    async fn rate_posts_the_selected_rating_and_yields_the_next_topic() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/review/topics/5/rate"))
            .and(body_json(serde_json::json!({ "rating": "solid" })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "topic": { "subdomain_id": 5, "domain_id": 1, "state": "fresh", "review_count": 4 },
                "next_topic": { "subdomain_id": 6, "domain_id": 2, "state": "due", "review_count": 5 }
            })))
            .mount(&server)
            .await;

        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = sitting(queue_topics().remove(0)); // subdomain_id 5

        s.handle(Action::ReviewRate(Rating::Solid), &api, &tx).await;
        assert!(s.rating_in_flight); // guarded until the result lands
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::ReviewRated(_))).await);
    }

    #[tokio::test]
    async fn a_second_rating_while_one_is_in_flight_is_dropped() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "topic": { "subdomain_id": 5, "domain_id": 1, "state": "fresh", "review_count": 4 }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = sitting(queue_topics().remove(0));
        s.handle(Action::ReviewRate(Rating::Solid), &api, &tx).await;
        s.handle(Action::ReviewRate(Rating::Forgot), &api, &tx)
            .await;
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::ReviewRated(_))).await);
    }

    #[tokio::test]
    async fn an_offline_rating_refuses_and_releases_the_guard() {
        let api = ApiClient::with_token(Url::parse("http://127.0.0.1:1/").unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = sitting(queue_topics().remove(0));
        s.handle(Action::ReviewRate(Rating::Solid), &api, &tx).await;
        assert!(
            recv_matching(&mut rx, |a| matches!(
                a,
                Action::Notify { level: Level::Error, text }
                    if text.contains("a rating needs the server")
            ))
            .await,
            "offline refuses with the way forward"
        );
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::ReviewRateFailed)).await);
        feed(&mut s, &api, &tx, Action::ReviewRateFailed).await;
        assert!(!s.rating_in_flight, "the topic can be rated again");
    }

    #[tokio::test]
    async fn a_401_from_the_dashboard_read_routes_to_reauth() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut s = Review::default();
        s.handle(Action::RefreshReview, &api, &tx).await;
        assert!(recv_matching(&mut rx, |a| matches!(a, Action::SessionExpired)).await);
    }

    // ---- dashboard read ----

    #[tokio::test]
    async fn the_dashboard_reads_the_due_count_minutes_streak_and_queue() {
        let (mut s, api, tx) = setup();
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewDashboardLoaded(Box::new(dashboard(queue_topics()))),
        )
        .await;
        let text = render(&mut s);
        assert!(text.contains("2 topics due"), "{text}");
        assert!(text.contains("~5 min"), "{text}");
        assert!(text.contains("streak 3 weeks"), "{text}");
        let at = |name: &str| text.find(name).unwrap_or_else(|| panic!("{name}: {text}"));
        assert!(
            at("Consensus") < at("B-trees"),
            "the queue keeps the server's urgency order: {text}"
        );
    }

    #[test]
    fn with_no_streak_running_only_the_best_one_is_shown() {
        let (mut s, _api, _tx) = setup();
        let mut d = dashboard(queue_topics());
        d.stats.current_streak = 0;
        s.dashboard = Some(d);
        let text = render(&mut s);
        assert!(!text.contains("streak"), "{text}");
        assert!(text.contains("best 9 weeks"), "{text}");
    }

    // ---- browse: detail, failures, query ----

    #[tokio::test]
    async fn the_browse_detail_takes_the_rating_keys() {
        let mut s = Review {
            stage: Stage::Browse,
            detail: Some(queue_topics().remove(0)),
            ..Default::default()
        };
        assert!(matches!(
            s.intercept_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE)),
            Some(Action::ReviewRate(Rating::Instant))
        ));
    }

    #[tokio::test]
    async fn a_one_off_rate_from_the_browse_detail_closes_it() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        s.detail = Some(queue_topics().remove(0));
        let out = s
            .handle(Action::ReviewRated(Box::new(rate_result(None))), &api, &tx)
            .await;
        assert!(matches!(out, Some((Level::Success, _))));
        assert!(s.detail.is_none());
        assert!(s.browse_loading, "the page re-reads the rated topic");
    }

    #[tokio::test]
    async fn a_browse_load_failure_names_topics_inline() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        let out = s
            .handle(
                Action::ReviewLoadFailed("identity.test → HTTP 500".into()),
                &api,
                &tx,
            )
            .await;
        assert!(
            out.is_none(),
            "reported once, in the panel — no notify tile"
        );
        let text = render(&mut s);
        assert!(
            text.contains(&format!(
                "{} couldn't load topics",
                on_screen(Severity::Error.mark())
            )),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_browse_failure_does_not_bleed_into_the_dashboard() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, Action::ReviewLoadFailed("boom".into())).await;
        feed(&mut s, &api, &tx, Action::ReviewOpenDashboard).await;
        assert!(s.failure.is_none());
    }

    #[tokio::test]
    async fn a_late_topic_record_never_reopens_a_closed_detail() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(
            &mut s,
            &api,
            &tx,
            Action::ReviewBrowseDetailLoaded(Box::new(queue_topics().remove(0))),
        )
        .await;
        assert!(s.detail.is_none());
    }

    #[tokio::test]
    async fn the_query_persists_across_pages_and_sorts() {
        let (mut s, api, tx) = setup();
        s.stage = Stage::Browse;
        feed(&mut s, &api, &tx, browse_loaded(queue_topics(), 1, 25, 60)).await;
        s.search.query = "raft".into();
        feed(&mut s, &api, &tx, Action::ReviewBrowsePageNext).await;
        feed(&mut s, &api, &tx, Action::ReviewBrowseCycleSort).await;
        assert_eq!(s.search.query, "raft");
    }

    #[test]
    fn n_is_claimed_and_advertised_only_while_a_browse_query_is_live() {
        let mut s = Review {
            stage: Stage::Browse,
            ..Default::default()
        };
        let n = || KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE);
        let hints = |s: &Review| -> String { s.keys().text() };
        assert!(s.intercept_key(n()).is_none());
        assert!(!hints(&s).contains("match"));
        s.search.query = "rust".into();
        assert!(matches!(
            s.intercept_key(n()),
            Some(Action::ReviewBrowseMatchStep(1))
        ));
        assert!(hints(&s).contains("match"));
    }

    #[test]
    fn rating_hints_show_the_interval_each_rating_would_set() {
        let palette = &crate::ui::theme::tests::coloured();
        let t = topic(serde_json::json!({
            "subdomain_id": 5, "domain_id": 1, "state": "due", "review_count": 3,
            "forecasts": { "solid": 21 }
        }));
        let text: String = rating_hints_line(&t, palette)
            .spans
            .iter()
            .map(|x| x.content.as_ref())
            .collect();
        assert!(text.contains("solid →21d"), "{text}");
    }
}
