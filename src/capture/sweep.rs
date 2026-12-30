//! One sweep: the sessions every store changed, each sent whole once, and what was sent recorded.

use std::collections::BTreeMap;
use std::future::Future;

use session_reader::{Client, Listed, Mode, Session, Store, Timestamp};

use crate::api::{ApiClient, ApiError, SentModel, SentScope, SentSession, SentTurn, TurnBy};
use crate::config::Capture;

use super::errands::{Run, Runs};
use super::scope::{decide, Decided, Held, Origins};
use super::signin::Connected;
use super::state::{key, Ended, KeptBack, LastSweep, Sent, SessionRecord, StateFile};

/// The state is written this often during a long sweep, so a killed run resends little.
const SAVE_EVERY: usize = 50;

/// The server's own identifier rule: a string field holding anything else is refused.
pub fn is_identifier(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || ".:/#@+-".contains(c))
}

pub fn client_name(client: Client) -> &'static str {
    match client {
        Client::ClaudeCode => "claude-code",
        Client::Opencode => "opencode",
    }
}

pub struct Sweep<'a> {
    pub stores: &'a [Box<dyn Store>],
    pub state: &'a StateFile,
    pub since: Option<Timestamp>,
    pub rule: &'a Capture,
    pub origins: &'a dyn Origins,
    pub runs: &'a dyn Runs,
    /// This client's version: a session kept back is tried again by a newer one.
    pub version: &'a str,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// None when another sweep held the lock and this one did nothing.
    pub ended: Option<Ended>,
    pub sent: BTreeMap<&'static str, u64>,
    pub kept_back: u64,
    pub left: u64,
    pub unchanged: u64,
    pub detail: Option<String>,
}

impl Report {
    pub fn sent_total(&self) -> u64 {
        self.sent.values().sum()
    }
}

enum Stop {
    Run(Ended, String),
}

impl<'a> Sweep<'a> {
    /// `connect` runs only once something changed, so the usual sweep makes no request at all.
    pub async fn run<F, Fut>(&self, connect: F) -> color_eyre::Result<Report>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Connected>,
    {
        let Some(lock) = self.state.try_lock()? else {
            return Ok(Report::default());
        };
        let started_at = jiff::Timestamp::now();
        let mut state = self.state.load()?;
        let mut report = Report::default();

        let mut changed: Vec<(usize, Listed)> = Vec::new();
        let mut store_problems = Vec::new();
        for (index, store) in self.stores.iter().enumerate() {
            match store.changed_since(self.since.unwrap_or(Timestamp::EPOCH)) {
                Ok(listed) => {
                    for listed in listed {
                        let record = state
                            .sessions
                            .get(&key(client_name(listed.client), &listed.id));
                        if record.is_some_and(|r| self.settled(r, &listed)) {
                            report.unchanged += 1;
                        } else {
                            changed.push((index, listed));
                        }
                    }
                }
                Err(e) => store_problems.push(format!("{}: {e}", store.client())),
            }
        }
        if !store_problems.is_empty() {
            report.detail = Some(store_problems.join("; "));
        }

        let ended = if changed.is_empty() {
            Ended::NothingChanged
        } else {
            match connect().await {
                Connected::Api(api) => {
                    match self
                        .send(&api, &changed, &mut state, &mut report, &lock)
                        .await
                    {
                        Ok(()) => Ended::Done,
                        Err(Stop::Run(ended, detail)) => {
                            report.detail = Some(detail);
                            ended
                        }
                    }
                }
                Connected::SignInNeeded(detail) => {
                    report.left = changed.len() as u64;
                    report.detail = Some(detail);
                    Ended::SignInNeeded
                }
                Connected::KeychainAsked(detail) => {
                    report.left = changed.len() as u64;
                    report.detail = Some(detail);
                    Ended::KeychainAsked
                }
                Connected::Offline(detail) => {
                    report.left = changed.len() as u64;
                    report.detail = Some(detail);
                    Ended::Offline
                }
            }
        };
        report.ended = Some(ended);
        state.last_sweep = Some(LastSweep {
            started_at,
            ended_at: jiff::Timestamp::now(),
            ended,
            sent: report.sent_total(),
            kept_back: report.kept_back,
            left: report.left,
            detail: report.detail.clone(),
        });
        self.state.save(&state, &lock)?;
        Ok(report)
    }

    /// Sent in its current state, or kept back in it by this version of the client.
    fn settled(&self, record: &SessionRecord, listed: &Listed) -> bool {
        let fingerprint = listed.fingerprint.to_string();
        record
            .sent
            .as_ref()
            .is_some_and(|s| s.fingerprint == fingerprint)
            || record
                .kept_back
                .as_ref()
                .is_some_and(|k| k.fingerprint == fingerprint && k.by_version == self.version)
    }

    async fn send(
        &self,
        api: &ApiClient,
        changed: &[(usize, Listed)],
        state: &mut super::state::CaptureState,
        report: &mut Report,
        lock: &super::state::SweepLock,
    ) -> Result<(), Stop> {
        let held = match api.list_repositories().await {
            Ok(repositories) => Held::new(&repositories),
            Err(e) => {
                report.left = changed.len() as u64;
                return Err(stop(e));
            }
        };
        let runs = self.runs.by_session();

        for (done, (index, listed)) in changed.iter().enumerate() {
            let client = client_name(listed.client);
            let record_key = key(client, &listed.id);
            let fingerprint = listed.fingerprint.to_string();
            let previous = state.sessions.get(&record_key).cloned().unwrap_or_default();

            let session = match self.stores[*index].read(&listed.id) {
                Ok(Some(session)) => session,
                Ok(None) => continue,
                Err(e) => {
                    report.kept_back += 1;
                    state.sessions.insert(
                        record_key,
                        SessionRecord {
                            kept_back: Some(self.kept_back(&fingerprint, e.to_string())),
                            ..previous
                        },
                    );
                    continue;
                }
            };

            let decided = kept_decision(&previous)
                .unwrap_or_else(|| decide(&session.directory, self.origins, self.rule, &held));
            let body = wire(
                &session,
                decided,
                runs.get(&session.id).map_or(&[][..], Vec::as_slice),
            );

            match api.put_agent_session(&session.id, &body).await {
                Ok(()) | Err(ApiError::Decode(_)) => {
                    *report.sent.entry(decided.scope().word()).or_default() += 1;
                    state.sessions.insert(
                        record_key,
                        SessionRecord {
                            scope: Some(decided.scope()),
                            repository_id: match decided {
                                Decided::Personal { repository_id } => Some(repository_id),
                                _ => None,
                            },
                            sent: Some(Sent {
                                fingerprint,
                                at: jiff::Timestamp::now(),
                            }),
                            kept_back: None,
                            directory: (decided == Decided::Other)
                                .then(|| session.directory.clone()),
                        },
                    );
                }
                Err(e) if is_about_the_session(&e) => {
                    report.kept_back += 1;
                    state.sessions.insert(
                        record_key,
                        SessionRecord {
                            kept_back: Some(self.kept_back(&fingerprint, refusal(&e))),
                            directory: Some(session.directory.clone()),
                            ..previous
                        },
                    );
                }
                Err(e) => {
                    report.left = (changed.len() - done) as u64;
                    return Err(stop(e));
                }
            }
            if (done + 1) % SAVE_EVERY == 0 {
                if let Err(e) = self.state.save(state, lock) {
                    tracing::warn!(error = %e, "capture state not saved mid-sweep");
                }
            }
        }
        Ok(())
    }

    fn kept_back(&self, fingerprint: &str, reason: String) -> KeptBack {
        KeptBack {
            fingerprint: fingerprint.into(),
            reason,
            at: jiff::Timestamp::now(),
            by_version: self.version.into(),
        }
    }
}

/// Worktrees get deleted, so a session once found personal or work stays so.
fn kept_decision(record: &SessionRecord) -> Option<Decided> {
    record.sent.as_ref()?;
    match (record.scope?, record.repository_id) {
        (SentScope::Personal, Some(repository_id)) => Some(Decided::Personal { repository_id }),
        (SentScope::Work, _) => Some(Decided::Work),
        _ => None,
    }
}

/// A refusal of this one session, as opposed to the server, the sign-in or the source.
fn is_about_the_session(e: &ApiError) -> bool {
    match e {
        ApiError::Problem {
            status: 422, title, ..
        } if title == SOURCE_NOT_CONNECTED => false,
        ApiError::Problem { status, .. } => (400..500).contains(status) && *status != 429,
        _ => false,
    }
}

const SOURCE_NOT_CONNECTED: &str = "Source not connected";

fn stop(e: ApiError) -> Stop {
    match e {
        ApiError::Unauthorized => {
            Stop::Run(Ended::SignInNeeded, "the server refused the sign-in".into())
        }
        ApiError::Transport(detail) => Stop::Run(Ended::Offline, detail),
        ApiError::Problem {
            status: 422,
            title,
            detail,
            ..
        } if title == SOURCE_NOT_CONNECTED => Stop::Run(Ended::SourceNotConnected, detail),
        ApiError::Problem { status, title, .. } => {
            Stop::Run(Ended::ServerBusy, format!("HTTP {status}: {title}"))
        }
        ApiError::Decode(detail) => Stop::Run(Ended::ServerBusy, detail),
    }
}

fn refusal(e: &ApiError) -> String {
    match e {
        ApiError::Problem {
            status,
            title,
            detail,
            errors,
            ..
        } => {
            let fields: Vec<String> = errors
                .iter()
                .map(|f| format!("{} {}", f.field, f.detail))
                .collect();
            let said = if detail.is_empty() { title } else { detail };
            if fields.is_empty() {
                format!("HTTP {status}: {said}")
            } else {
                format!("HTTP {status}: {said} ({})", fields.join(", "))
            }
        }
        other => other.to_string(),
    }
}

fn instant(at: Timestamp) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(at.as_millis()).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

/// The prompts a tool gave the session rather than a person: errands launches the agent with one prompt as an argument a run, so for each run the first prompt at or after its start is the tool's.
fn prompts_given(session: &Session, runs: &[Run]) -> Vec<usize> {
    runs.iter()
        .filter_map(|run| run.started_at)
        .filter_map(|started| {
            session
                .turns
                .iter()
                .position(|turn| instant(turn.prompted) >= started)
        })
        .collect()
}

/// The body a session is sent as: no repository name, path or branch has a field, and a work or other session carries counts and times only.
pub fn wire(session: &Session, decided: Decided, runs: &[Run]) -> SentSession {
    let given = prompts_given(session, runs);
    let turns: Vec<SentTurn> = session
        .turns
        .iter()
        .enumerate()
        .map(|(i, turn)| SentTurn {
            at: instant(turn.prompted),
            by: if given.contains(&i) {
                TurnBy::Tool
            } else {
                TurnBy::Person
            },
            reply_ended_at: turn.replied.map(instant),
        })
        .collect();
    let prompts = turns.iter().filter(|t| t.by == TurnBy::Person).count() as u64;

    let mut models: BTreeMap<&str, SentModel> = BTreeMap::new();
    for usage in session.models.iter().filter(|m| is_identifier(&m.model)) {
        let model = models.entry(&usage.model).or_insert_with(|| SentModel {
            model: usage.model.clone(),
            requests: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        });
        model.requests += usage.requests;
        model.input_tokens += usage.tokens.input;
        model.output_tokens += usage.tokens.output;
        model.cache_read_tokens += usage.tokens.cache_read;
        model.cache_write_tokens += usage.tokens.cache_write;
        model.reasoning_tokens += usage.tokens.reasoning.unwrap_or(0);
    }

    let personal = match decided {
        Decided::Personal { repository_id } => Some(repository_id),
        _ => None,
    };
    let latest = runs.last();
    let of_run = |field: fn(&Run) -> &Option<String>| {
        personal?;
        latest
            .and_then(|run| field(run).clone())
            .filter(|value| is_identifier(value))
    };

    SentSession {
        client: client_name(session.client).into(),
        scope: decided.scope(),
        started_at: instant(session.started),
        ended_at: instant(session.ended.max(session.started)),
        client_version: Some(session.client_version.clone()).filter(|v| is_identifier(v)),
        repository_id: personal,
        interactive: match session.mode {
            Mode::Interactive => Some(true),
            Mode::Headless => Some(false),
            Mode::Unknown => None,
        },
        prompts,
        tool_calls: session.tool_calls,
        subagent_runs: session.subagent_runs,
        ticket: of_run(|run| &run.ticket),
        node: of_run(|run| &run.node),
        turns,
        models: models.into_values().collect(),
    }
}
