//! Headless `engineer inbox` — triage the assisted-capture drafts (the terminal-surface record).

use std::io::{IsTerminal, Write};

use clap::{Args, Subcommand};
use color_eyre::eyre::Result;
use jiff::Timestamp;

use crate::api::{ApiClient, ApiError, CaptureSource, Task};
use crate::auth::TokenProvider;
use crate::config::Config;
use crate::messages;
use crate::ui::marks::{Act, Severity, SourceState};
use crate::ui::theme::{paint, Ink, Palette};

/// Shared with the TUI inbox screen, so both surfaces confirm a verb in one word.
pub const ACCEPTED: &str = "accepted";
pub const REJECTED: &str = "rejected";
pub const ACKNOWLEDGED: &str = "acknowledged";

pub const ALREADY_MOVED_ON: &str = "this draft already moved on — inbox re-read";

#[derive(Args)]
pub struct InboxArgs {
    /// Emit JSON (an array for the list, an object for a single task).
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Option<InboxCmd>,
}

#[derive(Subcommand)]
enum InboxCmd {
    /// Accept a draft — writes the activity (the server's `complete`).
    Accept { id: i64 },
    /// Reject a draft, with an optional reason.
    Reject {
        id: i64,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Mark a draft seen — keep it for later.
    Ack { id: i64 },
    /// Show one draft in full.
    Show { id: i64 },
    /// List the capture sources the server offers (git, calendar, agent) and their connect state.
    Sources,
    /// Connect a source — prints its trust statement first, then connects. Needs
    /// `--yes` non-interactively, or confirms on a TTY. The calendar takes
    /// `--feed-url`.
    Connect {
        /// The source key, as `inbox sources` lists it (`git`, `calendar`, `agent`).
        key: String,
        #[arg(long = "feed-url")]
        feed_url: Option<String>,
        /// Skip the confirm — connect straight away (required off a TTY).
        #[arg(long)]
        yes: bool,
    },
    /// Disconnect a source — stops new drafts; captured drafts are kept.
    Disconnect { key: String },
    /// Enqueue a scan for a connected source.
    Sync { key: String },
}

pub async fn run(cfg: &Config, args: InboxArgs) -> Result<i32> {
    let provider = TokenProvider::new(cfg.clone()).await?;
    let token = provider.access_token().await?;
    let api = ApiClient::with_token(cfg.api_url.clone(), token);
    let palette = Palette::headless(cfg.ui.glyphs);

    // The interactive confirm can't go through the buffered `dispatch`: the
    // trust statement must be flushed before the y/N is read.
    if let Some(InboxCmd::Connect {
        key,
        feed_url,
        yes: false,
    }) = &args.cmd
    {
        if std::io::stdin().is_terminal() {
            return connect_interactive(&api, key, feed_url.as_deref(), args.json, palette).await;
        }
    }

    let outcome = dispatch(&api, args.cmd, args.json, palette).await;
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
    fn lines(out: Vec<String>) -> Self {
        Self {
            out,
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

    fn refuse_after(out: Vec<String>, reason: impl Into<String>) -> Self {
        Self {
            out,
            err: vec![reason.into()],
            code: 1,
        }
    }
}

async fn dispatch(api: &ApiClient, cmd: Option<InboxCmd>, json: bool, palette: Palette) -> Outcome {
    match cmd {
        None => list(api, json, palette).await,
        Some(InboxCmd::Accept { id }) => {
            act(api.complete_task(id).await, ACCEPTED, id, json, palette)
        }
        Some(InboxCmd::Reject { id, reason }) => act(
            api.reject_task(id, reason).await,
            REJECTED,
            id,
            json,
            palette,
        ),
        Some(InboxCmd::Ack { id }) => act(
            api.acknowledge_task(id).await,
            ACKNOWLEDGED,
            id,
            json,
            palette,
        ),
        Some(InboxCmd::Show { id }) => match api.get_task(id).await {
            Ok(t) if json => Outcome::ok(to_json(&t)),
            Ok(t) => Outcome::lines(show_lines(&t, palette)),
            Err(e) => refuse_problem(e),
        },
        Some(InboxCmd::Sources) => sources(api, json, palette).await,
        // `yes` is the resolved gate here: `run` routes an interactive TTY
        // confirm to `connect_interactive` and only reaches this arm
        // non-interactively (so `--yes` is the whole gate).
        Some(InboxCmd::Connect { key, feed_url, yes }) => {
            connect_dispatch(api, &key, feed_url.as_deref(), yes, json, palette).await
        }
        Some(InboxCmd::Disconnect { key }) => disconnect(api, &key, json, palette).await,
        Some(InboxCmd::Sync { key }) => sync(api, &key, json, palette).await,
    }
}

async fn list(api: &ApiClient, json: bool, palette: Palette) -> Outcome {
    let tasks = match api.list_pending_tasks().await {
        Ok(t) => t,
        Err(e) => return refuse_problem(e),
    };
    if json {
        return Outcome::ok(to_json(&tasks));
    }
    if tasks.is_empty() {
        let clear = Severity::Success.mark();
        return Outcome::ok(paint(
            &format!("inbox clear {}", clear.text(&palette)),
            clear.ink,
            palette,
        ));
    }
    let mut out = vec![paint(
        &format!("{} pending", tasks.len()),
        Ink::Muted,
        palette,
    )];
    out.extend(tasks.iter().map(|t| task_line(t, palette)));
    Outcome::lines(out)
}

fn act(
    result: Result<Task, ApiError>,
    verb: &str,
    id: i64,
    json: bool,
    palette: Palette,
) -> Outcome {
    match result {
        Ok(t) if json => Outcome::ok(to_json(&t)),
        Ok(_) => {
            let act = match verb {
                "rejected" => Act::Ended,
                "accepted" => Act::Done,
                _ => Act::Changed,
            };
            Outcome::ok(format!("{} {verb} #{id}", act.mark().painted(palette)))
        }
        Err(ApiError::Problem { status: 422, .. }) => {
            Outcome::refuse(format!("#{id} already moved on — re-run `engineer inbox`"))
        }
        Err(e) => refuse_problem(e),
    }
}

// ---- the git-source connect flow (`/api/v1/capture/sources`, engineer's api-wire record)

async fn sources(api: &ApiClient, json: bool, palette: Palette) -> Outcome {
    let sources = match api.list_capture_sources().await {
        Ok(s) => s,
        Err(e) => return Outcome::refuse(problem_reason(e)),
    };
    if json {
        return Outcome::ok(to_json(&sources));
    }
    if sources.is_empty() {
        return Outcome::ok("no capture sources");
    }
    let mut out = Vec::new();
    for s in &sources {
        out.push(format!("{}  {}", source_state(s, palette), s.name));
        match &s.requirement {
            Some(req) => {
                let mut hint = format!("    {}", req.detail);
                if let Some(url) = &req.url {
                    hint.push_str(&format!(" → {url}"));
                }
                out.push(paint(&hint, Ink::Muted, palette));
            }
            None => out.push(paint(
                &format!("    reads {}", s.trust.reads),
                Ink::Muted,
                palette,
            )),
        }
    }
    Outcome::lines(out)
}

async fn connect_dispatch(
    api: &ApiClient,
    key: &str,
    feed_url: Option<&str>,
    proceed: bool,
    json: bool,
    palette: Palette,
) -> Outcome {
    let source = match load_source(api, key).await {
        Ok(Ok(s)) => s,
        Ok(Err(known)) => return Outcome::refuse(known),
        Err(e) => return refuse_problem(e),
    };

    // `--json` callers read the trust statement from `sources --json`.
    let mut out = if json {
        Vec::new()
    } else {
        trust_lines(&source, palette)
    };

    if !source.connectable {
        out.extend(requirement_lines(&source, palette));
        return Outcome::refuse_after(
            out,
            format!(
                "{} can't connect yet — connect GitHub on the web first",
                source.name
            ),
        );
    }
    if !proceed {
        return Outcome::refuse_after(
            out,
            "not connected — re-run with --yes to confirm (trust statement above)",
        );
    }

    match api.connect_capture_source(key, feed_url).await {
        Ok(s) if json => Outcome::ok(to_json(&s)),
        Ok(s) => {
            out.push(format!(
                "{} {}",
                Act::Done.mark().painted(palette),
                messages::source_connected(&s.key, &s.name)
            ));
            Outcome::lines(out)
        }
        Err(e) => Outcome::refuse_after(out, connect_problem(e)),
    }
}

async fn connect_interactive(
    api: &ApiClient,
    key: &str,
    feed_url: Option<&str>,
    json: bool,
    palette: Palette,
) -> Result<i32> {
    let source = match load_source(api, key).await {
        Ok(Ok(s)) => s,
        Ok(Err(known)) => {
            eprintln!("{known}");
            return Ok(1);
        }
        Err(e) => {
            eprintln!("{}", problem_reason(e));
            return Ok(1);
        }
    };

    for line in trust_lines(&source, palette) {
        println!("{line}");
    }
    if !source.connectable {
        for line in requirement_lines(&source, palette) {
            println!("{line}");
        }
        eprintln!(
            "{} can't connect yet — connect GitHub on the web first",
            source.name
        );
        return Ok(1);
    }

    print!("Connect {}? [y/N] ", source.name);
    std::io::stdout().flush().ok();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).ok();
    let yes = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
    if !yes {
        println!("cancelled — nothing connected");
        return Ok(0);
    }

    let outcome = match api.connect_capture_source(key, feed_url).await {
        Ok(s) if json => Outcome::ok(to_json(&s)),
        Ok(s) => Outcome::ok(format!(
            "{} {}",
            Act::Done.mark().painted(palette),
            messages::source_connected(&s.key, &s.name)
        )),
        Err(e) => Outcome::refuse(connect_problem(e)),
    };
    for line in &outcome.out {
        println!("{line}");
    }
    for line in &outcome.err {
        eprintln!("{line}");
    }
    Ok(outcome.code)
}

async fn disconnect(api: &ApiClient, key: &str, json: bool, palette: Palette) -> Outcome {
    match api.disconnect_capture_source(key).await {
        Ok(s) if json => Outcome::ok(to_json(&s)),
        Ok(s) => Outcome::ok(format!(
            "{} {}",
            Act::Ended.mark().painted(palette),
            messages::source_disconnected(&s.key, &s.name)
        )),
        Err(e) => refuse_problem(e),
    }
}

async fn sync(api: &ApiClient, key: &str, json: bool, palette: Palette) -> Outcome {
    match api.sync_capture_source(key).await {
        Ok(q) if json => Outcome::ok(to_json(&q)),
        Ok(q) => Outcome::ok(format!(
            "{} sync queued · {}",
            Act::Changed.mark().painted(palette),
            q.key
        )),
        Err(e) => refuse_problem(e),
    }
}

/// The source by its key, or the refusal naming the keys the server lists.
async fn load_source(
    api: &ApiClient,
    key: &str,
) -> Result<Result<CaptureSource, String>, ApiError> {
    let sources = api.list_capture_sources().await?;
    let known: Vec<&str> = sources.iter().map(|s| s.key.as_str()).collect();
    let refusal = messages::no_such_source(key, &known);
    Ok(sources.into_iter().find(|s| s.key == key).ok_or(refusal))
}

/// Verbatim from the payload: the copy is contract.
fn trust_lines(source: &CaptureSource, palette: Palette) -> Vec<String> {
    vec![
        paint(
            &format!("{} · what it reads", source.name),
            Ink::Muted,
            palette,
        ),
        format!("  reads        {}", source.trust.reads),
        format!("  never reads  {}", source.trust.never_reads),
        format!("  promise      {}", source.trust.promise),
    ]
}

fn requirement_lines(source: &CaptureSource, palette: Palette) -> Vec<String> {
    let Some(req) = &source.requirement else {
        return Vec::new();
    };
    let mut lines = vec![paint(
        &format!("  needs {}", req.detail),
        Ink::Warn,
        palette,
    )];
    if let Some(url) = &req.url {
        lines.push(paint(
            &format!("  connect it on the web → {url}"),
            Ink::Muted,
            palette,
        ));
    }
    lines
}

fn connect_problem(e: ApiError) -> String {
    if let ApiError::Problem { detail, errors, .. } = &e {
        let fields: Vec<String> = errors
            .iter()
            .map(|f| format!("{}: {}", f.field, f.detail))
            .collect();
        if !fields.is_empty() {
            let head = if detail.is_empty() { "refused" } else { detail };
            return format!("{head} ({})", fields.join(", "));
        }
    }
    problem_reason(e)
}

fn source_state(s: &CaptureSource, palette: Palette) -> String {
    let (state, label) = if s.connected {
        (SourceState::Connected, "connected")
    } else if !s.connectable {
        (SourceState::NeedsAuth, "needs GitHub")
    } else {
        (SourceState::Disconnected, "not connected")
    };
    state.mark().labelled(label, palette)
}

fn task_line(t: &Task, palette: Palette) -> String {
    let prompt = t.prompt.as_deref().unwrap_or("(draft)");
    let who = t
        .entity
        .as_ref()
        .and_then(|e| e.name.as_deref())
        .map(|n| format!("  · {n}"))
        .unwrap_or_default();
    let exp = expires_badge(t, palette);
    format!(
        "{}  {prompt}{who}{exp}",
        paint(&format!("#{}", t.id), Ink::Accent, palette)
    )
}

fn show_lines(t: &Task, palette: Palette) -> Vec<String> {
    let mut out = vec![paint(
        &format!("#{} · {}", t.id, t.status),
        Ink::Muted,
        palette,
    )];
    if let Some(p) = &t.prompt {
        out.push(p.clone());
    }
    if let Some(name) = t.entity.as_ref().and_then(|e| e.name.as_deref()) {
        out.push(paint(&format!("entity: {name}"), Ink::Muted, palette));
    }
    if !t.context.is_null() {
        out.push(paint(
            &format!("context: {}", t.context),
            Ink::Muted,
            palette,
        ));
    }
    let exp = expires_badge(t, palette);
    if !exp.is_empty() {
        out.push(exp.trim_start().to_string());
    }
    out
}

fn expires_badge(t: &Task, palette: Palette) -> String {
    let Some(expires) = t.expires_at else {
        return String::new();
    };
    let secs = expires.as_second() - Timestamp::now().as_second();
    if secs <= 0 {
        return format!(" · {}", paint("expired", Ink::Warn, palette));
    }
    let text = if secs >= 48 * 3600 {
        format!("expires {}d", secs / 86_400)
    } else if secs >= 3600 {
        format!("expires {}h", secs / 3600)
    } else {
        format!("expires {}m", (secs / 60).max(1))
    };
    format!(" · {}", paint(&text, Ink::Muted, palette))
}

fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

fn refuse_problem(e: ApiError) -> Outcome {
    match e {
        ApiError::Unauthorized => Outcome::refuse(messages::not_authenticated()),
        ApiError::Problem { status: 404, .. } => Outcome::refuse("no such task"),
        ApiError::Problem { detail, .. } if !detail.is_empty() => Outcome::refuse(detail),
        ApiError::Problem { title, .. } => Outcome::refuse(title),
        other => Outcome::refuse(other.to_string()),
    }
}

fn problem_reason(e: ApiError) -> String {
    match e {
        ApiError::Unauthorized => messages::not_authenticated().to_string(),
        ApiError::Transport(_) => "offline — the server is unreachable; retry online".to_string(),
        ApiError::Problem { detail, .. } if !detail.is_empty() => detail,
        ApiError::Problem { title, .. } => title,
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{drawn, piped};
    use url::Url;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> ApiClient {
        ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into())
    }

    use crate::api::capture_fixtures::PROMISE;

    fn agent_source(connected: bool) -> serde_json::Value {
        serde_json::json!({
            "key": "agent", "name": "Coding agents",
            "connected": connected, "connectable": true, "requirement": null,
            "trust": {
                "reads": "Each coding-agent session's client, models, token and prompt counts, and the times of its turns.",
                "never_reads": "Never a prompt or a reply, never a path, a branch or a title.",
                "promise": PROMISE
            },
            "params": []
        })
    }

    #[tokio::test]
    async fn the_agent_source_connects_like_the_others_and_says_what_starts_its_sweep() {
        let server = MockServer::start().await;
        mount_sources(
            &server,
            serde_json::json!([
                git_source(false, true),
                calendar_source(false),
                agent_source(false)
            ]),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/agent/connect"))
            .respond_with(ResponseTemplate::new(200).set_body_json(agent_source(true)))
            .expect(1)
            .mount(&server)
            .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "agent".into(),
                feed_url: None,
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 0, "{:?}", out.err);
        let text = out.out.join("\n");
        assert!(
            text.contains("Never a prompt or a reply"),
            "trust first: {text}"
        );
        assert!(text.contains(PROMISE), "promise verbatim: {text}");
        assert!(
            text.contains("connected · Coding agents — `engineer capture install`"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn an_unknown_source_is_refused_naming_the_keys_the_server_lists() {
        let server = MockServer::start().await;
        mount_sources(
            &server,
            serde_json::json!([
                git_source(false, true),
                calendar_source(false),
                agent_source(false)
            ]),
        )
        .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "svn".into(),
                feed_url: None,
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 1);
        assert_eq!(
            out.err,
            vec!["no such source: svn (try `git`, `calendar`, `agent`)".to_string()]
        );
    }

    fn git_source(connected: bool, connectable: bool) -> serde_json::Value {
        let requirement = if connectable {
            serde_json::Value::Null
        } else {
            serde_json::json!({
                "kind": "github_connection",
                "detail": "Connect GitHub first — the scan uses your own connection.",
                "url": "https://engineer.example/github/connect"
            })
        };
        serde_json::json!({
            "key": "git", "name": "Git activity",
            "connected": connected, "connectable": connectable, "requirement": requirement,
            "trust": {
                "reads": "Commit times and counts on repositories your activities anchor.",
                "never_reads": "Never messages, never code.",
                "promise": PROMISE
            },
            "params": []
        })
    }

    fn calendar_source(connected: bool) -> serde_json::Value {
        serde_json::json!({
            "key": "calendar", "name": "Study calendar",
            "connected": connected, "connectable": true, "requirement": null,
            "trust": {
                "reads": "The titles and times of past events on this one calendar.",
                "never_reads": "Never descriptions, never attendees.",
                "promise": PROMISE
            },
            "params": ["feed_url"]
        })
    }

    async fn mount_sources(server: &MockServer, sources: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path("/api/v1/capture/sources"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": sources
            })))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn list_shows_a_count_and_a_line_per_draft() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/automations/tasks/pending"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    { "id": 42, "status": "pending", "prompt": "Log commit \"fix parser\"?",
                      "entity": { "name": "Crafting Interpreters" } }
                ], "page": 1, "per_page": 25, "total": 1
            })))
            .mount(&server)
            .await;

        let out = dispatch(&client(&server), None, false, piped()).await;
        assert_eq!(out.code, 0);
        assert!(out.out[0].contains("1 pending"));
        assert!(out.out[1].contains("#42") && out.out[1].contains("fix parser"));
        assert!(out.out[1].contains("Crafting Interpreters"));
    }

    #[tokio::test]
    async fn empty_inbox_reads_clear() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/automations/tasks/pending"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "page": 1, "per_page": 25, "total": 0
            })))
            .mount(&server)
            .await;
        let out = dispatch(&client(&server), None, false, piped()).await;
        assert!(out.out[0].contains("inbox clear"));
    }

    #[tokio::test]
    async fn accept_confirms_and_stale_draft_refuses() {
        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/api/v1/automations/tasks/7/complete"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 7, "status": "completed"
            })))
            .mount(&server)
            .await;
        let ok = dispatch(
            &client(&server),
            Some(InboxCmd::Accept { id: 7 }),
            false,
            piped(),
        )
        .await;
        assert_eq!(ok.code, 0);
        assert!(ok.out[0].contains("accepted #7"));

        let server2 = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/api/v1/automations/tasks/8/complete"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "title": "Cannot complete task", "status": 422
            })))
            .mount(&server2)
            .await;
        let stale = dispatch(
            &client(&server2),
            Some(InboxCmd::Accept { id: 8 }),
            false,
            piped(),
        )
        .await;
        assert_eq!(stale.code, 1);
        assert!(stale.err[0].contains("already moved on"));
    }

    // ---- the git-source connect flow ----

    #[tokio::test]
    async fn sources_lists_state_and_the_trust_reads_line() {
        let server = MockServer::start().await;
        mount_sources(
            &server,
            serde_json::json!([git_source(false, false), calendar_source(true)]),
        )
        .await;
        let out = dispatch(&client(&server), Some(InboxCmd::Sources), false, piped()).await;
        assert_eq!(out.code, 0);
        let text = out.out.join("\n");
        assert!(text.contains("needs GitHub"), "git state: {text}");
        assert!(text.contains("Connect GitHub first"), "requirement: {text}");
        assert!(
            text.contains("engineer.example/github/connect"),
            "url: {text}"
        );
        assert!(
            text.contains(&format!(
                "{} connected",
                drawn(SourceState::Connected.mark())
            )) && text.contains("Study calendar"),
            "cal: {text}"
        );
        assert!(
            text.contains("reads The titles and times"),
            "cal trust: {text}"
        );
    }

    #[tokio::test]
    async fn connect_without_yes_prints_the_trust_and_refuses_without_posting() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([git_source(false, true)])).await;
        // No POST mock: a hit would 404 and change the assertions — the gate must
        // stop before any write.
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "git".into(),
                feed_url: None,
                yes: false,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 1);
        let trust = out.out.join("\n");
        assert!(trust.contains("Commit times and counts"), "reads: {trust}");
        assert!(
            trust.contains("Never messages, never code"),
            "never_reads: {trust}"
        );
        assert!(
            trust.contains("nothing counts until you say so"),
            "promise: {trust}"
        );
        assert!(out.err[0].contains("--yes"), "gate: {:?}", out.err);
    }

    #[tokio::test]
    async fn connect_with_yes_prints_trust_then_connects() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([git_source(false, true)])).await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/git/connect"))
            .respond_with(ResponseTemplate::new(200).set_body_json(git_source(true, true)))
            .expect(1)
            .mount(&server)
            .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "git".into(),
                feed_url: None,
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 0);
        let text = out.out.join("\n");
        assert!(
            text.contains("Commit times and counts"),
            "trust still shown: {text}"
        );
        assert!(text.contains("connected · Git activity"), "confirm: {text}");
    }

    #[tokio::test]
    async fn connect_git_without_github_shows_the_requirement_and_refuses() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([git_source(false, false)])).await;
        // Even with --yes, an un-connectable source never POSTs — it points at
        // the web. No POST mock: a hit would surface as an unexpected request.
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "git".into(),
                feed_url: None,
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 1);
        let text = out.out.join("\n");
        assert!(
            text.contains("Connect GitHub first"),
            "requirement detail: {text}"
        );
        assert!(
            text.contains("engineer.example/github/connect"),
            "url: {text}"
        );
        assert!(
            out.err[0].contains("connect GitHub on the web first"),
            "refusal: {:?}",
            out.err
        );
    }

    #[tokio::test]
    async fn connect_calendar_sends_the_feed_url() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([calendar_source(false)])).await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/connect"))
            .and(body_json(
                serde_json::json!({ "feed_url": "https://cal.example/basic.ics" }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(calendar_source(true)))
            .expect(1)
            .mount(&server)
            .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "calendar".into(),
                feed_url: Some("https://cal.example/basic.ics".into()),
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 0);
        assert!(out.out.join("\n").contains("connected · Study calendar"));
    }

    #[tokio::test]
    async fn connect_calendar_bad_feed_url_surfaces_the_validation_detail() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([calendar_source(false)])).await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/connect"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "type": "https://engineer.example/problems/validation",
                "title": "Validation failed", "status": 422,
                "detail": "Feed url is invalid",
                "errors": [ { "field": "calendar_feed_url", "detail": "must be https" } ]
            })))
            .mount(&server)
            .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "calendar".into(),
                feed_url: Some("http://insecure.example/cal.ics".into()),
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 1);
        assert!(
            out.err[0].contains("calendar_feed_url") && out.err[0].contains("must be https"),
            "field error surfaced: {:?}",
            out.err
        );
    }

    #[tokio::test]
    async fn connect_unknown_key_refuses() {
        let server = MockServer::start().await;
        mount_sources(&server, serde_json::json!([git_source(false, true)])).await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Connect {
                key: "slack".into(),
                feed_url: None,
                yes: true,
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 1);
        assert!(out.err[0].contains("no such source"), "{:?}", out.err);
    }

    #[tokio::test]
    async fn disconnect_confirms_drafts_are_kept() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/api/v1/capture/sources/git/connect"))
            .respond_with(ResponseTemplate::new(200).set_body_json(git_source(false, true)))
            .expect(1)
            .mount(&server)
            .await;
        let out = dispatch(
            &client(&server),
            Some(InboxCmd::Disconnect { key: "git".into() }),
            false,
            piped(),
        )
        .await;
        assert_eq!(out.code, 0);
        assert!(out.out[0].contains("disconnected") && out.out[0].contains("kept"));
    }

    #[tokio::test]
    async fn sync_connected_queues_and_disconnected_refuses() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/calendar/sync"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "queued": true, "key": "calendar"
            })))
            .mount(&server)
            .await;
        let ok = dispatch(
            &client(&server),
            Some(InboxCmd::Sync {
                key: "calendar".into(),
            }),
            false,
            piped(),
        )
        .await;
        assert_eq!(ok.code, 0);
        assert!(ok.out[0].contains("sync queued"));

        let server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/capture/sources/git/sync"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "title": "Source not connected", "status": 422,
                "detail": "Connect the Git activity source before syncing it."
            })))
            .mount(&server2)
            .await;
        let refused = dispatch(
            &client(&server2),
            Some(InboxCmd::Sync { key: "git".into() }),
            false,
            piped(),
        )
        .await;
        assert_eq!(refused.code, 1);
        assert!(
            refused.err[0].contains("before syncing"),
            "{:?}",
            refused.err
        );
    }

    #[tokio::test]
    async fn every_inbox_verb_piped_prints_no_private_use_codepoint() {
        use crate::ui::theme::tests::{assert_no_private_use, drawn, piped_declaring};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/automations/tasks/pending"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "page": 1, "per_page": 25, "total": 0
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/api/v1/automations/tasks/7/complete"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": 7, "status": "completed", "prompt": "p"
            })))
            .mount(&server)
            .await;
        let mut printed = Vec::new();
        for declared in [None, Some(cli_ui::GlyphForm::Nerd)] {
            let palette = piped_declaring(declared);
            let mut lines: Vec<String> = Vec::new();
            for cmd in [None, Some(InboxCmd::Accept { id: 7 })] {
                lines.extend(dispatch(&client(&server), cmd, false, palette).await.out);
            }
            assert_no_private_use(&lines);
            printed.push(lines);
        }
        assert_eq!(
            printed[0], printed[1],
            "declaring the icon font changes nothing piped"
        );
        assert!(printed[0][0].contains(drawn(Severity::Success.mark())));
        assert!(printed[0][1].contains(drawn(Act::Done.mark())));
    }
}
