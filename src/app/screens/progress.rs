//! Progress screen — the week's targets as pace meters, and the target verbs.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::ToSpan;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;
use tokio::sync::mpsc::UnboundedSender;

use crate::api::{
    codes, ApiClient, ApiError, Domain, PaceState, Progress as ProgressData, ProgressReading,
    TargetCreate, TargetScope,
};
use crate::app::action::Action;
use crate::app::footer::Keys;
use crate::messages;
use crate::queue::WriteOutcome;
use crate::ui::marks::{QueueState, CHOICE_POINTER, CURSOR};
use crate::ui::panel::{render_panel_state, PanelFailure, PanelState};
use crate::ui::picker::{Picker, PickerItem};
use crate::ui::theme::Palette;
use crate::ui::widgets;
use cli_ui::Level;
use cli_ui::{bordered, Focus};
use cli_ui::{Styles, Theme};

use super::{notify_seam_error, open_queued, QueuePaths};

const TARGET_MOVED_ON: &str = "this target moved on — re-fetching the live pace";

const BAR_WIDTH: usize = 10;

/// Mirrors the server's activity kind and intent enums — fixed, so the declare
/// picker offers them without a call (domains are fetched).
const KINDS: &[&str] = &[
    "deep_work",
    "reading",
    "coding",
    "lecture",
    "review",
    "pairing",
    "other",
];
const INTENTS: &[&str] = &["implement", "challenge", "follow", "study"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Facet {
    #[default]
    Kind,
    Domain,
    Intent,
}

impl Facet {
    fn next(self) -> Self {
        match self {
            Self::Kind => Self::Domain,
            Self::Domain => Self::Intent,
            Self::Intent => Self::Kind,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Kind => "by kind",
            Self::Domain => "by domain",
            Self::Intent => "by intent",
        }
    }
}

enum Declare {
    Loading,
    Scope(Picker<TargetScope>),
    Hours {
        scope: TargetScope,
        label: String,
        buf: String,
        picker: Picker<TargetScope>,
    },
}

#[derive(Default)]
pub struct Progress {
    data: Option<ProgressData>,
    /// Weeks relative to the current week: 0 = this week, -1 = last week.
    offset: i32,
    loading: bool,
    failure: Option<PanelFailure>,
    selected: usize,
    edit: Option<String>,
    retire_armed: Option<i64>,
    declare: Option<Declare>,
    fold: Facet,
    /// Offline declares awaiting replay — only their render; the queue is the
    /// ledger.
    provisional: Vec<String>,
    /// `None` = the shared XDG queue; tests inject a scratch dir.
    queue_paths: QueuePaths,
}

impl Progress {
    pub fn on_enter(&mut self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        self.loading = true;
        self.fetch(api, tx);
    }

    pub fn intercept_key(&mut self, key: KeyEvent) -> Option<Action> {
        if self.declare.is_some() {
            return Some(Action::ProgressDeclareKey(key));
        }
        self.edit.as_ref()?;
        match key.code {
            KeyCode::Esc => Some(Action::ProgressAdjustCancel),
            KeyCode::Enter => Some(Action::ProgressAdjustSubmit),
            KeyCode::Backspace => Some(Action::ProgressAdjustBackspace),
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' => {
                Some(Action::ProgressAdjustInput(c))
            }
            _ => None,
        }
    }

    fn scope_picker(domains: &[Domain]) -> Picker<TargetScope> {
        let mut items = Vec::new();
        for d in domains {
            items.push(PickerItem::new(
                format!("domain · {}", d.name),
                TargetScope::Domain(d.id),
            ));
        }
        for k in KINDS {
            items.push(PickerItem::new(
                format!("kind · {k}"),
                TargetScope::Kind((*k).to_string()),
            ));
        }
        for i in INTENTS {
            items.push(PickerItem::new(
                format!("intent · {i}"),
                TargetScope::Intent((*i).to_string()),
            ));
        }
        Picker::new("declare a target — pick a scope", items)
    }

    fn selected_target(&self) -> Option<&ProgressReading> {
        self.data.as_ref()?.targets.get(self.selected)
    }

    fn fetch(&self, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let api = api.clone();
        let tx = tx.clone();
        let week = super::week_param(self.offset);
        tokio::spawn(async move {
            match api.get_progress(week.as_deref()).await {
                Ok(progress) => {
                    let _ = tx.send(Action::ProgressLoaded(Box::new(progress)));
                }
                Err(ApiError::Unauthorized) => {
                    let _ = tx.send(Action::SessionExpired);
                }
                Err(e) => {
                    let _ = tx.send(Action::ProgressLoadFailed(messages::fail_reason(
                        api.host(),
                        &e,
                    )));
                }
            }
        });
    }

    pub async fn handle(
        &mut self,
        action: Action,
        api: &ApiClient,
        tx: &UnboundedSender<Action>,
    ) -> Option<(Level, String)> {
        match action {
            Action::ProgressLoaded(progress) => {
                self.data = Some(*progress);
                self.loading = false;
                self.failure = None;
                let n = self.data.as_ref().map_or(0, |d| d.targets.len());
                self.selected = self.selected.min(n.saturating_sub(1));
                self.retire_armed = None;
                self.provisional.clear();
            }
            Action::ProgressLoadFailed(reason) => {
                self.loading = false;
                self.failure = Some(PanelFailure {
                    headline: messages::load_failed("progress"),
                    reason,
                    retry_key: "r",
                    cached: false,
                });
            }
            Action::ProgressWeekStep(delta) => {
                self.offset += delta;
                self.loading = true;
                self.provisional.clear();
                self.fetch(api, tx);
            }
            Action::ProgressWeekReset => {
                if self.offset != 0 {
                    self.offset = 0;
                    self.loading = true;
                    self.provisional.clear();
                    self.fetch(api, tx);
                }
            }
            Action::RefreshProgress => {
                self.loading = true;
                self.fetch(api, tx);
            }
            Action::ProgressFoldCycle => self.fold = self.fold.next(),
            Action::ProgressSelectMove(delta) => {
                if let Some(data) = &self.data {
                    let n = data.targets.len() as i32;
                    if n > 0 {
                        self.selected = (self.selected as i32 + delta).clamp(0, n - 1) as usize;
                    }
                }
                self.retire_armed = None;
            }
            Action::ProgressAdjustBegin => {
                if let Some(r) = self.selected_target() {
                    self.edit = Some(fmt_hours(r.target.hours_per_week));
                }
                self.retire_armed = None;
            }
            Action::ProgressAdjustInput(c) => {
                if let Some(b) = self.edit.as_mut() {
                    b.push(c);
                }
            }
            Action::ProgressAdjustBackspace => {
                if let Some(b) = self.edit.as_mut() {
                    b.pop();
                }
            }
            Action::ProgressAdjustCancel => self.edit = None,
            Action::ProgressAdjustSubmit => {
                let parsed = self
                    .edit
                    .as_deref()
                    .and_then(|b| b.trim().parse::<f64>().ok());
                let id = self.selected_target().map(|r| r.target.id);
                self.edit = None;
                match (id, parsed) {
                    (Some(id), Some(hours)) if hours > 0.0 => {
                        spawn_adjust_target(api, tx, self.queue_paths.clone(), id, hours);
                    }
                    (Some(_), _) => {
                        return Some((Level::Warning, "enter a positive number of hours".into()));
                    }
                    _ => {}
                }
            }
            Action::ProgressRetire => {
                let id = self.selected_target().map(|r| r.target.id)?;
                if self.retire_armed == Some(id) {
                    self.retire_armed = None;
                    spawn_retire_target(api, tx, self.queue_paths.clone(), id);
                } else {
                    self.retire_armed = Some(id);
                    return Some((
                        Level::Warning,
                        "press x again to retire this target (history is kept)".into(),
                    ));
                }
            }
            Action::ProgressDeclareBegin => {
                if self.declare.is_none() && self.edit.is_none() {
                    self.declare = Some(Declare::Loading);
                    self.retire_armed = None;
                    let api = api.clone();
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let domains = api.list_domains().await.unwrap_or_default();
                        let _ = tx.send(Action::ProgressDeclareReady(domains));
                    });
                }
            }
            Action::ProgressDeclareReady(domains) => {
                if matches!(self.declare, Some(Declare::Loading)) {
                    self.declare = Some(Declare::Scope(Self::scope_picker(&domains)));
                }
            }
            Action::ProgressDeclareKey(key) => self.declare_key(key, api, tx),
            Action::ProgressDeclareQueued(desc) => self.provisional.push(desc),
            _ => {}
        }
        None
    }

    /// Takes the state by value so a stage transition can move the picker into
    /// (and back out of) the hours step; every continuing arm puts it back.
    fn declare_key(&mut self, key: KeyEvent, api: &ApiClient, tx: &UnboundedSender<Action>) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let Some(state) = self.declare.take() else {
            return;
        };
        match state {
            Declare::Loading => {
                if key.code != KeyCode::Esc {
                    self.declare = Some(Declare::Loading); // Esc: taken → cancelled
                }
            }
            Declare::Scope(mut picker) => match key.code {
                KeyCode::Esc => {} // taken → cancelled
                KeyCode::Enter => {
                    let choice = picker
                        .selected()
                        .cloned()
                        .zip(picker.selected_label().map(str::to_string));
                    self.declare = Some(match choice {
                        Some((scope, label)) => Declare::Hours {
                            scope,
                            label,
                            buf: String::new(),
                            picker,
                        },
                        None => Declare::Scope(picker),
                    });
                }
                code => {
                    match code {
                        KeyCode::Backspace => picker.backspace(),
                        KeyCode::Down => picker.move_cursor(1),
                        KeyCode::Up => picker.move_cursor(-1),
                        KeyCode::Char('n') if ctrl => picker.move_cursor(1),
                        KeyCode::Char('p') if ctrl => picker.move_cursor(-1),
                        KeyCode::Char(c) if !ctrl => picker.input(c),
                        _ => {}
                    }
                    self.declare = Some(Declare::Scope(picker));
                }
            },
            Declare::Hours {
                scope,
                label,
                mut buf,
                picker,
            } => match key.code {
                KeyCode::Esc => self.declare = Some(Declare::Scope(picker)),
                KeyCode::Enter if matches!(buf.trim().parse::<f64>(), Ok(h) if h > 0.0) => {
                    let hours = buf.trim().parse::<f64>().expect("guard just parsed it");
                    let create = TargetCreate {
                        scope,
                        hours_per_week: hours,
                    };
                    let scope_name = label.rsplit(" · ").next().unwrap_or(&label).to_lowercase();
                    let desc = format!("{scope_name} · {}h/wk", fmt_hours(hours));
                    spawn_declare_target(api, tx, self.queue_paths.clone(), create, desc);
                    // done → closed
                }
                code => {
                    match code {
                        KeyCode::Backspace => {
                            buf.pop();
                        }
                        KeyCode::Char(c) if c.is_ascii_digit() || c == '.' => buf.push(c),
                        // Invalid hours on Enter: keep the prompt open.
                        _ => {}
                    }
                    self.declare = Some(Declare::Hours {
                        scope,
                        label,
                        buf,
                        picker,
                    });
                }
            },
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let block = bordered("Progress · engineer pace", Focus::Idle, palette);

        let Some(data) = &self.data else {
            let state = if let Some(f) = &self.failure {
                PanelState::Failed(f.clone())
            } else {
                PanelState::Loading
            };
            render_panel_state(frame, area, block, &state, palette);
            return;
        };

        let mut lines: Vec<Line> = Vec::new();
        lines.push(week_header(data, palette));
        lines.push(Line::from(""));

        if data.targets.is_empty() {
            lines.push(Line::from(Span::styled(
                "No weekly targets yet.",
                palette.muted(),
            )));
            lines.push(Line::from(vec![
                Span::styled("Press ", palette.muted()),
                Span::styled("n", Style::default().fg(palette.accent())),
                Span::styled(
                    " to declare a weekly intent — a promise you keep from the terminal.",
                    palette.muted(),
                ),
            ]));
            lines.push(Line::from(Span::styled(
                "or headless: engineer target declare systems --hours 6",
                palette.muted(),
            )));
        } else {
            let label_w = data
                .targets
                .iter()
                .map(|r| r.target.scope.name().chars().count())
                .max()
                .unwrap_or(6)
                .clamp(6, 20);
            for (i, reading) in data.targets.iter().enumerate() {
                let is_sel = i == self.selected;
                lines.push(meter_line(reading, label_w, is_sel, palette));
                if is_sel {
                    if let Some(buf) = &self.edit {
                        lines.push(edit_line(reading, buf, palette));
                    } else if self.retire_armed == Some(reading.target.id) {
                        lines.push(Line::from(Span::styled(
                            "  retire this target? press x again — history is kept",
                            Style::default().fg(palette.notice_warning()),
                        )));
                    }
                }
            }
        }

        for desc in &self.provisional {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {} ", QueueState::Queued.mark().text(palette)),
                    Style::default().fg(QueueState::Queued.mark().colour(palette)),
                ),
                Span::raw(desc.clone()),
                Span::styled("  queued", palette.muted()),
            ]));
        }

        lines.push(Line::from(""));
        lines.push(behind_footer(data, palette));

        if !data.targets.is_empty() || !data.kind_mix.is_empty() {
            lines.push(fold_line(data, self.fold, palette));
        }
        if data.totals.thin {
            lines.push(Line::from(Span::styled(
                "week is thin (< 3 activities) — too sparse to read a trend",
                palette.muted(),
            )));
        }

        frame.render_widget(Paragraph::new(lines).block(block), area);

        match &self.declare {
            Some(Declare::Loading) => declare_overlay(
                frame,
                area,
                "declare a target",
                Span::styled("loading domains…", palette.muted()),
                palette,
            ),
            Some(Declare::Scope(picker)) => picker.render(frame, area, palette),
            Some(Declare::Hours { label, buf, .. }) => declare_overlay(
                frame,
                area,
                "declare a target — hours",
                Span::from(format!("{label}  →  {buf}{CURSOR} h/wk")),
                palette,
            ),
            None => {}
        }
    }

    /// Every state in which a field, a picker or a prompt owns the keyboard.
    #[cfg(test)]
    pub(crate) fn owned_states() -> Vec<Self> {
        let declare = Progress {
            declare: Some(Declare::Loading),
            ..Self::default()
        };
        let scope = Progress {
            declare: Some(Declare::Scope(Self::scope_picker(&[]))),
            ..Self::default()
        };
        let adjust = Progress {
            edit: Some(String::new()),
            ..Self::default()
        };
        vec![declare, scope, adjust]
    }

    pub fn keys(&self) -> Keys {
        if let Some(d) = &self.declare {
            return match d {
                Declare::Scope(_) => Keys::owned()
                    .motion("^n/^p", "move")
                    .act("enter", "pick")
                    .always("esc", "cancel"),
                _ => Keys::owned().act("enter", "declare").always("esc", "back"),
            };
        }
        if self.edit.is_some() {
            return Keys::owned()
                .act("enter", "save")
                .always("esc", "cancel")
                .quits();
        }
        Keys::new()
            .motion("j/k", "select")
            .act("n", "new")
            .act("e", "adjust")
            .act("x", "retire")
            .act("tab", "where it went")
            .act("[", "prev wk")
            .act("]", "next wk")
            .act("t", "this wk")
            .act("a", "audit")
            .act("h", "home")
    }
}

fn spawn_declare_target(
    api: &ApiClient,
    tx: &UnboundedSender<Action>,
    paths: QueuePaths,
    create: TargetCreate,
    desc: String,
) {
    let (api, tx) = (api.clone(), tx.clone());
    tokio::spawn(async move {
        let queued = match open_queued(&api, &paths) {
            Ok(q) => q,
            Err(e) => return notify_seam_error(&tx, "declare failed", e),
        };
        match queued.create_target(&create).await {
            Ok(WriteOutcome::Confirmed(t)) => {
                let _ = tx.send(Action::Notify {
                    level: Level::Success,
                    text: format!(
                        "declared {} · {}h/wk",
                        t.scope.name(),
                        fmt_hours(t.hours_per_week)
                    ),
                });
                let _ = tx.send(Action::RefreshProgress);
            }
            Ok(WriteOutcome::Provisional(_)) => {
                let _ = tx.send(Action::ProgressDeclareQueued(desc));
                let _ = tx.send(Action::Notify {
                    level: Level::Info,
                    text: "declared · queued (offline) — will sync".into(),
                });
            }
            Err(e) => notify_target_write_error(&tx, "declare failed", e),
        }
    });
}

/// Refetches rather than patching in place: the live row's id may differ from
/// `id`, since an adjust can mint a successor version.
fn spawn_adjust_target(
    api: &ApiClient,
    tx: &UnboundedSender<Action>,
    paths: QueuePaths,
    id: i64,
    hours: f64,
) {
    let (api, tx) = (api.clone(), tx.clone());
    tokio::spawn(async move {
        let queued = match open_queued(&api, &paths) {
            Ok(q) => q,
            Err(e) => return notify_seam_error(&tx, "adjust failed", e),
        };
        match queued.adjust_target(id, hours).await {
            Ok(WriteOutcome::Confirmed(t)) => {
                let _ = tx.send(Action::Notify {
                    level: Level::Success,
                    text: format!("target → {}h/wk", fmt_hours(t.hours_per_week)),
                });
                let _ = tx.send(Action::RefreshProgress);
            }
            Ok(WriteOutcome::Provisional(_)) => {
                let _ = tx.send(Action::Notify {
                    level: Level::Info,
                    text: "adjusted · queued (offline) — will sync".into(),
                });
            }
            Err(e) => notify_target_write_error(&tx, "adjust failed", e),
        }
    });
}

fn spawn_retire_target(api: &ApiClient, tx: &UnboundedSender<Action>, paths: QueuePaths, id: i64) {
    let (api, tx) = (api.clone(), tx.clone());
    tokio::spawn(async move {
        let queued = match open_queued(&api, &paths) {
            Ok(q) => q,
            Err(e) => return notify_seam_error(&tx, "retire failed", e),
        };
        match queued.retire_target(id).await {
            Ok(WriteOutcome::Confirmed(_)) => {
                let _ = tx.send(Action::Notify {
                    level: Level::Success,
                    text: "target retired — history kept".into(),
                });
                let _ = tx.send(Action::RefreshProgress);
            }
            Ok(WriteOutcome::Provisional(_)) => {
                let _ = tx.send(Action::Notify {
                    level: Level::Info,
                    text: "retired · queued (offline) — will sync".into(),
                });
            }
            Err(e) => notify_target_write_error(&tx, "retire failed", e),
        }
    });
}

/// A `target-version-closed` conflict (engineer's time-and-progress record) is
/// a soft re-read, not an error.
fn notify_target_write_error(tx: &UnboundedSender<Action>, context: &str, e: ApiError) {
    if e.code() == Some(codes::TARGET_VERSION_CLOSED) {
        let _ = tx.send(Action::Notify {
            level: Level::Warning,
            text: TARGET_MOVED_ON.into(),
        });
        let _ = tx.send(Action::RefreshProgress);
    } else {
        notify_seam_error(tx, context, e);
    }
}

fn declare_overlay(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    body: Span<'static>,
    palette: &Palette,
) {
    let width = area.width.saturating_sub(6).clamp(24, 64);
    let rect = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height / 2,
        width,
        height: 3,
    };
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(Line::from(body)).block(bordered(title.to_string(), Focus::Idle, palette)),
        rect,
    );
}

fn week_header(data: &ProgressData, palette: &Palette) -> Line<'static> {
    let week = &data.week;
    let day_offset = week.elapsed_days.min(6);
    let weekday = week
        .monday
        .checked_add((day_offset as i64).days())
        .map(|d| d.strftime("%a").to_string().to_lowercase())
        .unwrap_or_default();
    let pct = (week.now_fraction * 100.0).round() as i64;
    Line::from(vec![
        Span::styled(week.id.clone(), palette.emphasis()),
        Span::styled(
            format!(" · {weekday} · day {} of 7 · now = {pct}%", day_offset + 1),
            palette.muted(),
        ),
    ])
}

fn meter_line(
    reading: &ProgressReading,
    label_w: usize,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let name = reading.target.scope.name().to_lowercase();
    let label = super::pad_or_truncate(&name, label_w, palette);
    let color = reading.state.mark().colour(palette);

    let marker = if selected { CHOICE_POINTER } else { "  " };
    let mut spans: Vec<Span<'static>> = vec![
        Span::styled(marker.to_string(), Style::default().fg(palette.accent())),
        Span::raw(format!("{label}  ")),
    ];
    spans.extend(widgets::pace_bar(
        reading.progress_fraction(),
        reading.now_tick_fraction(),
        BAR_WIDTH,
        color,
        reading.state != PaceState::Met,
        palette,
    ));

    let nums = format!(
        "{:.1}/{}h",
        reading.actual_hours(),
        fmt_hours(reading.target.hours_per_week)
    );
    spans.push(Span::raw(format!("  {nums:<8}  ")));

    match reading.state {
        PaceState::Met => spans.push(Span::styled("met", Style::default().fg(color))),
        _ => spans.push(Span::styled(
            format!("{:+.1}h {}", reading.delta_hours(), reading.state.word()),
            Style::default().fg(color),
        )),
    }
    Line::from(spans)
}

fn edit_line(reading: &ProgressReading, buf: &str, palette: &Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled("  adjust ".to_string(), palette.muted()),
        Span::raw(reading.target.scope.name().to_lowercase()),
        Span::styled(" → ".to_string(), palette.muted()),
        Span::styled(
            format!("{buf}{CURSOR}"),
            Style::default().fg(palette.accent()),
        ),
        Span::styled(" h/wk".to_string(), palette.muted()),
    ])
}

fn behind_footer(data: &ProgressData, palette: &Palette) -> Line<'static> {
    let behind: Vec<&ProgressReading> = data
        .targets
        .iter()
        .filter(|r| r.state == PaceState::Behind)
        .collect();

    if behind.is_empty() {
        return Line::from(Span::styled(
            format!(
                "all targets on pace {}",
                PaceState::OnPace.mark().text(palette)
            ),
            Style::default().fg(PaceState::OnPace.mark().colour(palette)),
        ));
    }

    let total: f64 = behind.iter().map(|r| r.delta_hours().abs()).sum();
    // Readings arrive largest-gap-first, so the first behind row is the worst.
    let worst = behind[0].target.scope.name().to_lowercase();
    Line::from(Span::styled(
        format!("behind {total:.1}h total · largest gap \"{worst}\""),
        Style::default().fg(palette.notice_warning()),
    ))
}

fn fold_line(data: &ProgressData, facet: Facet, palette: &Palette) -> Line<'static> {
    let mut spans = vec![
        Span::styled("where it went · ", palette.muted()),
        Span::styled(facet.label(), Style::default().fg(palette.accent())),
        Span::raw("  "),
    ];
    let body: Span<'static> = match facet {
        Facet::Kind if data.kind_mix.is_empty() => {
            Span::styled("nothing logged yet", palette.muted())
        }
        Facet::Kind => {
            let parts: Vec<String> = data
                .kind_mix
                .iter()
                .map(|k| format!("{} {:.1}h", k.kind, k.minutes as f64 / 60.0))
                .collect();
            Span::styled(parts.join(" · "), palette.muted())
        }
        Facet::Domain => Span::styled(
            "the pace read doesn't roll up by domain yet",
            palette.muted(),
        ),
        Facet::Intent => Span::styled(
            "the pace read doesn't roll up by intent yet",
            palette.muted(),
        ),
    };
    spans.push(body);
    Line::from(spans)
}

fn fmt_hours(hours: f64) -> String {
    if (hours.fract()).abs() < 1e-9 {
        format!("{hours:.0}")
    } else {
        format!("{hours:.1}")
    }
}

impl ProgressReading {
    fn now_tick_fraction(&self) -> f64 {
        let target_minutes = self.hours_per_week * 60.0;
        if target_minutes <= 0.0 {
            return 0.0;
        }
        (self.expected_minutes as f64 / target_minutes).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::marks::Severity;
    use crate::ui::theme::tests::on_screen;

    fn sample() -> ProgressData {
        serde_json::from_value(serde_json::json!({
            "week": {
                "id": "2026-W27", "monday": "2026-06-29", "sunday": "2026-07-05",
                "elapsed_days": 4, "now_fraction": 0.5714
            },
            "targets": [
                {
                    "target": {
                        "id": 42, "axis": "domain",
                        "scope": { "axis": "domain", "value": 7, "domain": { "id": 7, "name": "Distributed Systems" } },
                        "hours_per_week": 6.0, "active": true, "retired": false
                    },
                    "hours_per_week": 6.0, "actual_minutes": 132, "expected_minutes": 257,
                    "delta_minutes": -125, "state": "behind"
                },
                {
                    "target": {
                        "id": 51, "axis": "kind",
                        "scope": { "axis": "kind", "value": "coding" },
                        "hours_per_week": 2.0, "active": true, "retired": false
                    },
                    "hours_per_week": 2.0, "actual_minutes": 120, "expected_minutes": 86,
                    "delta_minutes": 34, "state": "met"
                }
            ],
            "kind_mix": [ { "kind": "coding", "minutes": 120 } ],
            "bloom": [],
            "totals": { "actual_minutes": 252, "activity_count": 5, "thin": false }
        }))
        .unwrap()
    }

    #[test]
    fn week_header_shows_id_weekday_and_now_pct() {
        let palette = &crate::ui::theme::tests::coloured();
        let text = spans_text(&week_header(&sample(), palette));
        // 2026-06-29 is a Monday; elapsed_days=4 lands on Friday, day 5 of 7.
        assert!(text.contains("2026-W27"), "{text}");
        assert!(text.contains("fri"), "{text}");
        assert!(text.contains("day 5 of 7"), "{text}");
        assert!(text.contains("now = 57%"), "{text}");
    }

    #[test]
    fn behind_footer_sums_gaps_and_names_worst() {
        let palette = &crate::ui::theme::tests::coloured();
        let text = spans_text(&behind_footer(&sample(), palette));
        // Only the domain target is behind: |−125min| ≈ 2.1h.
        assert!(text.contains("behind 2.1h total"), "{text}");
        assert!(text.contains("distributed systems"), "{text}");
    }

    fn kind_reading(id: i64, kind: &str, state: &str, delta: i64) -> serde_json::Value {
        serde_json::json!({
            "target": {
                "id": id, "axis": "kind",
                "scope": { "axis": "kind", "value": kind },
                "hours_per_week": 4.0, "active": true, "retired": false
            },
            "hours_per_week": 4.0, "actual_minutes": 120, "expected_minutes": 137,
            "delta_minutes": delta, "state": state
        })
    }

    /// Three readings in the server's order: the largest gap, a smaller gap,
    /// then a met target.
    fn gaps_in_server_order() -> ProgressData {
        let mut data = sample();
        data.targets = serde_json::from_value(serde_json::json!([
            kind_reading(1, "consensus", "behind", -200),
            kind_reading(2, "storage", "behind", -60),
            kind_reading(3, "coding", "met", 30),
        ]))
        .unwrap();
        data
    }

    #[test]
    fn meters_keep_the_servers_behind_first_largest_gap_order() {
        let mut p = Progress {
            data: Some(gaps_in_server_order()),
            ..Default::default()
        };
        let text = render_text(&mut p);
        let at = |name: &str| text.find(name).unwrap_or_else(|| panic!("{name}: {text}"));
        assert!(
            at("consensus") < at("storage") && at("storage") < at("coding"),
            "the largest gap is on top, met rows last: {text}"
        );
    }

    #[test]
    fn the_footer_names_the_first_behind_reading_as_the_largest_gap() {
        let palette = &crate::ui::theme::tests::coloured();
        let text = spans_text(&behind_footer(&gaps_in_server_order(), palette));
        assert!(text.contains("behind 4.3h total"), "{text}");
        assert!(text.contains("largest gap \"consensus\""), "{text}");
    }

    #[test]
    fn the_now_tick_sits_where_an_even_week_would_be() {
        let palette = &crate::ui::theme::tests::coloured();
        // 257 of 360 expected minutes → the tick in cell 7 of 10; 132 actual
        // minutes fill 4 cells.
        let text = spans_text(&meter_line(&sample().targets[0], 18, false, palette));
        assert!(text.contains("████···╎··"), "{text}");
    }

    #[test]
    fn a_met_row_draws_its_bar_full_with_no_now_tick() {
        let palette = &crate::ui::theme::tests::coloured();
        let text = spans_text(&meter_line(&sample().targets[1], 18, false, palette));
        assert!(text.contains("██████████"), "{text}");
    }

    #[test]
    fn a_closed_week_reads_day_7_of_7() {
        let palette = &crate::ui::theme::tests::coloured();
        let mut data = sample();
        data.week.elapsed_days = 7;
        let text = spans_text(&week_header(&data, palette));
        assert!(text.contains("sun · day 7 of 7"), "{text}");
    }

    #[test]
    fn fmt_hours_drops_a_trailing_zero() {
        assert_eq!(fmt_hours(6.0), "6");
        assert_eq!(fmt_hours(2.5), "2.5");
    }

    #[test]
    fn behind_footer_quiet_when_all_on_pace() {
        let palette = &crate::ui::theme::tests::coloured();
        let mut data = sample();
        data.targets.retain(|r| r.state != PaceState::Behind);
        assert!(spans_text(&behind_footer(&data, palette)).contains("on pace"));
    }

    #[test]
    fn meter_line_renders_nums_and_state_word() {
        let palette = &crate::ui::theme::tests::coloured();
        let data = sample();
        let behind = spans_text(&meter_line(&data.targets[0], 18, false, palette));
        assert!(behind.contains("distributed sys"), "{behind}");
        assert!(behind.contains("2.2/6h"), "{behind}");
        assert!(behind.contains("behind"), "{behind}");

        let met = spans_text(&meter_line(&data.targets[1], 18, false, palette));
        assert!(met.contains("2.0/2h"), "{met}");
        assert!(met.contains("met"), "{met}");
    }

    #[test]
    fn a_met_target_draws_its_bar_and_its_word_in_the_success_ink() {
        let palette = &crate::ui::theme::tests::coloured();
        let line = meter_line(&sample().targets[1], 18, false, palette);
        let success = Some(ratatui::style::Color::Indexed(
            crate::ui::tokens::NOTICE_SUCCESS,
        ));
        for drawn in ["█", "met"] {
            let span = line
                .spans
                .iter()
                .find(|span| span.content.contains(drawn))
                .unwrap();
            assert_eq!(span.style.fg, success, "{drawn}");
        }
    }

    #[test]
    fn meter_line_marks_the_selected_row() {
        let palette = &crate::ui::theme::tests::coloured();
        let data = sample();
        assert!(spans_text(&meter_line(&data.targets[0], 18, true, palette))
            .starts_with(CHOICE_POINTER));
        assert!(
            !spans_text(&meter_line(&data.targets[0], 18, false, palette))
                .starts_with(CHOICE_POINTER)
        );
    }

    #[tokio::test]
    async fn fold_cycles_kind_domain_intent_and_wraps() {
        let (api, tx) = ctx();
        let mut p = loaded();
        assert_eq!(p.fold, Facet::Kind, "the fold opens on kind");
        p.handle(Action::ProgressFoldCycle, &api, &tx).await;
        assert_eq!(p.fold, Facet::Domain);
        p.handle(Action::ProgressFoldCycle, &api, &tx).await;
        assert_eq!(p.fold, Facet::Intent);
        p.handle(Action::ProgressFoldCycle, &api, &tx).await;
        assert_eq!(p.fold, Facet::Kind, "the fold wraps back to kind");
    }

    #[test]
    fn fold_line_shows_kind_data_and_absent_domain_intent() {
        let palette = &crate::ui::theme::tests::coloured();
        let data = sample();
        let kind = spans_text(&fold_line(&data, Facet::Kind, palette));
        assert!(kind.contains("where it went · by kind"), "{kind}");
        assert!(kind.contains("coding 2.0h"), "{kind}");
        let domain = spans_text(&fold_line(&data, Facet::Domain, palette));
        assert!(domain.contains("by domain"), "{domain}");
        assert!(domain.contains("doesn't roll up by domain"), "{domain}");
        let intent = spans_text(&fold_line(&data, Facet::Intent, palette));
        assert!(intent.contains("by intent"), "{intent}");
        assert!(intent.contains("doesn't roll up by intent"), "{intent}");
    }

    #[test]
    fn fold_kind_facet_is_calm_when_nothing_logged() {
        let palette = &crate::ui::theme::tests::coloured();
        let mut data = sample();
        data.kind_mix.clear();
        let text = spans_text(&fold_line(&data, Facet::Kind, palette));
        assert!(text.contains("nothing logged yet"), "{text}");
    }

    #[test]
    fn fold_renders_on_screen_and_the_toggle_is_advertised() {
        let mut p = loaded();
        let text = render_text(&mut p);
        assert!(text.contains("where it went"), "the fold renders: {text}");
        let hint = p.keys().text();
        assert!(
            hint.contains("where it went"),
            "footer advertises it: {hint}"
        );
    }

    #[test]
    fn a_truly_empty_week_hides_the_fold() {
        let mut data = sample();
        data.targets.clear();
        data.kind_mix.clear();
        let mut p = Progress {
            data: Some(data),
            ..Default::default()
        };
        let text = render_text(&mut p);
        assert!(text.contains("No weekly targets yet."), "{text}");
        assert!(!text.contains("where it went"), "{text}");
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    fn ctx() -> (ApiClient, UnboundedSender<Action>) {
        let api =
            ApiClient::with_token(url::Url::parse("http://127.0.0.1:9/").unwrap(), "t".into());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        (api, tx)
    }

    /// A dead port refuses fast — the offline arm of the write seam.
    fn dead_api() -> ApiClient {
        ApiClient::with_token(url::Url::parse("http://127.0.0.1:1/").unwrap(), "t".into())
    }

    fn scratch_paths() -> (std::path::PathBuf, std::path::PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "engineer-progress-screen-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.join("queue.json"), dir.join("timer-cache.json"))
    }

    fn render_text(p: &mut Progress) -> String {
        let palette = &crate::ui::theme::tests::coloured();
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut terminal = Terminal::new(TestBackend::new(96, 24)).unwrap();
        terminal.draw(|f| p.render(f, f.area(), palette)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    async fn wait_for(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<Action>,
        pred: impl Fn(&Action) -> bool,
    ) -> bool {
        for _ in 0..100 {
            while let Ok(a) = rx.try_recv() {
                if pred(&a) {
                    return true;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    }

    fn loaded() -> Progress {
        // two targets: id 42 (6h), id 51 (2h)
        Progress {
            data: Some(sample()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn select_move_clamps_within_targets() {
        let (api, tx) = ctx();
        let mut p = loaded();
        p.handle(Action::ProgressSelectMove(1), &api, &tx).await;
        assert_eq!(p.selected, 1);
        p.handle(Action::ProgressSelectMove(5), &api, &tx).await;
        assert_eq!(p.selected, 1, "clamped at the last row");
        p.handle(Action::ProgressSelectMove(-9), &api, &tx).await;
        assert_eq!(p.selected, 0, "clamped at the first row");
    }

    #[tokio::test]
    async fn a_load_failure_records_the_panel_and_renders_it_loud() {
        let (api, tx) = ctx();
        let mut p = Progress {
            loading: true,
            ..Default::default()
        };
        p.handle(
            Action::ProgressLoadFailed("identity.test → HTTP 500".into()),
            &api,
            &tx,
        )
        .await;
        assert!(p.failure.is_some(), "the failure is recorded");
        assert!(!p.loading, "the spinner is cleared");
        assert!(
            p.data.is_none(),
            "no blank aggregate is invented on failure"
        );
        let text = render_text(&mut p);
        assert!(
            text.contains(&format!(
                "{} couldn't load progress",
                on_screen(Severity::Error.mark())
            )),
            "loud Tier-2 failure: {text}"
        );
        assert!(text.contains("HTTP 500"), "names the reason: {text}");
    }

    #[tokio::test]
    async fn a_loaded_aggregate_clears_a_prior_failure_and_renders_the_meters() {
        let (api, tx) = ctx();
        let mut p = Progress {
            loading: true,
            ..Default::default()
        };
        p.handle(Action::ProgressLoadFailed("boom".into()), &api, &tx)
            .await;
        p.handle(Action::ProgressLoaded(Box::new(sample())), &api, &tx)
            .await;
        assert!(p.failure.is_none(), "a good read clears the Tier-2 failure");
        let text = render_text(&mut p);
        assert!(
            !text.contains(on_screen(Severity::Error.mark())),
            "no failure glyph once loaded: {text}"
        );
        assert!(text.contains("2026-W27"), "the meters render: {text}");
    }

    #[tokio::test]
    async fn adjust_prefills_current_hours_and_edits_buffer() {
        let (api, tx) = ctx();
        let mut p = loaded();
        p.handle(Action::ProgressAdjustBegin, &api, &tx).await;
        assert_eq!(
            p.edit.as_deref(),
            Some("6"),
            "prefilled from the current 6h"
        );
        p.handle(Action::ProgressAdjustBackspace, &api, &tx).await;
        p.handle(Action::ProgressAdjustInput('8'), &api, &tx).await;
        assert_eq!(p.edit.as_deref(), Some("8"));
        p.handle(Action::ProgressAdjustCancel, &api, &tx).await;
        assert!(p.edit.is_none());
    }

    #[tokio::test]
    async fn retire_arms_then_disarms_on_move() {
        let (api, tx) = ctx();
        let mut p = loaded();
        let note = p.handle(Action::ProgressRetire, &api, &tx).await;
        assert!(note.is_some(), "first press asks for confirmation");
        assert_eq!(p.retire_armed, Some(42));
        p.handle(Action::ProgressSelectMove(1), &api, &tx).await;
        assert_eq!(p.retire_armed, None, "moving the cursor disarms retire");
    }

    #[tokio::test]
    async fn a_second_x_retires_through_the_queue() {
        use crate::queue::QueueStore;

        let (queue_path, cache_path) = scratch_paths();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut p = Progress {
            data: Some(sample()),
            queue_paths: Some((queue_path.clone(), cache_path)),
            ..Default::default()
        };
        p.handle(Action::ProgressRetire, &dead_api(), &tx).await;
        let second = p.handle(Action::ProgressRetire, &dead_api(), &tx).await;
        assert!(second.is_none(), "the confirm doesn't re-warn");

        let store = QueueStore::at(&queue_path);
        let mut pending = store.pending().unwrap();
        for _ in 0..100 {
            if !pending.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            pending = store.pending().unwrap();
        }
        assert_eq!(pending.len(), 1, "the retire landed in the queue");
        assert_eq!(pending[0].kind.word(), "retire");
    }

    #[tokio::test]
    async fn a_reload_keeps_the_cursor_in_range() {
        let (api, tx) = ctx();
        let mut p = loaded();
        p.handle(Action::ProgressSelectMove(1), &api, &tx).await;
        let mut one = sample();
        one.targets.truncate(1);
        p.handle(Action::ProgressLoaded(Box::new(one)), &api, &tx)
            .await;
        assert_eq!(p.selected, 0);
    }

    #[tokio::test]
    async fn stepping_the_week_drops_its_queued_declares() {
        let (api, tx) = ctx();
        let mut p = loaded();
        p.handle(
            Action::ProgressDeclareQueued("coding · 4h/wk".into()),
            &api,
            &tx,
        )
        .await;
        p.handle(Action::ProgressWeekStep(-1), &api, &tx).await;
        assert!(
            !render_text(&mut p).contains("coding · 4h/wk"),
            "a queued declare never bleeds into another week"
        );
    }

    #[tokio::test]
    async fn a_401_from_the_pace_read_routes_to_reauth() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let api = ApiClient::with_token(url::Url::parse(&server.uri()).unwrap(), "t".into());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut p = Progress::default();
        p.handle(Action::RefreshProgress, &api, &tx).await;
        assert!(
            wait_for(&mut rx, |a| matches!(a, Action::SessionExpired)).await,
            "a 401 is a session problem, never a progress panel"
        );
    }

    #[tokio::test]
    async fn a_failed_domain_read_still_opens_the_picker_with_kinds_and_intents() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let api = ApiClient::with_token(url::Url::parse(&server.uri()).unwrap(), "t".into());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut p = Progress::default();
        p.handle(Action::ProgressDeclareBegin, &api, &tx).await;
        assert!(
            wait_for(
                &mut rx,
                |a| matches!(a, Action::ProgressDeclareReady(domains) if domains.is_empty())
            )
            .await,
            "a failed domain read falls back to an empty domain list"
        );
    }

    #[tokio::test]
    async fn a_late_domain_read_does_not_reopen_a_cancelled_flow() {
        let (api, tx) = ctx();
        let mut p = Progress::default();
        p.handle(Action::ProgressDeclareReady(vec![]), &api, &tx)
            .await;
        assert!(p.declare.is_none());
    }

    #[test]
    fn the_declare_flow_owns_every_key() {
        let mut p = Progress {
            declare: Some(Declare::Loading),
            ..Default::default()
        };
        assert!(matches!(
            p.intercept_key(key(KeyCode::Char('q'))),
            Some(Action::ProgressDeclareKey(_))
        ));
    }

    #[tokio::test]
    async fn enter_holds_the_step_when_nothing_is_picked_or_the_hours_are_invalid() {
        let (api, tx) = ctx();
        let mut p = Progress {
            declare: Some(Declare::Scope(Progress::scope_picker(&[]))),
            ..Default::default()
        };
        for c in "zzzz".chars() {
            p.handle(Action::ProgressDeclareKey(key(KeyCode::Char(c))), &api, &tx)
                .await;
        }
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Enter)), &api, &tx)
            .await;
        assert!(
            matches!(p.declare, Some(Declare::Scope(_))),
            "an empty filter has nothing to pick"
        );

        p.declare = Some(Declare::Hours {
            scope: TargetScope::Kind("coding".into()),
            label: "kind · coding".into(),
            buf: String::new(),
            picker: Progress::scope_picker(&[]),
        });
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Enter)), &api, &tx)
            .await;
        assert!(
            matches!(p.declare, Some(Declare::Hours { .. })),
            "no hours typed keeps the prompt open"
        );
    }

    #[tokio::test]
    async fn declare_begin_loads_then_ready_opens_the_scope_picker() {
        let (api, tx) = ctx();
        let mut p = Progress::default();
        p.handle(Action::ProgressDeclareBegin, &api, &tx).await;
        assert!(matches!(p.declare, Some(Declare::Loading)));
        p.handle(
            Action::ProgressDeclareReady(vec![Domain {
                id: 7,
                name: "Systems".into(),
            }]),
            &api,
            &tx,
        )
        .await;
        assert!(matches!(p.declare, Some(Declare::Scope(_))));
    }

    #[tokio::test]
    async fn declare_scope_pick_moves_to_hours_then_esc_steps_back() {
        let (api, tx) = ctx();
        let mut p = Progress {
            declare: Some(Declare::Scope(Progress::scope_picker(&[Domain {
                id: 7,
                name: "Systems".into(),
            }]))),
            ..Default::default()
        };
        // Filter to the one domain, then pick it.
        for c in "sys".chars() {
            p.handle(Action::ProgressDeclareKey(key(KeyCode::Char(c))), &api, &tx)
                .await;
        }
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Enter)), &api, &tx)
            .await;
        match &p.declare {
            Some(Declare::Hours {
                scope, label, buf, ..
            }) => {
                assert!(matches!(scope, TargetScope::Domain(7)));
                assert!(label.contains("Systems"), "{label}");
                assert!(buf.is_empty());
            }
            other => panic!("expected Hours, got {:?}", other.is_some()),
        }
        p.handle(
            Action::ProgressDeclareKey(key(KeyCode::Char('6'))),
            &api,
            &tx,
        )
        .await;
        assert!(matches!(&p.declare, Some(Declare::Hours { buf, .. }) if buf == "6"));
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Esc)), &api, &tx)
            .await;
        assert!(
            matches!(&p.declare, Some(Declare::Scope(picker)) if picker.selected_label().is_some_and(|l| l.contains("Systems"))),
            "Esc from hours returns to the picker with the query kept"
        );
        // Esc again from the picker cancels the whole flow.
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Esc)), &api, &tx)
            .await;
        assert!(p.declare.is_none());
    }

    #[test]
    fn empty_state_teaches_n_first_then_the_headless_verb() {
        let mut data = sample();
        data.targets.clear();
        let mut p = Progress {
            data: Some(data),
            ..Default::default()
        };
        let text = render_text(&mut p);
        assert!(text.contains("No weekly targets yet."), "{text}");
        assert!(
            text.contains("Press") && text.contains("declare a weekly intent"),
            "the keystroke is taught first: {text}"
        );
        assert!(
            text.contains("engineer target declare"),
            "the headless verb is taught second: {text}"
        );
    }

    #[tokio::test]
    async fn offline_declare_enqueues_and_renders_the_provisional_line() {
        // A dead port forces the offline arm.
        use crate::queue::{IntentKind, QueueStore};

        let (queue_path, cache_path) = scratch_paths();
        let api = dead_api();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut p = Progress {
            data: Some(sample()),
            declare: Some(Declare::Hours {
                scope: TargetScope::Kind("coding".into()),
                label: "kind · coding".into(),
                buf: String::new(),
                picker: Progress::scope_picker(&[]),
            }),
            queue_paths: Some((queue_path.clone(), cache_path)),
            ..Default::default()
        };

        p.handle(
            Action::ProgressDeclareKey(key(KeyCode::Char('4'))),
            &api,
            &tx,
        )
        .await;
        p.handle(Action::ProgressDeclareKey(key(KeyCode::Enter)), &api, &tx)
            .await;
        assert!(p.declare.is_none(), "the flow closed on submit");

        let store = QueueStore::at(&queue_path);
        let mut pending = store.pending().unwrap();
        for _ in 0..100 {
            if !pending.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            pending = store.pending().unwrap();
        }
        assert_eq!(pending.len(), 1, "the declare landed in the queue");
        assert_eq!(pending[0].kind.word(), "declare");
        assert_eq!(pending[0].stream, "target");
        match &pending[0].kind {
            IntentKind::TargetCreate { body } => {
                assert_eq!(body.scope, TargetScope::Kind("coding".into()));
                assert!((body.hours_per_week - 4.0).abs() < 1e-9);
            }
            other => panic!("expected a TargetCreate intent, got {other:?}"),
        }

        // The spawn streamed the provisional line back; feed it and render it.
        assert!(
            wait_for(&mut rx, |a| {
                matches!(a, Action::ProgressDeclareQueued(d) if d == "coding · 4h/wk")
            })
            .await,
            "the queued declare streams a provisional line back"
        );
        p.handle(
            Action::ProgressDeclareQueued("coding · 4h/wk".into()),
            &api,
            &tx,
        )
        .await;
        let text = render_text(&mut p);
        assert!(
            text.contains(on_screen(QueueState::Queued.mark())),
            "the queued marker renders: {text}"
        );
        assert!(text.contains("coding · 4h/wk"), "{text}");

        p.handle(Action::ProgressLoaded(Box::new(sample())), &api, &tx)
            .await;
        assert!(p.provisional.is_empty(), "a fresh reading supersedes it");
    }

    #[test]
    fn intercept_only_captures_keys_while_editing() {
        let mut p = Progress::default();
        // Not editing → keys fall through to the global keymap.
        assert!(p.intercept_key(key(KeyCode::Char('8'))).is_none());
        p.edit = Some(String::new());
        assert!(matches!(
            p.intercept_key(key(KeyCode::Char('8'))),
            Some(Action::ProgressAdjustInput('8'))
        ));
        assert!(matches!(
            p.intercept_key(key(KeyCode::Char('.'))),
            Some(Action::ProgressAdjustInput('.'))
        ));
        assert!(matches!(
            p.intercept_key(key(KeyCode::Enter)),
            Some(Action::ProgressAdjustSubmit)
        ));
        assert!(matches!(
            p.intercept_key(key(KeyCode::Esc)),
            Some(Action::ProgressAdjustCancel)
        ));
        // A non-hours character is not captured.
        assert!(p.intercept_key(key(KeyCode::Char('q'))).is_none());
    }

    #[test]
    fn week_param_none_for_current_week() {
        assert!(super::super::week_param(0).is_none());
        assert!(super::super::week_param(-1).unwrap().contains("-W"));
    }

    fn spans_text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }
}
