//! Home — the daily loop's opening screen, rendered from one `GET /api/v1/today` read.

use std::time::Instant;

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, List, ListItem, Paragraph, Row, Table};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::{ApiClient, ApiError, BookStatus, Today};
use crate::app::action::Action;
use crate::app::screens::timer::live_elapsed;
use crate::messages;
use crate::ui::marks::{ItemState, TimerState, WorkState};
use crate::ui::panel::{render_panel_state, PanelFailure, PanelState};
use crate::ui::theme::Palette;
use crate::ui::widgets;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

#[derive(Default)]
pub struct Home {
    today: Option<Today>,
    /// When the current `today` snapshot arrived — the base `live_elapsed`
    /// ticks the lead band from between refreshes.
    loaded_at: Option<Instant>,
    loading: bool,
    /// From a separate `list_pending_tasks()` read: the `/today` aggregate
    /// carries no drafts count.
    inbox_pending: usize,
    inbox_expiring: bool,
    failure: Option<PanelFailure>,
}

impl Home {
    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.loading = true;
        spawn_load(api.clone(), tx.clone());
        spawn_inbox_count(api.clone(), tx.clone());
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::TodayLoaded(today) => {
                self.today = Some(*today);
                self.loaded_at = Some(Instant::now());
                self.loading = false;
                self.failure = None;
            }
            Action::HomeLoadFailed(reason) => {
                self.loading = false;
                self.failure = Some(PanelFailure {
                    headline: messages::load_failed("today"),
                    reason,
                    retry_key: "r",
                    cached: false,
                });
            }
            Action::HomeInboxLoaded { pending, expiring } => {
                self.inbox_pending = pending;
                self.inbox_expiring = expiring;
            }
            Action::RefreshHome => {
                self.loading = true;
                spawn_load(api.clone(), tx.clone());
                spawn_inbox_count(api.clone(), tx.clone());
            }
            _ => {}
        }
        None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let Some(today) = self.today.as_ref() else {
            let state = if let Some(f) = &self.failure {
                PanelState::Failed(f.clone())
            } else {
                PanelState::Loading
            };
            render_panel_state(
                frame,
                area,
                bordered("Home", Focus::Idle, palette),
                &state,
                palette,
            );
            return;
        };

        let plan_rows = if today.plan.items.is_empty() {
            2 // the two-line empty-plan invitation
        } else {
            today.plan.items.len() as u16
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),             // date line
                Constraint::Length(4),             // lead band: timer + pace fold
                Constraint::Length(plan_rows + 2), // today's plan (+ borders)
                Constraint::Length(2),             // stats strip (+ a spacer row)
                Constraint::Min(4),                // mid-chapter reading
            ])
            .split(area);

        self.render_header_row(frame, chunks[0], today, palette);
        self.render_lead(frame, chunks[1], today, palette);
        render_plan(frame, chunks[2], today, palette);
        render_stats(frame, chunks[3], today, palette);
        render_reading(frame, chunks[4], today, palette);
    }

    fn render_header_row(&self, frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
        if self.inbox_pending == 0 {
            render_date(frame, area, today, palette);
            return;
        }
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
            .split(area);
        let (waiting, style) = if self.inbox_expiring {
            (
                WorkState::WaitingUrgent.mark(),
                Style::default()
                    .fg(palette.notice_warning())
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            (WorkState::WaitingCalm.mark(), palette.muted())
        };
        let chip = Line::from(vec![
            Span::styled(format!("{} ", waiting.text(palette)), style),
            Span::styled(format!("inbox {}", self.inbox_pending), style),
            Span::styled("  i →", palette.emphasis()),
        ]);
        frame.render_widget(Paragraph::new(chip), cols[0]);
        render_date(frame, cols[1], today, palette);
    }

    fn render_lead(&self, frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
        let elapsed = live_elapsed(&today.timer, self.loaded_at);
        let timer_line = match widgets::timer_cell(&today.timer, elapsed, false, false, palette) {
            Some(spans) => Line::from(spans),
            None => Line::from(vec![
                Span::styled(
                    format!("{} ", TimerState::None.mark().text(palette)),
                    palette.muted(),
                ),
                Span::styled(
                    "no timer",
                    Style::default()
                        .fg(palette.text_secondary())
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
        };
        frame.render_widget(
            Paragraph::new(vec![timer_line, pace_line(today, palette)]).block(bordered(
                "",
                Focus::Idle,
                palette,
            )),
            area,
        );
    }
}

/// No meter here: the `/today` fold carries only `delta_minutes`, not the
/// fill/expected/target a meter needs — that lives on Progress.
fn pace_line(today: &Today, palette: &Palette) -> Line<'static> {
    match today.pace.as_ref() {
        None => Line::from(vec![
            Span::styled(
                format!("{} ", ItemState::Done.mark().text(palette)),
                Style::default().fg(palette.notice_success()),
            ),
            Span::styled(
                "This week · on pace",
                Style::default()
                    .fg(palette.notice_success())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("   nothing behind — the quiet state", palette.muted()),
        ]),
        Some(pace) => {
            let hours = pace.worst.delta_minutes as f64 / 60.0;
            Line::from(vec![
                Span::styled(format!("{:<10}", pace.worst.scope_name), palette.muted()),
                Span::styled(
                    format!(" behind {hours:.1}h "),
                    Style::default()
                        .fg(palette.text_inverse())
                        .bg(palette.notice_warning()),
                ),
                Span::styled(
                    format!("   worst of {} targets trailing", pace.behind_count),
                    palette.muted(),
                ),
                Span::styled("   g p → Progress", palette.emphasis()),
            ])
        }
    }
}

fn render_date(frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
    let d = today.date.day;
    let line = format!(
        "{} · {} {} · {}",
        title_case(&today.date.weekday),
        d.strftime("%b"),
        d.day(),
        today.date.week
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(line, palette.muted()))).alignment(Alignment::Right),
        area,
    );
}

fn render_plan(frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
    let plan = &today.plan;
    if plan.items.is_empty() {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Nothing planned for today."),
                Line::from(Span::styled(
                    "the day is open — space p plan it, or space t just start a timer",
                    palette.muted(),
                )),
            ])
            .alignment(Alignment::Center)
            .block(bordered("Today's plan", Focus::Idle, palette)),
            area,
        );
        return;
    }

    let done = plan.items.iter().filter(|i| i.state == "done").count();
    let live = plan.items.iter().filter(|i| i.state == "live").count();
    let logged: u32 = plan.items.iter().map(|i| i.logged_minutes).sum();
    let planned: u32 = plan.items.iter().map(|i| i.size_minutes).sum();
    let title = format!(
        "Today's plan · {done} done · {live} live · {} left · {logged}m logged / {planned}m planned",
        plan.left_count
    );

    let rows: Vec<Row> = plan
        .items
        .iter()
        .map(|it| {
            let (glyph, gcolor) = state_glyph(&it.state, palette);
            let title_cell = match it.moved_from.as_deref() {
                Some(from) => Cell::from(Line::from(vec![
                    Span::raw(it.title.clone()),
                    Span::styled(format!("  moved from {from}"), palette.muted()),
                ])),
                None => Cell::from(it.title.clone()),
            };
            let row = Row::new(vec![
                Cell::from(glyph).style(Style::default().fg(gcolor)),
                Cell::from(it.kind.clone().unwrap_or_default()).style(palette.muted()),
                title_cell,
                Cell::from(format!("{} / {}m", it.logged_minutes, it.size_minutes))
                    .style(palette.muted()),
            ]);
            if it.state == "live" {
                row.style(palette.selection())
            } else {
                row
            }
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(2),
            Constraint::Length(10),
            Constraint::Min(10),
            Constraint::Length(12),
        ],
    )
    .block(bordered(title, Focus::Idle, palette));
    frame.render_widget(table, area);
}

fn render_stats(frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let sep = Span::styled("   ·   ", palette.muted());
    let line = Line::from(vec![
        Span::styled("logged today  ", palette.muted()),
        Span::styled(fmt_minutes(today.totals.logged_minutes), bold),
        sep.clone(),
        Span::styled("review  ", palette.muted()),
        Span::styled(format!("{} due", today.review.due_count), bold),
        Span::styled(
            format!(" · {} stale", today.review.stale_count),
            Style::default().fg(palette.notice_warning()),
        ),
        Span::styled(
            format!(" · ~{}m", today.review.est_minutes),
            palette.muted(),
        ),
        Span::styled("  g r →", palette.emphasis()),
        sep,
        Span::styled("left to plan  ", palette.muted()),
        Span::styled(format!("{} items", today.plan.left_count), bold),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn render_reading(frame: &mut Frame, area: Rect, today: &Today, palette: &Palette) {
    let block = bordered(
        format!("Mid-chapter · {} books", today.reading.len()),
        Focus::Idle,
        palette,
    );
    if today.reading.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("No books in progress.", palette.muted())).block(block),
            area,
        );
        return;
    }

    let items: Vec<ListItem> = today
        .reading
        .iter()
        .map(|b| {
            let mut head = vec![
                widgets::status_pill(BookStatus::Reading, palette),
                Span::raw("  "),
                Span::styled(
                    b.title.clone(),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
            ];
            if let Some(author) = b.author.as_deref() {
                head.push(Span::styled(format!("  · {author}"), palette.muted()));
            }
            if let Some(ch) = b.next_chapter.as_ref() {
                head.push(Span::styled(
                    format!("    next ch.{} · {}", ch.number, ch.title),
                    palette.muted(),
                ));
            }

            let mut bar = widgets::progress_bar(b.progress_percent.unwrap_or(0.0), 30, palette);
            if let Some(total) = b.chapters_total {
                let read = b
                    .next_chapter
                    .as_ref()
                    .map(|c| c.number.saturating_sub(1))
                    .unwrap_or(total);
                bar.spans.push(Span::styled(
                    format!("   ·   {read} / {total} ch"),
                    palette.muted(),
                ));
            }

            ListItem::new(vec![Line::from(head), bar, Line::from("")])
        })
        .collect();
    frame.render_widget(List::new(items).block(block), area);
}

fn state_glyph(state: &str, palette: &Palette) -> (&'static str, Color) {
    let plan = |state: ItemState| (state.mark().text(palette), state.mark().colour(palette));
    match state {
        "done" => plan(ItemState::Done),
        "live" => plan(ItemState::Live),
        "left" => ("·", palette.notice_warning()),
        _ => plan(ItemState::Todo),
    }
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn fmt_minutes(minutes: u32) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

fn spawn_load(api: ApiClient, tx: UnboundedSender<Action>) {
    tokio::spawn(async move {
        match api.today().await {
            Ok(today) => {
                let _ = tx.send(Action::TodayLoaded(Box::new(today)));
            }
            Err(ApiError::Unauthorized) => {
                let _ = tx.send(Action::SessionExpired);
            }
            Err(e) => {
                let _ = tx.send(Action::HomeLoadFailed(messages::fail_reason(
                    api.host(),
                    &e,
                )));
            }
        }
    });
}

fn spawn_inbox_count(api: ApiClient, tx: UnboundedSender<Action>) {
    tokio::spawn(async move {
        if let Ok(tasks) = api.list_pending_tasks().await {
            let expiring = tasks.iter().any(super::inbox::is_expiring_soon);
            let _ = tx.send(Action::HomeInboxLoaded {
                pending: tasks.len(),
                expiring,
            });
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui::marks::Severity;
    use crate::ui::theme::tests::on_screen;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use tokio::sync::mpsc;

    fn deps() -> (ApiClient, mpsc::UnboundedSender<Action>) {
        let api = ApiClient::with_token(url::Url::parse("http://localhost").unwrap(), "tok".into());
        let (tx, _rx) = mpsc::unbounded_channel();
        (api, tx)
    }

    pub(crate) fn today(json: serde_json::Value) -> Today {
        serde_json::from_value(json).unwrap()
    }

    fn render_home(home: &mut Home) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal
            .draw(|f| {
                let area = f.area();
                home.render(f, area, palette);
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

    pub(crate) fn full() -> serde_json::Value {
        serde_json::json!({
            "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
            "timer": { "running": true, "bound": true,
                       "label": "Raft leader election", "elapsed_seconds": 1453 },
            "pace": null,
            "plan": { "items": [
                { "id":1, "title":"Designing Data-Intensive Apps", "state":"done",
                  "kind":"read", "size_minutes":45, "logged_minutes":45 },
                { "id":2, "title":"Raft leader election", "state":"live",
                  "kind":"build", "size_minutes":120, "logged_minutes":34 },
                { "id":3, "title":"Spaced-rep drills", "state":"left",
                  "kind":"review", "size_minutes":25, "logged_minutes":0, "moved_from":"Sun" }
            ], "left_count": 2 },
            "totals": { "logged_minutes": 95 },
            "review": { "due_count": 4, "stale_count": 1, "est_minutes": 25 },
            "reading": [
                { "id":10, "title":"Designing Data-Intensive Applications", "author":"Kleppmann",
                  "progress_percent":42, "chapters_total":12,
                  "next_chapter": { "number":7, "title":"Transactions" } }
            ]
        })
    }

    #[tokio::test]
    async fn today_loaded_populates_and_renders_the_enriched_home() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(Action::TodayLoaded(Box::new(today(full()))), &api, &tx)
            .await;

        assert!(home.today.is_some());
        let text = render_home(&mut home);

        assert!(text.contains("Raft leader election"), "lead band: {text}");
        assert!(text.contains("Today's plan"), "{text}");
        assert!(text.contains("1 done"), "counts: {text}");
        assert!(text.contains("1 live"), "counts: {text}");
        assert!(text.contains("moved from Sun"), "carry-over: {text}");
        assert!(text.contains("logged today"), "stats: {text}");
        assert!(text.contains("4 due"), "review: {text}");
        assert!(text.contains("Mid-chapter"), "{text}");
        assert!(text.contains("Transactions"), "next chapter: {text}");
        assert!(text.contains("on pace"), "on-pace fold: {text}");
        assert!(
            !text.contains("targets trailing"),
            "no behind chip when on pace: {text}"
        );
    }

    #[tokio::test]
    async fn behind_pace_folds_to_the_worst_target_chip() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::TodayLoaded(Box::new(today(serde_json::json!({
                "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
                "timer": { "running": true, "bound": true, "label": "Raft", "elapsed_seconds": 1453 },
                "pace": { "behind_count": 2, "worst": {
                    "target_id": 42, "axis": "domain", "scope_value": 7,
                    "scope_name": "systems", "delta_minutes": 108
                } }
            })))),
            &api,
            &tx,
        )
        .await;

        let text = render_home(&mut home);
        assert!(text.contains("systems"), "scope: {text}");
        assert!(text.contains("behind 1.8h"), "warn chip: {text}");
        assert!(
            text.contains("2 targets trailing"),
            "trailing count: {text}"
        );
        assert!(
            !text.contains("on pace"),
            "no calm line when behind: {text}"
        );
    }

    #[tokio::test]
    async fn a_failed_today_read_renders_the_tier2_panel_not_a_blank() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::HomeLoadFailed("identity.test → HTTP 500".into()),
            &api,
            &tx,
        )
        .await;
        assert!(home.today.is_none(), "no aggregate invented on failure");
        let text = render_home(&mut home);
        assert!(
            text.contains(&format!(
                "{} couldn't load today",
                on_screen(Severity::Error.mark())
            )),
            "loud failure: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the reason: {text}");
    }

    #[tokio::test]
    async fn a_successful_load_clears_a_prior_failure() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(Action::HomeLoadFailed("boom".into()), &api, &tx)
            .await;
        home.handle(Action::TodayLoaded(Box::new(today(full()))), &api, &tx)
            .await;
        assert!(
            home.failure.is_none(),
            "a good read clears the Tier-2 failure"
        );
        assert!(!render_home(&mut home).contains(on_screen(Severity::Error.mark())));
    }

    #[tokio::test]
    async fn ambient_inbox_chip_shows_the_pending_count_and_hides_at_zero() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(Action::TodayLoaded(Box::new(today(full()))), &api, &tx)
            .await;

        assert!(
            !render_home(&mut home).contains("inbox 3"),
            "chip hidden at zero"
        );

        home.handle(
            Action::HomeInboxLoaded {
                pending: 3,
                expiring: false,
            },
            &api,
            &tx,
        )
        .await;
        let text = render_home(&mut home);
        assert!(text.contains("inbox 3"), "ambient chip: {text}");
        assert!(text.contains("i →"), "triage affordance: {text}");
    }

    #[tokio::test]
    async fn empty_plan_and_idle_timer_render_the_calm_states() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::TodayLoaded(Box::new(today(serde_json::json!({
                "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
                "timer": { "running": false },
                "pace": null
            })))),
            &api,
            &tx,
        )
        .await;

        let text = render_home(&mut home);
        assert!(text.contains("no timer"), "idle band: {text}");
        assert!(
            text.contains("Nothing planned for today"),
            "empty plan: {text}"
        );
    }

    #[tokio::test]
    async fn an_unplanned_session_still_counts_as_logged_today_under_an_empty_plan() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::TodayLoaded(Box::new(today(serde_json::json!({
                "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
                "timer": { "running": false },
                "pace": null,
                "plan": { "items": [], "left_count": 0 },
                "totals": { "logged_minutes": 50 }
            })))),
            &api,
            &tx,
        )
        .await;

        let text = render_home(&mut home);
        assert!(
            text.contains("Nothing planned for today"),
            "the calm invitation: {text}"
        );
        assert!(
            text.contains("logged today  50m"),
            "totals.logged_minutes is plan-agnostic: {text}"
        );
    }

    #[tokio::test]
    async fn a_draft_near_expiry_escalates_the_inbox_chip() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(Action::TodayLoaded(Box::new(today(full()))), &api, &tx)
            .await;

        home.handle(
            Action::HomeInboxLoaded {
                pending: 2,
                expiring: false,
            },
            &api,
            &tx,
        )
        .await;
        let calm = render_home(&mut home);
        assert!(
            calm.contains(&format!(
                "{} inbox 2",
                on_screen(WorkState::WaitingCalm.mark())
            )),
            "muted chip: {calm}"
        );

        home.handle(
            Action::HomeInboxLoaded {
                pending: 2,
                expiring: true,
            },
            &api,
            &tx,
        )
        .await;
        let escalated = render_home(&mut home);
        assert!(
            escalated.contains(&format!(
                "{} inbox 2",
                on_screen(WorkState::WaitingUrgent.mark())
            )),
            "escalated chip: {escalated}"
        );
        assert!(
            !escalated.contains(on_screen(WorkState::WaitingCalm.mark())),
            "one glyph at a time: {escalated}"
        );
    }

    #[tokio::test]
    async fn a_failed_inbox_count_read_stays_silent() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/automations/tasks/pending"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;
        let api = ApiClient::with_token(url::Url::parse(&server.uri()).unwrap(), "tok".into());
        let (tx, mut rx) = mpsc::unbounded_channel();

        spawn_inbox_count(api, tx);
        let next = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("the spawned read finishes");
        assert!(
            next.is_none(),
            "no action — neither a count nor a notify tile: {:?}",
            next.map(|a| format!("{a:?}"))
        );
    }

    #[tokio::test]
    async fn the_reading_panel_counts_chapters_read_from_the_next_unread() {
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::TodayLoaded(Box::new(today(serde_json::json!({
                "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
                "timer": { "running": false },
                "reading": [
                    { "id":10, "title":"Mid book", "chapters_total":12,
                      "next_chapter": { "number":7, "title":"Transactions" } },
                    { "id":11, "title":"Finished book", "chapters_total":9 }
                ]
            })))),
            &api,
            &tx,
        )
        .await;

        let text = render_home(&mut home);
        assert!(text.contains("6 / 12 ch"), "next unread is ch.7: {text}");
        assert!(
            text.contains("9 / 9 ch"),
            "no next chapter reads all: {text}"
        );
    }

    #[tokio::test]
    async fn the_lead_band_is_the_header_timer_cell_not_a_second_face() {
        let palette = &crate::ui::theme::tests::coloured();
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(Action::TodayLoaded(Box::new(today(full()))), &api, &tx)
            .await;
        let t = home.today.as_ref().unwrap();
        let cell: String = widgets::timer_cell(
            &t.timer,
            live_elapsed(&t.timer, home.loaded_at),
            false,
            false,
            palette,
        )
        .expect("a running timer has a cell")
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        let text = render_home(&mut home);
        assert!(text.contains(&cell), "cell {cell:?} verbatim in: {text}");
    }

    #[tokio::test]
    async fn each_plan_state_wears_its_glyph() {
        let palette = &crate::ui::theme::tests::coloured();
        let (api, tx) = deps();
        let mut home = Home::default();
        home.handle(
            Action::TodayLoaded(Box::new(today(serde_json::json!({
                "date": { "day": "2026-07-06", "weekday": "mon", "week": "2026-W28" },
                "timer": { "running": false },
                "plan": { "items": [
                    { "id":1, "title":"alpha", "state":"done" },
                    { "id":2, "title":"bravo", "state":"live" },
                    { "id":3, "title":"charlie", "state":"left" },
                    { "id":4, "title":"delta", "state":"planned" }
                ], "left_count": 1 }
            })))),
            &api,
            &tx,
        )
        .await;
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal
            .draw(|f| home.render(f, f.area(), palette))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        let rows: Vec<String> = (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        for (glyph, title) in [
            (on_screen(Severity::Success.mark()), "alpha"),
            (on_screen(TimerState::Running.mark()), "bravo"),
            ("·", "charlie"),
            (on_screen(TimerState::Break.mark()), "delta"),
        ] {
            let row = rows
                .iter()
                .find(|r| r.contains(title))
                .unwrap_or_else(|| panic!("no row for {title}"));
            assert!(row.contains(glyph), "{title} wears {glyph}: {row}");
        }
    }
}
