//! Headless `engineer timer` — the one-shot twin of every timer verb (the terminal-surface record).

use clap::{Args, Subcommand};
use color_eyre::eyre::Result;

use crate::api::{ApiClient, ApiError, ReclaimVerb, Reclaimed, Timer};
use crate::auth::TokenProvider;
use crate::config::Config;
use crate::queue::QueuedClient;
use crate::ui::marks::{QueueState, TimerState, WorkState};
use crate::ui::widgets::fmt_elapsed;

#[derive(Args)]
pub struct TimerArgs {
    /// Emit JSON instead of the human line (valid on the bare read and on
    /// `status`/`settings`).
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    cmd: Option<TimerCmd>,
}

#[derive(Subcommand)]
enum TimerCmd {
    /// Plain one-line status: `<state> <elapsed_s> <mode> <id> <kind> "<title>"`.
    Status {
        /// Status-bar form: glyph + clock only (empty when nothing runs).
        #[arg(long)]
        short: bool,
    },
    /// Start a timer — fuzzy-binds to the best activity match, or starts
    /// unnamed when no query is given.
    Start {
        query: Option<String>,
        /// Stop & save the running timer first instead of refusing.
        #[arg(long)]
        switch: bool,
    },
    /// Pause ⇄ resume — the multiplexer-keybind form.
    Toggle,
    /// Pause the running timer.
    Pause,
    /// Resume the paused timer.
    Resume,
    /// Stop & save. Refuses on an unbound timer — bind or discard first.
    Stop {
        /// With an idle tail pending: how to reclaim it first —
        /// trim | keep | stop (stop ends the segment at the last input).
        #[arg(long)]
        reclaim: Option<String>,
    },
    /// Apply an idle-tail decision: trim (idle → paused time, keeps
    /// running) · keep (the tail counts) · stop (save up to last input, ends).
    Reclaim { verb: String },
    /// Bind the running unnamed timer to an existing activity.
    Bind { query: String },
    /// Throw the timer away, writing nothing. Past ~2 minutes requires --force.
    Discard {
        #[arg(long)]
        force: bool,
    },
    /// The per-user timer knobs, read-only (edit on the web).
    Settings,
}

pub async fn run(cfg: &Config, args: TimerArgs) -> Result<i32> {
    let provider = TokenProvider::new(cfg.clone()).await?;
    let token = provider.access_token().await?;
    let api = ApiClient::with_token(cfg.api_url.clone(), token);
    let queued = QueuedClient::new(&api).map_err(|e| color_eyre::eyre::eyre!(e.to_string()))?;
    let palette = Palette::headless(cfg.ui.glyphs);

    let outcome = dispatch(&api, &queued, args.cmd, args.json, palette).await?;
    for line in &outcome.out {
        println!("{line}");
    }
    for line in &outcome.err {
        eprintln!("{line}");
    }
    Ok(outcome.code)
}

struct Outcome {
    out: Vec<String>,
    err: Vec<String>,
    code: i32,
}

impl Outcome {
    fn ok(line: impl Into<String>) -> Self {
        Self {
            out: vec![line.into()],
            err: vec![],
            code: 0,
        }
    }

    fn refuse(reason: impl Into<String>) -> Self {
        Self {
            out: vec![],
            err: vec![reason.into()],
            code: 1,
        }
    }
}

async fn dispatch(
    api: &ApiClient,
    queued: &QueuedClient,
    cmd: Option<TimerCmd>,
    json: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    match cmd {
        None => read(api, queued, json, palette).await,
        Some(TimerCmd::Status { short }) => status(api, queued, short, palette).await,
        Some(TimerCmd::Start { query, switch }) => start(api, queued, query, switch, palette).await,
        Some(TimerCmd::Toggle) => toggle(api, queued, palette).await,
        Some(TimerCmd::Pause) => pause(queued, palette).await,
        Some(TimerCmd::Resume) => resume(queued, palette).await,
        Some(TimerCmd::Stop { reclaim }) => stop(api, queued, reclaim, palette).await,
        Some(TimerCmd::Reclaim { verb }) => reclaim(api, &verb, json, palette).await,
        Some(TimerCmd::Bind { query }) => bind(api, queued, &query, palette).await,
        Some(TimerCmd::Discard { force }) => discard(api, queued, force, palette).await,
        Some(TimerCmd::Settings) => settings(api, json).await,
    }
}

/// Also the engine behind `stop --reclaim=…`.
async fn reclaim(
    api: &ApiClient,
    verb_name: &str,
    json: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let Some(verb) = ReclaimVerb::from_name(verb_name) else {
        return Ok(Outcome::refuse(format!(
            "unknown reclaim verb \"{verb_name}\" — trim | keep | stop"
        )));
    };
    match api.reclaim_timer(verb).await {
        Ok(Reclaimed::Running(t)) => {
            if json {
                let value = serde_json::json!({
                    "verb": verb.as_str(),
                    "state": state_word(&t),
                    "elapsed_s": t.elapsed_seconds.unwrap_or(0),
                    "paused_s": t.paused_seconds.unwrap_or(0),
                });
                return Ok(Outcome::ok(value.to_string()));
            }
            let running = TimerState::Running.mark().text(&palette);
            Ok(Outcome::ok(match verb {
                ReclaimVerb::Trim => format!(
                    "{running} trimmed — idle moved to paused time · {} still running",
                    fmt_elapsed(t.elapsed_seconds.unwrap_or(0))
                ),
                _ => format!(
                    "{running} kept — the tail counts · {} still running",
                    fmt_elapsed(t.elapsed_seconds.unwrap_or(0))
                ),
            }))
        }
        Ok(Reclaimed::Stopped(s)) => {
            if json {
                let value = serde_json::json!({
                    "verb": "stop",
                    "saved_segment_minutes": s.minutes,
                    "segment_id": s.segment_id,
                });
                return Ok(Outcome::ok(value.to_string()));
            }
            Ok(Outcome::ok(format!(
                "{} saved {}m (segment {}) — ended at the last input",
                WorkState::Ended.mark().text(&palette),
                s.minutes,
                s.segment_id
            )))
        }
        Err(ApiError::Problem { status: 404, .. }) => Ok(Outcome::refuse("nothing running")),
        Err(ApiError::Problem { title, detail, .. }) => Ok(Outcome::refuse(format!(
            "{} — bind or discard first",
            problem_text(&title, &detail)
        ))),
        Err(e) => Err(e),
    }
}

async fn settings(api: &ApiClient, json: bool) -> Result<Outcome, ApiError> {
    let s = api.timer_settings().await?;
    if json {
        let value = serde_json::json!({
            "timer_mode": s.timer_mode,
            "focus_work_minutes": s.focus_work_minutes,
            "focus_short_break_minutes": s.focus_short_break_minutes,
            "focus_long_break_minutes": s.focus_long_break_minutes,
            "focus_long_break_every": s.focus_long_break_every,
            "idle_guard_enabled": s.idle_guard_enabled,
            "idle_threshold_minutes": s.idle_threshold_minutes,
            "idle_default_reclaim": s.idle_default_reclaim,
            "audit_long_hours": s.audit_long_hours,
            "audit_short_seconds": s.audit_short_seconds,
            "audit_badge_enabled": s.audit_badge_enabled,
            "overrun_ping_enabled": s.overrun_ping_enabled,
        });
        return Ok(Outcome::ok(value.to_string()));
    }
    let onoff = |b: bool| if b { "on" } else { "off" };
    Ok(Outcome {
        out: vec![
            format!("default mode          {}", s.timer_mode),
            format!(
                "focus                 {}m work · {}m short · {}m long · long every {}th",
                s.focus_work_minutes,
                s.focus_short_break_minutes,
                s.focus_long_break_minutes,
                s.focus_long_break_every
            ),
            format!(
                "idle guard            {} · {}m threshold · default reclaim {}",
                onoff(s.idle_guard_enabled),
                s.idle_threshold_minutes,
                s.idle_default_reclaim
            ),
            format!(
                "audit                 ≥ {}h · < {}s · badge {}",
                s.audit_long_hours,
                s.audit_short_seconds,
                onoff(s.audit_badge_enabled)
            ),
            format!("overrun ping          {}", onoff(s.overrun_ping_enabled)),
            "read-only here — edit at engineer › Settings on the web".to_string(),
        ],
        err: vec![],
        code: 0,
    })
}

// ---------------------------------------------------------------- reads

/// The age is seconds since the last *server* snapshot — `None` on a live read.
async fn fetch_timer(
    api: &ApiClient,
    queued: &QueuedClient,
) -> Result<(Timer, Option<i64>), ApiError> {
    match api.timer().await {
        Ok(t) => {
            crate::timer_cache::store(&t);
            queued.drain_best_effort().await;
            Ok((t, None))
        }
        Err(ApiError::Transport(msg)) => match queued.effective_timer(jiff::Timestamp::now()) {
            Some((t, prov)) => Ok((t, Some(prov.stale_age_s))),
            None => Err(ApiError::Transport(msg)),
        },
        Err(e) => Err(e),
    }
}

async fn read(
    api: &ApiClient,
    queued: &QueuedClient,
    json: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let (timer, stale) = fetch_timer(api, queued).await?;
    let summary = queued.queue_summary();
    let depth = summary.in_play();
    let diverged = summary.diverged > 0;
    let code = exit_code(&timer);
    let line = if json {
        let mut v = json_read(&timer);
        if let Some(age) = stale {
            v["stale"] = true.into();
            v["stale_age_s"] = age.into();
        }
        v["queued"] = (depth > 0).into();
        v["queue_depth"] = depth.into();
        v["diverged"] = diverged.into();
        v.to_string()
    } else {
        let mut l = human_line(&timer, palette);
        if let Some(age) = stale {
            l.push_str(&stale_suffix(age, palette));
        }
        if depth > 0 {
            l.push_str(&paint(&format!("  · {depth} queued"), Ink::Muted, palette));
        }
        if diverged {
            l.push_str(&paint(
                "  · diverged — resolve in engineer queue",
                Ink::Danger,
                palette,
            ));
        }
        l
    };
    Ok(Outcome {
        out: vec![line],
        err: vec![],
        code,
    })
}

async fn status(
    api: &ApiClient,
    queued: &QueuedClient,
    short: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let (timer, stale) = fetch_timer(api, queued).await?;
    let summary = queued.queue_summary();
    let depth = summary.in_play();
    let diverged = summary.diverged > 0;
    let code = exit_code(&timer);
    let line = if short {
        let mut l = short_status(&timer, palette);
        if !l.is_empty() && stale.is_some() {
            l.push_str(" ~");
        }
        if !l.is_empty() && depth > 0 {
            l.push(' ');
            let backlog = QueueState::Backlog.mark();
            l.push_str(&paint(
                &format!("{}{depth}", backlog.text(&palette)),
                backlog.ink,
                palette,
            ));
        }
        l
    } else {
        let mut l = plain_status(&timer);
        if let Some(age) = stale {
            if l != "none" {
                l.push_str(&format!(" stale_age_s={age}"));
            }
        }
        if depth > 0 {
            l.push_str(&format!(" queued={depth}"));
        }
        if diverged {
            l.push_str(" diverged=1");
        }
        l
    };
    Ok(Outcome {
        out: if line.is_empty() { vec![] } else { vec![line] },
        err: vec![],
        code,
    })
}

fn stale_suffix(age_secs: i64, palette: Palette) -> String {
    let ago = if age_secs >= 60 {
        format!("{}m", age_secs / 60)
    } else {
        format!("{age_secs}s")
    };
    paint(
        &format!("  · offline (last known {ago} ago)"),
        Ink::Muted,
        palette,
    )
}

// ---------------------------------------------------------------- writes

async fn start(
    api: &ApiClient,
    queued: &QueuedClient,
    query: Option<String>,
    switch: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let activity_id = match &query {
        None => None,
        Some(q) => match api.timer_candidates(Some(q)).await {
            Ok(list) => match list.first() {
                Some(candidate) => Some(candidate.id),
                None => return Ok(Outcome::refuse(format!("no activity matches \"{q}\""))),
            },
            Err(ApiError::Transport(_)) => {
                return Ok(Outcome::refuse(format!(
                    "offline — can't resolve \"{q}\"; start bare or retry online"
                )));
            }
            Err(e) => return Err(e),
        },
    };

    // The switch's saved segment is server-side; read the timer first so the
    // output can at least name what was stopped.
    let previous = if switch {
        let running_label = |t: Timer| {
            t.running
                .then(|| t.label.unwrap_or_else(|| "untitled".into()))
        };
        match api.timer().await {
            Ok(t) => running_label(t),
            Err(ApiError::Transport(_)) => queued
                .effective_timer(jiff::Timestamp::now())
                .and_then(|(t, _)| running_label(t)),
            Err(e) => return Err(e),
        }
    } else {
        None
    };

    match queued.start_timer(activity_id, switch).await {
        Ok(out) => {
            let provisional = out.is_provisional();
            let timer = out.value();
            let mut lines = Vec::new();
            if let Some(label) = previous {
                lines.push(format!(
                    "{} stopped & saved {label}",
                    WorkState::Ended.mark().text(&palette)
                ));
            }
            let mut started = format!(
                "{} started  0:00:00  {}",
                TimerState::Running.mark().painted(palette),
                timer.label.as_deref().unwrap_or("untitled")
            );
            if provisional {
                started.push_str(&queued_suffix(palette));
            }
            lines.push(started);
            Ok(Outcome {
                out: lines,
                err: vec![],
                code: 0,
            })
        }
        Err(ApiError::Problem { status: 409, .. }) => {
            let current = api.timer().await?;
            Ok(Outcome::refuse(format!(
                "already tracking {}  {} — rerun with --switch",
                current.label.as_deref().unwrap_or("untitled"),
                fmt_elapsed(current.elapsed_seconds.unwrap_or(0)),
            )))
        }
        Err(ApiError::Problem { title, detail, .. }) => {
            Ok(Outcome::refuse(problem_text(&title, &detail)))
        }
        Err(e) => Err(e),
    }
}

async fn toggle(
    api: &ApiClient,
    queued: &QueuedClient,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let timer = match api.timer().await {
        Ok(t) => t,
        Err(ApiError::Transport(_)) => match queued.effective_timer(jiff::Timestamp::now()) {
            Some((t, _)) => t,
            None => return Ok(Outcome::refuse("nothing running")),
        },
        Err(e) => return Err(e),
    };
    if !timer.running {
        return Ok(Outcome::refuse("nothing running"));
    }
    if timer.paused {
        resume(queued, palette).await
    } else {
        pause(queued, palette).await
    }
}

fn queued_suffix(palette: Palette) -> String {
    paint("  · queued (offline)", Ink::Muted, palette)
}

async fn pause(queued: &QueuedClient, palette: Palette) -> Result<Outcome, ApiError> {
    match queued.pause_timer().await {
        Ok(out) => {
            let t = out.value();
            let mut line = format!(
                "{} paused at {}",
                TimerState::Paused.mark().painted(palette),
                fmt_elapsed(t.elapsed_seconds.unwrap_or(0))
            );
            if out.is_provisional() {
                line.push_str(&queued_suffix(palette));
            }
            Ok(Outcome::ok(line))
        }
        Err(ApiError::Problem { title, detail, .. }) => {
            Ok(Outcome::refuse(problem_text(&title, &detail)))
        }
        Err(e) => Err(e),
    }
}

async fn resume(queued: &QueuedClient, palette: Palette) -> Result<Outcome, ApiError> {
    match queued.resume_timer().await {
        Ok(out) => {
            let t = out.value();
            let mut line = format!(
                "{} resumed  {}  {}",
                TimerState::Running.mark().painted(palette),
                fmt_elapsed(t.elapsed_seconds.unwrap_or(0)),
                t.label.as_deref().unwrap_or("untitled")
            );
            if out.is_provisional() {
                line.push_str(&queued_suffix(palette));
            }
            Ok(Outcome::ok(line))
        }
        Err(ApiError::Problem { title, detail, .. }) => {
            Ok(Outcome::refuse(problem_text(&title, &detail)))
        }
        Err(e) => Err(e),
    }
}

async fn stop(
    api: &ApiClient,
    queued: &QueuedClient,
    reclaim_verb: Option<String>,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    // Reclaim is the server's idle verdict and can't be synthesized locally, so
    // it stays live-only rather than queueing a half-decided stop.
    match reclaim_verb.as_deref() {
        None => {}
        Some(verb) => {
            let settled = match reclaim(api, verb, false, palette).await {
                Ok(s) => s,
                Err(ApiError::Transport(_)) => return Ok(Outcome::refuse(RECLAIM_OFFLINE)),
                Err(e) => return Err(e),
            };
            if verb == "stop" || settled.code != 0 {
                return Ok(settled);
            }
        }
    }
    match queued.stop_timer().await {
        Ok(out) => {
            // The provisional stop's negative `segment_id` is a private sentinel.
            let ended = WorkState::Ended.mark().text(&palette);
            let mut line = if out.is_provisional() {
                format!("{ended} saved {}m", out.value().minutes)
            } else {
                format!(
                    "{ended} saved {}m (segment {})",
                    out.value().minutes,
                    out.value().segment_id
                )
            };
            if out.is_provisional() {
                line.push_str(&queued_suffix(palette));
            }
            Ok(Outcome::ok(line))
        }
        Err(ApiError::Problem { title, detail, .. }) => Ok(Outcome::refuse(format!(
            "{} — bind or discard first",
            problem_text(&title, &detail)
        ))),
        Err(e) => Err(e),
    }
}

const RECLAIM_OFFLINE: &str = "offline — reclaim needs the server's idle verdict; retry online";

async fn bind(
    api: &ApiClient,
    queued: &QueuedClient,
    query: &str,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let candidate = match api.timer_candidates(Some(query)).await {
        Ok(list) => match list.first().cloned() {
            Some(c) => c,
            None => return Ok(Outcome::refuse(format!("no activity matches \"{query}\""))),
        },
        Err(ApiError::Transport(_)) => {
            return Ok(Outcome::refuse(format!(
                "offline — can't resolve \"{query}\"; retry online"
            )));
        }
        Err(e) => return Err(e),
    };
    match queued.bind_timer(Some(candidate.id), None).await {
        Ok(out) => {
            let mut line = format!(
                "{} bound to {}",
                WorkState::Bound.mark().text(&palette),
                candidate.title
            );
            if out.is_provisional() {
                line.push_str(&queued_suffix(palette));
            }
            Ok(Outcome::ok(line))
        }
        Err(ApiError::Problem { title, detail, .. }) => {
            Ok(Outcome::refuse(problem_text(&title, &detail)))
        }
        Err(e) => Err(e),
    }
}

use crate::app::screens::timer::DISCARD_CONFIRM_SECS;
use crate::ui::theme::{paint, Ink, Palette};

async fn discard(
    api: &ApiClient,
    queued: &QueuedClient,
    force: bool,
    palette: Palette,
) -> Result<Outcome, ApiError> {
    let timer = match api.timer().await {
        Ok(t) => t,
        Err(ApiError::Transport(_)) => match queued.effective_timer(jiff::Timestamp::now()) {
            Some((t, _)) => t,
            None => return Ok(Outcome::refuse("nothing running")),
        },
        Err(e) => return Err(e),
    };
    if !timer.running {
        return Ok(Outcome::refuse("nothing running"));
    }
    let elapsed = timer.elapsed_seconds.unwrap_or(0);
    if elapsed > DISCARD_CONFIRM_SECS && !force {
        return Ok(Outcome::refuse(format!(
            "discard {} of work? rerun with --force",
            fmt_elapsed(elapsed)
        )));
    }
    let out = queued.discard_timer().await?;
    let mut line = format!(
        "{} discarded {} — nothing written",
        WorkState::Dropped.mark().text(&palette),
        fmt_elapsed(elapsed)
    );
    if out.is_provisional() {
        line.push_str(&queued_suffix(palette));
    }
    Ok(Outcome::ok(line))
}

// ---------------------------------------------------------------- shapes

fn state_word(t: &Timer) -> &'static str {
    TimerState::of(t).word()
}

fn exit_code(t: &Timer) -> i32 {
    match state_word(t) {
        "none" => 1,
        "idle" => 3,
        "paused" | "break" => 4,
        _ => 0,
    }
}

/// The API read carries no activity kind, so that column is always `-`.
fn plain_status(t: &Timer) -> String {
    let word = state_word(t);
    if word == "none" {
        return word.into();
    }
    let mut line = format!(
        "{word} {} {} {} - \"{}\"",
        t.elapsed_seconds.unwrap_or(0),
        t.mode.as_deref().unwrap_or("stopwatch"),
        t.activity_id
            .map_or_else(|| "-".into(), |id| id.to_string()),
        t.label.as_deref().unwrap_or_default(),
    );
    if let ("work" | "break", Some(n)) = (word, t.intervals_completed) {
        line.push_str(&format!(" intervals_completed={n}"));
    }
    if word == "idle" {
        if let Some(mark) = t.last_interacted_at {
            let idle_s = (jiff::Timestamp::now().as_second() - mark.as_second()).max(0);
            line.push_str(&format!(" idle_s={idle_s}"));
        }
    }
    if word == "over" {
        if let Some(planned) = t.planned_minutes {
            line.push_str(&format!(" planned_s={}", planned as i64 * 60));
        }
    }
    line
}

fn short_status(t: &Timer, palette: Palette) -> String {
    let word = state_word(t);
    if word == "none" {
        return String::new();
    }
    format!(
        "{} {}",
        TimerState::of(t).mark().painted(palette),
        fmt_elapsed(t.elapsed_seconds.unwrap_or(0))
    )
}

fn human_line(t: &Timer, palette: Palette) -> String {
    let word = state_word(t);
    let glyph = TimerState::of(t).mark().painted(palette);
    if word == "none" {
        return format!("{glyph} nothing running");
    }
    let elapsed = fmt_elapsed(t.elapsed_seconds.unwrap_or(0));
    let title = t.label.as_deref().unwrap_or("untitled");
    let verb = match word {
        "running" => "tracking",
        "work" => "focus",
        "idle" => "idle — reclaim pending",
        "over" => "over — past the plan",
        other => other,
    };
    let since = t
        .started_at
        .map(|ts| {
            let local = ts.to_zoned(jiff::tz::TimeZone::system());
            format!("  (since {})", local.strftime("%H:%M"))
        })
        .unwrap_or_default();
    format!("{glyph} {verb}  {elapsed}  {title}{since}")
}

fn json_read(t: &Timer) -> serde_json::Value {
    let word = state_word(t);
    if word == "none" {
        return serde_json::json!({ "state": "none" });
    }
    serde_json::json!({
        "state": word,
        "mode": t.mode.as_deref().unwrap_or("stopwatch"),
        "phase": t.phase,
        "intervals_completed": t.intervals_completed,
        "activity": t.activity_id.map(|id| serde_json::json!({
            "id": id,
            "title": t.label,
        })),
        "started_at": t.started_at.map(|ts| ts.to_string()),
        "last_interacted_at": t.last_interacted_at.map(|ts| ts.to_string()),
        "elapsed_s": t.elapsed_seconds.unwrap_or(0),
        "idle": t.idle.unwrap_or(false),
        "over": t.over,
        "planned_minutes": t.planned_minutes,
        "logged_minutes": t.logged_minutes,
    })
}

fn problem_text(title: &str, detail: &str) -> String {
    if detail.is_empty() {
        title.to_string()
    } else {
        detail.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{drawn, piped};
    use url::Url;
    use wiremock::matchers::{body_json, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> ApiClient {
        ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "tok".into())
    }

    fn timer(json: serde_json::Value) -> Timer {
        serde_json::from_value(json).unwrap()
    }

    /// A per-test scratch dir so the queue and read cache never touch the
    /// shared XDG state.
    fn scratch() -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "engineer-timer-cli-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn queued_at(api: &ApiClient, dir: &std::path::Path) -> QueuedClient {
        QueuedClient::with_paths(
            api,
            crate::queue::QueueStore::at(dir.join("queue.json")),
            dir.join("timer-cache.json"),
        )
    }

    /// `dispatch` with an isolated, empty queue — what most tests need.
    async fn run_dispatch(
        api: &ApiClient,
        cmd: Option<TimerCmd>,
        json: bool,
        palette: Palette,
    ) -> Result<Outcome, ApiError> {
        let dir = scratch();
        let queued = queued_at(api, &dir);
        dispatch(api, &queued, cmd, json, palette).await
    }

    #[test]
    fn state_words_cover_every_face() {
        assert_eq!(
            state_word(&timer(serde_json::json!({"running": false}))),
            "none"
        );
        assert_eq!(
            state_word(&timer(serde_json::json!({"running": true}))),
            "running"
        );
        assert_eq!(
            state_word(&timer(serde_json::json!({"running": true, "paused": true}))),
            "paused"
        );
        // Idle outranks paused: a reclaim decision is pending either way.
        assert_eq!(
            state_word(&timer(
                serde_json::json!({"running": true, "paused": true, "idle": true})
            )),
            "idle"
        );
        assert_eq!(
            state_word(&timer(
                serde_json::json!({"running": true, "mode": "focus", "phase": "work"})
            )),
            "work"
        );
        assert_eq!(
            state_word(&timer(
                serde_json::json!({"running": true, "mode": "focus", "phase": "break"})
            )),
            "break"
        );
    }

    #[test]
    fn exit_codes_answer_is_it_counting() {
        let code = |v| exit_code(&timer(v));
        assert_eq!(code(serde_json::json!({"running": false})), 1);
        assert_eq!(code(serde_json::json!({"running": true})), 0);
        assert_eq!(
            code(serde_json::json!({"running": true, "mode": "focus", "phase": "work"})),
            0
        );
        assert_eq!(code(serde_json::json!({"running": true, "idle": true})), 3);
        assert_eq!(
            code(serde_json::json!({"running": true, "paused": true})),
            4
        );
        assert_eq!(
            code(serde_json::json!({"running": true, "mode": "focus", "phase": "break"})),
            4
        );
    }

    #[test]
    fn over_outranks_running_but_not_breaks() {
        let over = timer(serde_json::json!({
            "running": true, "bound": true, "over": true,
            "planned_minutes": 120, "elapsed_seconds": 8320
        }));
        assert_eq!(state_word(&over), "over");
        assert_eq!(exit_code(&over), 0, "over is still counting");
        assert!(plain_status(&over).contains("planned_s=7200"));

        // A break isn't counting — it wins over the amber alarm.
        let on_break = timer(serde_json::json!({
            "running": true, "mode": "focus", "phase": "break", "over": true
        }));
        assert_eq!(state_word(&on_break), "break");
    }

    #[test]
    fn plain_status_uses_placeholders_when_unbound() {
        let line = plain_status(&timer(serde_json::json!({
            "running": true, "elapsed_seconds": 431
        })));
        assert_eq!(line, "running 431 stopwatch - - \"\"");
    }

    #[test]
    fn plain_status_carries_focus_extras() {
        let line = plain_status(&timer(serde_json::json!({
            "running": true, "elapsed_seconds": 1928, "mode": "focus",
            "phase": "work", "intervals_completed": 2,
            "activity_id": 9, "label": "Implement Raft"
        })));
        assert_eq!(
            line,
            "work 1928 focus 9 - \"Implement Raft\" intervals_completed=2"
        );
    }

    #[test]
    fn short_status_is_empty_when_nothing_runs() {
        assert_eq!(
            short_status(&timer(serde_json::json!({"running": false})), piped()),
            ""
        );
        assert_eq!(
            short_status(
                &timer(serde_json::json!({"running": true, "elapsed_seconds": 3134})),
                piped()
            ),
            format!("{} 52:14", drawn(TimerState::Running.mark()))
        );
    }

    #[tokio::test]
    async fn json_read_reports_state_and_elapsed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "bound": true, "activity_id": 9,
                "label": "Read DDIA ch.7", "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let outcome = run_dispatch(&client(&server), None, true, piped())
            .await
            .unwrap();
        assert_eq!(outcome.code, 0);
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["state"], "running");
        assert_eq!(v["elapsed_s"], 3134);
        assert_eq!(v["activity"]["id"], 9);
    }

    #[tokio::test]
    async fn start_fuzzy_binds_via_candidates() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer/candidates"))
            .and(query_param("q", "raft"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                { "id": 42, "title": "Implement Raft leader election" }
            ])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer"))
            .and(body_json(serde_json::json!({ "activity_id": 42 })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "running": true, "bound": true, "activity_id": 42,
                "label": "Implement Raft leader election"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Start {
                query: Some("raft".into()),
                switch: false,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 0);
        assert!(outcome.out[0].contains("started"));
    }

    #[tokio::test]
    async fn start_conflict_refuses_and_names_the_running_timer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(409).set_body_json(serde_json::json!({
                "title": "Conflict", "detail": "a timer is already running"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "label": "Read DDIA ch.7", "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Start {
                query: None,
                switch: false,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("already tracking Read DDIA ch.7"));
        assert!(outcome.err[0].contains("--switch"));
    }

    #[tokio::test]
    async fn toggle_resumes_a_paused_timer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "paused": true, "elapsed_seconds": 600
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer/resume"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "paused": false, "elapsed_seconds": 600
            })))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(&client(&server), Some(TimerCmd::Toggle), false, piped())
            .await
            .unwrap();
        assert_eq!(outcome.code, 0);
        assert!(outcome.out[0].contains("resumed"));
    }

    #[tokio::test]
    async fn discard_past_two_minutes_requires_force() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 2460
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(204))
            .expect(0) // refused before the delete
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Discard { force: false }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("--force"));
    }

    #[tokio::test]
    async fn discard_force_deletes_the_timer() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 2460
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Discard { force: true }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 0);
        assert!(outcome.out[0].contains("discarded"));
    }

    #[tokio::test]
    async fn settings_json_mirrors_the_server_payload() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer/settings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "timer_mode": "stopwatch",
                "focus_work_minutes": 50,
                "focus_short_break_minutes": 10,
                "focus_long_break_minutes": 20,
                "focus_long_break_every": 4,
                "idle_guard_enabled": true,
                "idle_threshold_minutes": 15,
                "idle_default_reclaim": "trim",
                "audit_long_hours": 6,
                "audit_short_seconds": 60,
                "audit_badge_enabled": true,
                "overrun_ping_enabled": true
            })))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(&client(&server), Some(TimerCmd::Settings), true, piped())
            .await
            .unwrap();
        assert_eq!(outcome.code, 0);
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["focus_work_minutes"], 50);
        assert_eq!(v["idle_default_reclaim"], "trim");
        assert_eq!(v["overrun_ping_enabled"], true);
    }

    #[tokio::test]
    async fn a_non_transport_read_error_propagates_instead_of_the_offline_fallback() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let api = client(&server);
        let dir = scratch();
        crate::timer_cache::store_at(
            &dir.join("timer-cache.json"),
            &timer(serde_json::json!({ "running": true, "elapsed_seconds": 60 })),
        );
        let queued = queued_at(&api, &dir);

        assert!(dispatch(&api, &queued, None, true, piped()).await.is_err());
    }

    #[tokio::test]
    async fn start_switch_names_the_timer_it_stopped() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "bound": true, "label": "Read DDIA ch.7", "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer"))
            .and(body_json(serde_json::json!({ "switch": true })))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "running": true, "bound": false
            })))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Start {
                query: None,
                switch: true,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 0);
        assert_eq!(
            outcome.out[0],
            format!(
                "{} stopped & saved Read DDIA ch.7",
                drawn(WorkState::Ended.mark())
            )
        );
        assert!(outcome.out[1].contains("started"), "{:?}", outcome.out);
    }

    /// `stop --reclaim` against a live server, returning the outcome and the
    /// request paths in the order they arrived.
    async fn stop_with_reclaim(verb: &str, reclaim: ResponseTemplate) -> (Outcome, Vec<String>) {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer/reclaim"))
            .and(body_json(serde_json::json!({ "verb": verb })))
            .respond_with(reclaim)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer/stop"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stopped": true, "activity_id": 9, "segment_id": 41, "minutes": 25
            })))
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Stop {
                reclaim: Some(verb.into()),
            }),
            false,
            piped(),
        )
        .await
        .unwrap();
        let paths = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.url.path().to_string())
            .collect();
        (outcome, paths)
    }

    #[tokio::test]
    async fn stop_with_reclaim_trim_settles_the_idle_tail_before_saving() {
        let (outcome, paths) = stop_with_reclaim(
            "trim",
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "bound": true, "paused_seconds": 5220, "idle": false
            })),
        )
        .await;
        assert_eq!(outcome.code, 0);
        assert_eq!(paths, vec!["/api/v1/timer/reclaim", "/api/v1/timer/stop"]);
        assert!(outcome.out[0].contains("segment 41"), "{:?}", outcome.out);
    }

    #[tokio::test]
    async fn stop_with_reclaim_stop_saves_once_at_the_last_input() {
        let (outcome, paths) = stop_with_reclaim(
            "stop",
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "stopped": true, "activity_id": 9, "segment_id": 40, "minutes": 74
            })),
        )
        .await;
        assert_eq!(outcome.code, 0);
        assert_eq!(paths, vec!["/api/v1/timer/reclaim"], "no second save");
        assert!(
            outcome.out[0].contains("ended at the last input"),
            "{:?}",
            outcome.out
        );
    }

    #[tokio::test]
    async fn a_refused_reclaim_never_falls_through_to_a_save() {
        let (outcome, paths) = stop_with_reclaim(
            "trim",
            ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "title": "Not Found", "detail": ""
            })),
        )
        .await;
        assert_eq!(outcome.code, 1);
        assert_eq!(paths, vec!["/api/v1/timer/reclaim"]);
    }

    #[tokio::test]
    async fn stop_unbound_refuses_with_a_hint() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer/stop"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "title": "Unprocessable", "detail": "timer is not bound to an activity"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let outcome = run_dispatch(
            &client(&server),
            Some(TimerCmd::Stop { reclaim: None }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("bind or discard first"));
    }

    // ------------------------------------------------- offline writes

    fn dead_api() -> ApiClient {
        ApiClient::with_token(Url::parse("http://127.0.0.1:1/").unwrap(), "tok".into())
    }

    #[tokio::test]
    async fn offline_pause_queues_and_says_so() {
        let api = dead_api();
        let dir = scratch();
        crate::timer_cache::store_at(
            &dir.join("timer-cache.json"),
            &timer(serde_json::json!({
                "running": true, "bound": true, "elapsed_seconds": 2832,
                "label": "systems"
            })),
        );
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(&api, &queued, Some(TimerCmd::Pause), false, piped())
            .await
            .unwrap();
        assert_eq!(outcome.code, 0, "the keystroke is never refused offline");
        assert!(outcome.out[0].contains("paused"));
        assert!(outcome.out[0].contains("queued (offline)"));
        assert_eq!(queued.queue_summary().depth, 1);
    }

    #[tokio::test]
    async fn offline_read_renders_the_folded_local_clock() {
        let api = dead_api();
        let dir = scratch();
        let now = jiff::Timestamp::now();
        let started = jiff::Timestamp::from_second(now.as_second() - 1000).unwrap();
        crate::timer_cache::store_at(
            &dir.join("timer-cache.json"),
            &timer(serde_json::json!({
                "running": true, "bound": true, "activity_id": 9, "label": "systems",
                "started_at": started.to_string(), "elapsed_seconds": 0
            })),
        );
        // A pause queued 40s ago freezes the folded clock at 960s.
        crate::queue::QueueStore::at(dir.join("queue.json"))
            .enqueue(crate::queue::IntentKind::TimerPause {
                at: jiff::Timestamp::from_second(now.as_second() - 40).unwrap(),
            })
            .unwrap();
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(&api, &queued, None, true, piped()).await.unwrap();
        assert_eq!(outcome.code, 4, "the effective timer is paused");
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["state"], "paused");
        assert_eq!(v["elapsed_s"], 960, "frozen at the queued pause moment");
        assert_eq!(v["stale"], true);
        assert_eq!(v["queued"], true);
        assert_eq!(v["queue_depth"], 1);

        // The cache stays server-truth-only: the fold is never written back.
        let cached = crate::timer_cache::load_at(&dir.join("timer-cache.json")).unwrap();
        assert!(!cached.timer.paused, "no provisional state in the cache");
        assert_eq!(cached.timer.elapsed_seconds, Some(0));
    }

    #[tokio::test]
    async fn offline_short_status_keeps_counting_with_the_stale_marker() {
        let api = dead_api();
        let dir = scratch();
        let started =
            jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() - 3134).unwrap();
        crate::timer_cache::store_at(
            &dir.join("timer-cache.json"),
            &timer(serde_json::json!({
                "running": true, "started_at": started.to_string(), "elapsed_seconds": 100
            })),
        );
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Status { short: true }),
            false,
            piped(),
        )
        .await
        .unwrap();
        // The clock advanced past the stale snapshot figure (100s) via the
        // started_at arithmetic — offline is not frozen — and wears the `~`.
        assert!(
            outcome.out[0].starts_with(&format!("{} 52:1", drawn(TimerState::Running.mark()))),
            "{}",
            outcome.out[0]
        );
        assert!(outcome.out[0].ends_with(" ~"), "{}", outcome.out[0]);
    }

    #[tokio::test]
    async fn json_read_carries_the_queue_fields() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        queued_seed(&dir, 2);

        let outcome = dispatch(&api, &queued, None, true, piped()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["queued"], true);
        assert_eq!(v["queue_depth"], 2);
        assert_eq!(
            v["stale"],
            serde_json::Value::Null,
            "live read is not stale"
        );
    }

    #[tokio::test]
    async fn short_status_wears_the_queued_count() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        queued_seed(&dir, 3);
        // Hold the replay lock so the read's automatic drain skips — this
        // test is about the marker, not the replay.
        let store = QueueStore::at(dir.join("queue.json"));
        let _guard = store.try_replay_lock().unwrap().expect("free lock");

        let short = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Status { short: true }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(
            short.out[0],
            format!(
                "{} 52:14 {}3",
                drawn(TimerState::Running.mark()),
                drawn(QueueState::Backlog.mark())
            )
        );

        let plain = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Status { short: false }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert!(plain.out[0].ends_with(" queued=3"), "{}", plain.out[0]);
    }

    #[tokio::test]
    async fn a_successful_read_drains_the_queue() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/timer/pause"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "paused": true
            })))
            .expect(2)
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        queued_seed(&dir, 2);

        let outcome = dispatch(&api, &queued, None, false, piped()).await.unwrap();
        assert_eq!(outcome.code, 0);
        assert_eq!(
            queued.queue_summary().depth,
            0,
            "the read's success triggered the drain"
        );
        assert!(
            !outcome.out[0].contains("queued"),
            "the drained queue no longer wears the marker: {}",
            outcome.out[0]
        );
    }

    // ------------------------------------------- offline headless verbs

    use crate::queue::{IntentKind, QueueStore};

    /// Seed a running (optionally paused) bound timer in the read cache, anchored
    /// `elapsed_s` seconds ago so the folded clock reads that exact elapsed.
    fn seed_running(dir: &std::path::Path, elapsed_s: i64, paused: bool) {
        let now = jiff::Timestamp::now();
        let started = jiff::Timestamp::from_second(now.as_second() - elapsed_s).unwrap();
        crate::timer_cache::store_at(
            &dir.join("timer-cache.json"),
            &timer(serde_json::json!({
                "running": true, "paused": paused, "bound": true, "activity_id": 9,
                "label": "systems", "started_at": started.to_string(), "elapsed_seconds": 0
            })),
        );
    }

    fn pending(dir: &std::path::Path) -> Vec<crate::queue::Intent> {
        QueueStore::at(dir.join("queue.json")).pending().unwrap()
    }

    #[tokio::test]
    async fn offline_bare_start_queues_a_provisional_clock() {
        let api = dead_api();
        let dir = scratch();
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Start {
                query: None,
                switch: false,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 0, "a bare offline start is never refused");
        assert!(outcome.out[0].contains("started"), "{}", outcome.out[0]);
        assert!(outcome.out[0].contains("0:00:00"), "{}", outcome.out[0]);
        assert!(
            outcome.out[0].contains("queued (offline)"),
            "{}",
            outcome.out[0]
        );
        let intents = pending(&dir);
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].kind.word(), "start");
    }

    #[tokio::test]
    async fn an_offline_switch_names_the_folded_timer_it_stops() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 600, false);
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Start {
                query: None,
                switch: true,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.code, 0);
        assert_eq!(
            outcome.out[0],
            format!("{} stopped & saved systems", drawn(WorkState::Ended.mark()))
        );
    }

    #[tokio::test]
    async fn the_human_read_offline_says_how_old_the_last_known_clock_is() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 600, false);
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(&api, &queued, None, false, piped()).await.unwrap();
        assert!(
            outcome.out[0].contains("· offline (last known "),
            "{}",
            outcome.out[0]
        );
    }

    #[tokio::test]
    async fn offline_query_start_refuses_it_cannot_resolve() {
        let api = dead_api();
        let dir = scratch();
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Start {
                query: Some("raft".into()),
                switch: false,
            }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("can't resolve \"raft\""));
        assert!(outcome.err[0].contains("start bare"));
        assert_eq!(
            queued.queue_summary().depth,
            0,
            "a refusal enqueues nothing"
        );
    }

    #[tokio::test]
    async fn offline_stop_prints_the_queued_save_and_carries_local_elapsed() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 2700, false); // 45 minutes
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Stop { reclaim: None }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 0);
        assert_eq!(
            outcome.out[0],
            format!(
                "{} saved 45m  · queued (offline)",
                drawn(WorkState::Ended.mark())
            ),
            "the provisional save mirrors the confirmed line, marked queued"
        );
        assert!(
            !outcome.out[0].contains("segment"),
            "no provisional id shown"
        );
        assert!(
            !outcome.out[0].contains("-1"),
            "no negative sentinel leaked"
        );

        let intents = pending(&dir);
        assert_eq!(intents[0].kind.word(), "stop");
        match &intents[0].kind {
            IntentKind::TimerStop {
                local_elapsed_s, ..
            } => assert!(
                (2699..=2701).contains(local_elapsed_s),
                "the stop carries the folded local elapsed: {local_elapsed_s}"
            ),
            other => panic!("expected a stop intent, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn offline_stop_reclaim_refuses_live_only() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 2700, false);
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Stop {
                reclaim: Some("trim".into()),
            }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("reclaim needs the server's idle verdict"));
        assert_eq!(queued.queue_summary().depth, 0, "no stop was queued");
    }

    #[tokio::test]
    async fn offline_toggle_pauses_then_resumes() {
        // Running → toggle pauses.
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 600, false);
        let queued = queued_at(&api, &dir);
        let paused = dispatch(&api, &queued, Some(TimerCmd::Toggle), false, piped())
            .await
            .unwrap();
        assert_eq!(paused.code, 0);
        assert!(paused.out[0].contains("paused"), "{}", paused.out[0]);
        assert!(paused.out[0].contains("queued (offline)"));
        assert_eq!(pending(&dir)[0].kind.word(), "pause");

        // Paused → toggle resumes (fresh queue + cache).
        let dir = scratch();
        seed_running(&dir, 600, true);
        let queued = queued_at(&api, &dir);
        let resumed = dispatch(&api, &queued, Some(TimerCmd::Toggle), false, piped())
            .await
            .unwrap();
        assert_eq!(resumed.code, 0);
        assert!(resumed.out[0].contains("resumed"), "{}", resumed.out[0]);
        assert!(resumed.out[0].contains("queued (offline)"));
        assert_eq!(pending(&dir)[0].kind.word(), "resume");
    }

    #[tokio::test]
    async fn offline_bind_refuses_it_cannot_resolve() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 600, false);
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Bind {
                query: "raft".into(),
            }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 1);
        assert!(outcome.err[0].contains("can't resolve \"raft\""));
        assert_eq!(queued.queue_summary().depth, 0, "no bind was queued");
    }

    #[tokio::test]
    async fn offline_discard_under_the_fence_queues_the_delete() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 30, false); // under the ~2 minute fence
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Discard { force: false }),
            false,
            piped(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.code, 0);
        assert!(outcome.out[0].contains("discarded"), "{}", outcome.out[0]);
        assert!(outcome.out[0].contains("queued (offline)"));
        assert_eq!(pending(&dir)[0].kind.word(), "discard");
    }

    #[tokio::test]
    async fn offline_discard_over_the_fence_needs_force() {
        let api = dead_api();
        let dir = scratch();
        seed_running(&dir, 2700, false); // 45 minutes — over the fence
        let queued = queued_at(&api, &dir);

        let refused = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Discard { force: false }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(refused.code, 1);
        assert!(refused.err[0].contains("--force"), "{}", refused.err[0]);
        assert_eq!(
            queued.queue_summary().depth,
            0,
            "the fence refuses before queueing"
        );

        let forced = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Discard { force: true }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert_eq!(forced.code, 0);
        assert!(forced.out[0].contains("discarded"));
        assert!(forced.out[0].contains("queued (offline)"));
        assert_eq!(pending(&dir)[0].kind.word(), "discard");
    }

    fn queued_seed(dir: &std::path::Path, n: usize) {
        let store = crate::queue::QueueStore::at(dir.join("queue.json"));
        for _ in 0..n {
            store
                .enqueue(crate::queue::IntentKind::TimerPause {
                    at: jiff::Timestamp::now(),
                })
                .unwrap();
        }
    }

    // -------------------------------------------- divergence surfacing

    /// Seed the queue with a diverged pause and a pending resume behind it.
    fn diverged_seed(dir: &std::path::Path) {
        let store = QueueStore::at(dir.join("queue.json"));
        store
            .enqueue(IntentKind::TimerPause {
                at: jiff::Timestamp::now(),
            })
            .unwrap();
        store
            .enqueue(IntentKind::TimerResume {
                at: jiff::Timestamp::now(),
            })
            .unwrap();
        store
            .mutate(|doc| {
                doc.intents_mut()[0].state = crate::queue::IntentState::Diverged {
                    status: 409,
                    title: "Conflict".into(),
                    detail: "a timer is already running".into(),
                    type_uri: None,
                    errors: vec![],
                    code: None,
                    conflict: Default::default(),
                };
            })
            .unwrap();
    }

    #[tokio::test]
    async fn json_read_flags_a_waiting_divergence() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        diverged_seed(&dir);

        let outcome = dispatch(&api, &queued, None, true, piped()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["diverged"], true);
        assert_eq!(v["queued"], true);
        assert_eq!(v["queue_depth"], 2, "diverged + pending are both in play");

        let plain = dispatch(&api, &queued, None, false, piped()).await.unwrap();
        assert!(
            plain.out[0].contains("diverged — resolve in engineer queue"),
            "{}",
            plain.out[0]
        );
    }

    #[tokio::test]
    async fn plain_status_carries_the_diverged_extra() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        diverged_seed(&dir);

        let outcome = dispatch(
            &api,
            &queued,
            Some(TimerCmd::Status { short: false }),
            false,
            piped(),
        )
        .await
        .unwrap();
        assert!(
            outcome.out[0].ends_with(" queued=2 diverged=1"),
            "{}",
            outcome.out[0]
        );
    }

    #[tokio::test]
    async fn a_calm_queue_reads_undiverged() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);

        let outcome = dispatch(&api, &queued, None, true, piped()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["diverged"], false);
        assert_eq!(v["queued"], false);
    }

    #[tokio::test]
    async fn parked_intents_never_count_as_queued() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 3134
            })))
            .mount(&server)
            .await;

        let api = client(&server);
        let dir = scratch();
        let queued = queued_at(&api, &dir);
        let store = QueueStore::at(dir.join("queue.json"));
        store
            .enqueue(IntentKind::TimerPause {
                at: jiff::Timestamp::now(),
            })
            .unwrap();
        store
            .mutate(|doc| {
                doc.intents_mut()[0].state = crate::queue::IntentState::Parked {
                    reason: "took server · Conflict".into(),
                };
            })
            .unwrap();

        let outcome = dispatch(&api, &queued, None, true, piped()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&outcome.out[0]).unwrap();
        assert_eq!(v["queued"], false, "parked is kept for review, not queued");
        assert_eq!(v["queue_depth"], 0);
        assert_eq!(v["diverged"], false);
    }

    #[tokio::test]
    async fn every_timer_verb_piped_prints_no_private_use_codepoint() {
        use crate::ui::theme::tests::{assert_no_private_use, piped_declaring};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "running": true, "elapsed_seconds": 2460, "bound": true, "label": "systems"
            })))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/timer"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        let mut printed = Vec::new();
        for declared in [None, Some(cli_ui::GlyphForm::Nerd)] {
            let palette = piped_declaring(declared);
            let mut lines = Vec::new();
            for cmd in [
                None,
                Some(TimerCmd::Status { short: true }),
                Some(TimerCmd::Status { short: false }),
                Some(TimerCmd::Discard { force: true }),
            ] {
                let out = run_dispatch(&client(&server), cmd, false, palette)
                    .await
                    .unwrap();
                lines.extend(out.out);
            }
            assert_no_private_use(&lines);
            printed.push(lines);
        }
        assert_eq!(
            printed[0], printed[1],
            "declaring the icon font changes nothing piped"
        );
        assert!(printed[0]
            .iter()
            .any(|l| l.contains(drawn(TimerState::Running.mark()))));
    }

    #[test]
    fn a_headless_verb_on_a_terminal_draws_the_chosen_form() {
        use crate::ui::tokens::GLYPH_STATUS_RUN;
        let running = timer(serde_json::json!({"running": true, "elapsed_seconds": 3134}));
        for (declared, mark) in [
            (None, GLYPH_STATUS_RUN.nerd),
            (Some(cli_ui::GlyphForm::Nerd), GLYPH_STATUS_RUN.nerd),
            (Some(cli_ui::GlyphForm::Unicode), GLYPH_STATUS_RUN.unicode),
            (Some(cli_ui::GlyphForm::Ascii), GLYPH_STATUS_RUN.ascii),
        ] {
            let palette = Palette::decide(true, None, declared, [None, None, Some("en_GB.UTF-8")]);
            let line = short_status(&running, palette);
            assert!(
                line.contains(&format!("{mark}\x1b[0m 52:14"))
                    || line.contains(&format!("{mark} 52:14")),
                "{declared:?}: {line:?}"
            );
        }
    }

    #[test]
    fn a_headless_verb_piped_prints_unicode_unless_ascii_is_declared_or_the_locale_is_not_utf8() {
        use crate::ui::tokens::GLYPH_STATUS_RUN;
        use cli_ui::GlyphForm::{Ascii, Nerd, Unicode};
        let running = timer(serde_json::json!({"running": true, "elapsed_seconds": 3134}));
        let utf8 = Some("en_GB.UTF-8");
        for (declared, lang, mark) in [
            (None, utf8, GLYPH_STATUS_RUN.unicode),
            (Some(Nerd), utf8, GLYPH_STATUS_RUN.unicode),
            (Some(Unicode), utf8, GLYPH_STATUS_RUN.unicode),
            (Some(Ascii), utf8, GLYPH_STATUS_RUN.ascii),
            (None, Some("C"), GLYPH_STATUS_RUN.ascii),
            (Some(Nerd), Some("C"), GLYPH_STATUS_RUN.ascii),
        ] {
            let piped = Palette::decide(false, None, declared, [None, None, lang]);
            assert_eq!(
                short_status(&running, piped),
                format!("{mark} 52:14"),
                "{declared:?} under {lang:?}"
            );
        }
    }
}
