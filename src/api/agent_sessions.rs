//! The usage log (`/api/v1/capture/agent_sessions`): one coding-agent session sent whole, and the read with its totals.

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use super::{ApiClient, ApiError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SentScope {
    Personal,
    Work,
    Other,
}

impl SentScope {
    pub fn word(self) -> &'static str {
        match self {
            SentScope::Personal => "personal",
            SentScope::Work => "work",
            SentScope::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnBy {
    Person,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SentTurn {
    pub at: jiff::Timestamp,
    pub by: TurnBy,
    pub reply_ended_at: Option<jiff::Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SentModel {
    pub model: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
}

/// The whole of what `PUT` carries: identifiers, counts and times, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SentSession {
    pub client: String,
    pub scope: SentScope,
    pub started_at: jiff::Timestamp,
    pub ended_at: jiff::Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
    pub prompts: u64,
    pub tool_calls: u64,
    pub subagent_runs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    pub turns: Vec<SentTurn>,
    pub models: Vec<SentModel>,
}

#[derive(Serialize)]
struct SessionBody<'a> {
    session: &'a SentSession,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCounts {
    pub model: String,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
}

impl ModelCounts {
    pub fn tokens(&self) -> u64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_read_tokens
            + self.cache_write_tokens
            + self.reasoning_tokens
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSession {
    pub id: String,
    pub client: String,
    #[serde(default)]
    pub client_version: Option<String>,
    pub scope: SentScope,
    #[serde(default)]
    pub repository_id: Option<i64>,
    pub started_at: jiff::Timestamp,
    pub ended_at: jiff::Timestamp,
    #[serde(default)]
    pub interactive: Option<bool>,
    #[serde(default)]
    pub prompts: u64,
    #[serde(default)]
    pub tool_calls: u64,
    #[serde(default)]
    pub subagent_runs: u64,
    #[serde(default)]
    pub pull_requests: Option<u64>,
    #[serde(default)]
    pub ticket: Option<String>,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelCounts>,
    #[serde(default)]
    pub logged_minutes: u64,
}

impl AgentSession {
    pub fn tokens(&self) -> u64 {
        self.models.iter().map(ModelCounts::tokens).sum()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    #[serde(default)]
    pub sessions: u64,
    #[serde(default)]
    pub prompts: u64,
    #[serde(default)]
    pub tool_calls: u64,
    #[serde(default)]
    pub subagent_runs: u64,
    #[serde(default)]
    pub pull_requests: u64,
    #[serde(default)]
    pub logged_minutes: u64,
    #[serde(default)]
    pub models: Vec<ModelCounts>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsagePage {
    pub data: Vec<AgentSession>,
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub per_page: u32,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageFilters {
    pub day: Option<String>,
    pub client: Option<String>,
    pub model: Option<String>,
    pub scope: Option<String>,
    pub repository_id: Option<i64>,
    pub page: Option<u32>,
    pub per_page: Option<u32>,
}

impl UsageFilters {
    fn query(&self) -> Vec<(&'static str, String)> {
        let mut query = Vec::new();
        let pairs = [
            ("day", &self.day),
            ("client", &self.client),
            ("model", &self.model),
            ("scope", &self.scope),
        ];
        for (key, value) in pairs {
            if let Some(value) = value {
                query.push((key, value.clone()));
            }
        }
        if let Some(id) = self.repository_id {
            query.push(("repository_id", id.to_string()));
        }
        if let Some(page) = self.page {
            query.push(("page", page.to_string()));
        }
        if let Some(per_page) = self.per_page {
            query.push(("per_page", per_page.to_string()));
        }
        query
    }
}

impl ApiClient {
    /// Replaces whatever the log held for this client and id; the answer is not read.
    pub async fn put_agent_session(&self, id: &str, session: &SentSession) -> Result<(), ApiError> {
        let path = format!(
            "/api/v1/capture/agent_sessions/{}",
            url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
        );
        let _: IgnoredAny = self.put(&path, &SessionBody { session }).await?;
        Ok(())
    }

    pub async fn list_agent_sessions(&self, filters: &UsageFilters) -> Result<UsagePage, ApiError> {
        self.get("/api/v1/capture/agent_sessions", &filters.query())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> ApiClient {
        ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into())
    }

    fn work_session() -> SentSession {
        SentSession {
            client: "claude-code".into(),
            scope: SentScope::Work,
            started_at: "2026-07-01T09:00:00Z".parse().unwrap(),
            ended_at: "2026-07-01T09:30:00Z".parse().unwrap(),
            client_version: None,
            repository_id: None,
            interactive: None,
            prompts: 3,
            tool_calls: 0,
            subagent_runs: 0,
            ticket: None,
            node: None,
            turns: vec![],
            models: vec![],
        }
    }

    #[tokio::test]
    async fn a_session_is_put_by_its_id_under_the_session_key() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/api/v1/capture/agent_sessions/6f1c2d9e"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "session": {
                    "client": "claude-code", "scope": "work",
                    "started_at": "2026-07-01T09:00:00Z", "ended_at": "2026-07-01T09:30:00Z",
                    "prompts": 3, "tool_calls": 0, "subagent_runs": 0,
                    "turns": [], "models": []
                }
            })))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": "6f1c2d9e" })),
            )
            .expect(1)
            .mount(&server)
            .await;

        client(&server)
            .put_agent_session("6f1c2d9e", &work_session())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_usage_read_sends_only_the_filters_stated_and_reads_the_totals() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/capture/agent_sessions"))
            .and(query_param("day", "2026-07-01"))
            .and(query_param("scope", "personal"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": "s1", "client": "claude-code", "client_version": "2.1.3",
                    "scope": "personal", "repository_id": 12,
                    "started_at": "2026-07-01T09:00:00Z", "ended_at": "2026-07-01T09:30:00Z",
                    "interactive": true, "prompts": 3, "tool_calls": 14, "subagent_runs": 1,
                    "pull_requests": null, "ticket": null, "node": null, "turns": [],
                    "models": [{ "model": "claude-opus-4-5", "requests": 12, "input_tokens": 900,
                                 "output_tokens": 400, "cache_read_tokens": 20000,
                                 "cache_write_tokens": 3000, "reasoning_tokens": 0 }],
                    "logged_minutes": 10, "updated_at": "2026-07-01T09:41:12Z"
                }],
                "page": 1, "per_page": 50, "total": 1,
                "totals": { "sessions": 1, "prompts": 3, "tool_calls": 14, "subagent_runs": 1,
                            "pull_requests": 0, "logged_minutes": 10, "models": [] }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let page = client(&server)
            .list_agent_sessions(&UsageFilters {
                day: Some("2026-07-01".into()),
                scope: Some("personal".into()),
                ..UsageFilters::default()
            })
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.data[0].tokens(), 24_300);
        assert_eq!(page.totals.logged_minutes, 10);
    }
}
