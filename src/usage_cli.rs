//! Headless `engineer usage` — the usage log of coding-agent sessions and its totals (the terminal-surface record).

use clap::Args;
use color_eyre::eyre::Result;

use crate::api::{ApiClient, ApiError, UsageFilters, UsagePage};
use crate::auth::TokenProvider;
use crate::config::Config;
use crate::messages;
use crate::ui::theme::{paint, Ink, Palette};

/// The most one read returns; the totals still cover every session matched.
const PER_PAGE: u32 = 200;

#[derive(Args)]
pub struct UsageArgs {
    /// Emit the read as JSON: `{data, page, per_page, total, totals}`.
    #[arg(long)]
    json: bool,
    /// Sessions that started on this day (`YYYY-MM-DD`), by the study-day boundary.
    #[arg(long)]
    day: Option<String>,
    /// Sessions of this client (`claude-code`, `opencode`).
    #[arg(long)]
    client: Option<String>,
    /// Sessions that used this model; the per-model totals are then that model's only.
    #[arg(long)]
    model: Option<String>,
    /// `personal`, `work` or `other`.
    #[arg(long, value_parser = ["personal", "work", "other"])]
    scope: Option<String>,
    /// Sessions on this repository: its id, or its name as engineer holds it.
    #[arg(long)]
    repository: Option<String>,
}

pub async fn run(cfg: &Config, args: UsageArgs) -> Result<i32> {
    let provider = TokenProvider::new(cfg.clone()).await?;
    let token = provider.access_token().await?;
    let api = ApiClient::with_token(cfg.api_url.clone(), token);
    let palette = Palette::headless(cfg.ui.glyphs);
    let (out, err, code) = answer(&api, args, palette).await;
    for line in out {
        println!("{line}");
    }
    for line in err {
        eprintln!("{line}");
    }
    Ok(code)
}

async fn answer(
    api: &ApiClient,
    args: UsageArgs,
    palette: Palette,
) -> (Vec<String>, Vec<String>, i32) {
    let refuse = |line: String| (vec![], vec![line], 1);
    let repository_id = match &args.repository {
        None => None,
        Some(text) => match text.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => match api.list_repositories().await {
                Ok(repos) => match repos.iter().find(|r| r.name.eq_ignore_ascii_case(text)) {
                    Some(repo) => Some(repo.id),
                    None => return refuse(format!("no repository named {text:?}")),
                },
                Err(e) => return refuse(reason(api, &e)),
            },
        },
    };
    let filters = UsageFilters {
        day: args.day,
        client: args.client,
        model: args.model,
        scope: args.scope,
        repository_id,
        page: Some(1),
        per_page: Some(PER_PAGE),
    };
    match api.list_agent_sessions(&filters).await {
        Ok(page) if args.json => (
            vec![serde_json::to_string(&page).unwrap_or_else(|_| "null".into())],
            vec![],
            0,
        ),
        Ok(page) => (lines(&page, palette), vec![], 0),
        Err(e) => refuse(reason(api, &e)),
    }
}

fn reason(api: &ApiClient, e: &ApiError) -> String {
    match e {
        ApiError::Problem {
            status: 400 | 422,
            detail,
            title,
            ..
        } => {
            if detail.is_empty() {
                title.clone()
            } else {
                detail.clone()
            }
        }
        other => messages::fail_reason(api.host(), other),
    }
}

fn opt<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_string(), |v| v.to_string())
}

/// A totals line, a line per model, then a line per session newest first:
/// `started_at client scope repository_id prompts tool_calls subagent_runs tokens logged_minutes ticket id`.
pub fn lines(page: &UsagePage, palette: Palette) -> Vec<String> {
    let t = &page.totals;
    let mut out = vec![format!(
        "sessions {} · prompts {} · tool calls {} · subagents {} · logged {}m",
        t.sessions, t.prompts, t.tool_calls, t.subagent_runs, t.logged_minutes
    )];
    for model in &t.models {
        out.push(paint(
            &format!(
                "  {} requests {} · input {} · output {} · cache read {} · cache write {} · reasoning {}",
                model.model,
                model.requests,
                model.input_tokens,
                model.output_tokens,
                model.cache_read_tokens,
                model.cache_write_tokens,
                model.reasoning_tokens
            ),
            Ink::Muted,
            palette,
        ));
    }
    if page.data.is_empty() {
        out.push("no sessions".into());
        return out;
    }
    for s in &page.data {
        out.push(format!(
            "{} {} {} {} {} {} {} {} {} {} {}",
            s.started_at,
            s.client,
            s.scope.word(),
            opt(s.repository_id),
            s.prompts,
            s.tool_calls,
            s.subagent_runs,
            s.tokens(),
            s.logged_minutes,
            opt(s.ticket.as_deref()),
            s.id
        ));
    }
    if (page.data.len() as u64) < page.total {
        out.push(paint(
            &format!(
                "showing the newest {} of {} — narrow with --day",
                page.data.len(),
                page.total
            ),
            Ink::Muted,
            palette,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{assert_no_private_use, piped};
    use url::Url;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn args() -> UsageArgs {
        UsageArgs {
            json: false,
            day: None,
            client: None,
            model: None,
            scope: None,
            repository: None,
        }
    }

    fn read() -> serde_json::Value {
        serde_json::json!({
            "data": [{
                "id": "s1", "client": "claude-code", "client_version": "2.1.3",
                "scope": "personal", "repository_id": 12,
                "started_at": "2026-07-01T09:00:00Z", "ended_at": "2026-07-01T09:30:00Z",
                "interactive": true, "prompts": 3, "tool_calls": 14, "subagent_runs": 1,
                "pull_requests": null, "ticket": "1883", "node": "implement", "turns": [],
                "models": [{ "model": "claude-opus-4-5", "requests": 12, "input_tokens": 900,
                             "output_tokens": 400, "cache_read_tokens": 20000,
                             "cache_write_tokens": 3000, "reasoning_tokens": 0 }],
                "logged_minutes": 10, "updated_at": "2026-07-01T09:41:12Z"
            }, {
                "id": "s2", "client": "opencode", "client_version": null,
                "scope": "work", "repository_id": null,
                "started_at": "2026-07-01T08:00:00Z", "ended_at": "2026-07-01T08:30:00Z",
                "interactive": null, "prompts": 1, "tool_calls": 2, "subagent_runs": 0,
                "pull_requests": null, "ticket": null, "node": null, "turns": [], "models": [],
                "logged_minutes": 0, "updated_at": "2026-07-01T09:41:12Z"
            }],
            "page": 1, "per_page": 200, "total": 2,
            "totals": { "sessions": 2, "prompts": 4, "tool_calls": 16, "subagent_runs": 1,
                        "pull_requests": 0, "logged_minutes": 10,
                        "models": [{ "model": "claude-opus-4-5", "requests": 12, "input_tokens": 900,
                                     "output_tokens": 400, "cache_read_tokens": 20000,
                                     "cache_write_tokens": 3000, "reasoning_tokens": 0 }] }
        })
    }

    async fn server_with(read: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/capture/agent_sessions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(read))
            .mount(&server)
            .await;
        server
    }

    fn api(server: &MockServer) -> ApiClient {
        ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into())
    }

    #[tokio::test]
    async fn the_plain_read_is_a_totals_line_then_a_line_per_session_with_dashes_for_what_is_absent(
    ) {
        let server = server_with(read()).await;
        let (out, err, code) = answer(&api(&server), args(), piped()).await;
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(
            out[0],
            "sessions 2 · prompts 4 · tool calls 16 · subagents 1 · logged 10m"
        );
        assert!(out[1].starts_with("  claude-opus-4-5 requests 12"));
        assert_eq!(
            out[2],
            "2026-07-01T09:00:00Z claude-code personal 12 3 14 1 24300 10 1883 s1"
        );
        assert_eq!(
            out[3],
            "2026-07-01T08:00:00Z opencode work - 1 2 0 0 0 - s2"
        );
        assert_no_private_use(&out);
    }

    #[tokio::test]
    async fn the_json_read_holds_the_sessions_and_the_totals() {
        let server = server_with(read()).await;
        let (out, _, code) = answer(
            &api(&server),
            UsageArgs {
                json: true,
                ..args()
            },
            piped(),
        )
        .await;
        assert_eq!(code, 0);
        let json: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(json["total"], 2);
        assert_eq!(json["totals"]["logged_minutes"], 10);
        assert_eq!(json["data"][0]["id"], "s1");
    }

    #[tokio::test]
    async fn a_repository_named_is_read_by_its_id() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/repositories"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "id": 12, "name": "Engineer", "repo_url": null }], "total": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/capture/agent_sessions"))
            .and(query_param("repository_id", "12"))
            .respond_with(ResponseTemplate::new(200).set_body_json(read()))
            .expect(1)
            .mount(&server)
            .await;
        let (_, err, code) = answer(
            &api(&server),
            UsageArgs {
                repository: Some("engineer".into()),
                ..args()
            },
            piped(),
        )
        .await;
        assert_eq!((code, err), (0, vec![]));
    }

    #[tokio::test]
    async fn an_empty_log_says_so_and_is_not_a_failure() {
        let server = server_with(serde_json::json!({
            "data": [], "page": 1, "per_page": 200, "total": 0, "totals": { "sessions": 0, "models": [] }
        }))
        .await;
        let (out, _, code) = answer(&api(&server), args(), piped()).await;
        assert_eq!(code, 0);
        assert_eq!(out.last().unwrap(), "no sessions");
    }

    #[tokio::test]
    async fn a_failed_read_refuses_on_stderr_and_never_renders_as_empty() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let (out, err, code) = answer(&api(&server), args(), piped()).await;
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert_eq!(err, vec!["127.0.0.1 → HTTP 500".to_string()]);
    }
}
