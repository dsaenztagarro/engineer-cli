//! The sweep against a synthetic Claude Code store in a temporary directory and a faked API.
//!
//! The contract: a session is sent whole once per state it reaches, never while another sweep runs, with a scope decided on the machine, and nothing that names a repository, a path, a branch or a session's text ever reaches the wire.
//! Without it a work repository's name could leave the machine, or a timer firing every ten minutes would read every transcript and call the server each time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use session_reader::{ClaudeCode, Client, Listed, Session, Store, Timestamp};
use tempfile::TempDir;
use url::Url;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::errands::{Run, Runs};
use super::scope::tests::repository;
use super::scope::Git;
use super::signin::{self, Connected, KEYCHAIN_PATIENCE};
use super::state::{key, Ended, StateFile};
use super::sweep::{Report, Sweep};
use super::{status, sweep_exit};
use crate::api::ApiClient;
use crate::config::Capture;

/// Every text field of the fixture carries this, so a test can tell no text reached the wire.
const TEXT: &str = "SECRET-session-text";
const BRANCH: &str = "secret-branch-name";
const HELD_URL: &str = "https://github.com/owner/held-repository";
const UNHELD_URL: &str = "git@github.com:private-owner/unheld-repository.git";

fn stamp(minute: i64) -> String {
    format!(
        "2026-12-01T{:02}:{:02}:00.000Z",
        9 + minute / 60,
        minute % 60
    )
}

/// A Claude Code configuration directory holding transcripts written the way the client writes them.
struct Claude {
    dir: TempDir,
}

impl Claude {
    fn new() -> Self {
        Claude {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn transcript(&self, id: &str) -> PathBuf {
        self.dir
            .path()
            .join("projects")
            .join("-placeholder-project")
            .join(format!("{id}.jsonl"))
    }

    fn line(id: &str, cwd: &Path, kind: &str, minute: i64, uuid: &str) -> Value {
        json!({
            "parentUuid": null, "isSidechain": false, "type": kind, "uuid": uuid,
            "timestamp": stamp(minute), "userType": "external", "entrypoint": "cli",
            "cwd": cwd, "sessionId": id, "version": "2.1.345",
            "gitBranch": BRANCH, "slug": TEXT,
        })
    }

    /// A prompt a person typed at `minute`, and the model's reply a minute later.
    fn turn(id: &str, cwd: &Path, minute: i64) -> [Value; 2] {
        let mut prompt = Self::line(id, cwd, "user", minute, &format!("u{minute}"));
        prompt["message"] = json!({ "role": "user", "content": TEXT });
        prompt["origin"] = json!({ "kind": "human" });
        prompt["promptSource"] = json!("typed");
        prompt["turnOrigin"] = json!("human");
        let mut reply = Self::line(id, cwd, "assistant", minute + 1, &format!("a{minute}"));
        reply["message"] = json!({
            "model": "claude-opus-4-5", "id": format!("msg-{minute}"), "type": "message",
            "role": "assistant", "content": [{ "type": "text", "text": TEXT }],
            "usage": { "input_tokens": 10, "output_tokens": 5,
                       "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20 }
        });
        [prompt, reply]
    }

    fn write(&self, id: &str, cwd: &Path, minutes: &[i64]) {
        let path = self.transcript(id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: Vec<String> = minutes
            .iter()
            .flat_map(|m| Self::turn(id, cwd, *m))
            .map(|line| line.to_string() + "\n")
            .collect();
        std::fs::write(path, lines.concat()).unwrap();
    }

    /// A reply with no usage, which the reader refuses by the field it lacks.
    fn write_unreadable(&self, id: &str, cwd: &Path) {
        self.write(id, cwd, &[0]);
        let mut reply = Self::line(id, cwd, "assistant", 3, "a3");
        reply["message"] = json!({ "model": "claude-opus-4-5", "id": "msg-3", "role": "assistant", "content": [] });
        let path = self.transcript(id);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(&(reply.to_string() + "\n"));
        std::fs::write(path, text).unwrap();
    }
}

/// The store, counting how many sessions were read.
struct Counted {
    inner: ClaudeCode,
    reads: Arc<AtomicUsize>,
}

impl Store for Counted {
    fn client(&self) -> Client {
        self.inner.client()
    }
    fn read(&self, id: &str) -> session_reader::Result<Option<Session>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.inner.read(id)
    }
    fn changed_since(&self, since: Timestamp) -> session_reader::Result<Vec<Listed>> {
        self.inner.changed_since(since)
    }
}

/// The runs a tool started, by session id.
#[derive(Default)]
struct Named(HashMap<String, Vec<Run>>);

impl Runs for Named {
    fn by_session(&self) -> HashMap<String, Vec<Run>> {
        self.0.clone()
    }
}

/// A run of `node` for `ticket`, launched at `minute`.
fn run(ticket: &str, node: &str, minute: i64) -> Run {
    Run {
        ticket: Some(ticket.into()),
        node: Some(node.into()),
        started_at: Some(stamp(minute).parse().unwrap()),
    }
}

struct Machine {
    claude: Claude,
    state_dir: TempDir,
    stores: Vec<Box<dyn Store>>,
    reads: Arc<AtomicUsize>,
    rule: Capture,
    runs: Named,
    version: &'static str,
}

impl Machine {
    fn new() -> Self {
        let claude = Claude::new();
        let reads = Arc::new(AtomicUsize::new(0));
        let stores: Vec<Box<dyn Store>> = vec![Box::new(Counted {
            inner: ClaudeCode::new(claude.dir.path()),
            reads: reads.clone(),
        })];
        Machine {
            claude,
            state_dir: tempfile::tempdir().unwrap(),
            stores,
            reads,
            rule: Capture::default(),
            runs: Named::default(),
            version: "0.11.1",
        }
    }

    fn state(&self) -> StateFile {
        StateFile::in_dir(self.state_dir.path())
    }

    async fn sweep_with<F, Fut>(&self, since: Option<Timestamp>, connect: F) -> Report
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Connected>,
    {
        let state = self.state();
        let origins = Git::default();
        Sweep {
            stores: &self.stores,
            state: &state,
            since,
            rule: &self.rule,
            origins: &origins,
            runs: &self.runs,
            version: self.version,
        }
        .run(connect)
        .await
        .unwrap()
    }

    async fn sweep(&self, server: &MockServer) -> Report {
        let api = api(server);
        self.sweep_with(None, || async move { Connected::Api(Box::new(api)) })
            .await
    }
}

fn api(server: &MockServer) -> ApiClient {
    ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into())
}

async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repositories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "id": 12, "name": "held-repository", "repo_url": HELD_URL }],
            "page": 1, "per_page": 200, "total": 1
        })))
        .mount(&server)
        .await;
    server
}

async fn accept_sessions(server: &MockServer) {
    Mock::given(method("PUT"))
        .and(path_regex("^/api/v1/capture/agent_sessions/[^/]+$"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(server)
        .await;
}

/// Every session sent, as `(id, body)`.
async fn sent(server: &MockServer) -> Vec<(String, Value)> {
    server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "PUT")
        .map(|r| {
            let id = r.url.path().rsplit('/').next().unwrap().to_string();
            (id, serde_json::from_slice(&r.body).unwrap())
        })
        .collect()
}

async fn never_connects() -> Connected {
    panic!("a sweep with nothing to send asked for a connection")
}

#[tokio::test]
async fn the_client_sends_a_repositorys_name_only_after_matching_one_engineer_holds() {
    let held = repository(HELD_URL);
    let unheld = repository(UNHELD_URL);
    let machine = Machine::new();
    machine.claude.write("held-session", held.path(), &[0, 5]);
    machine.claude.write("unheld-session", unheld.path(), &[10]);
    let server = server().await;
    accept_sessions(&server).await;

    machine.sweep(&server).await;

    let mut wire = String::new();
    for request in server.received_requests().await.unwrap() {
        wire.push_str(request.url.as_str());
        wire.push_str(&String::from_utf8_lossy(&request.body));
    }
    let held_dir = held.path().to_string_lossy().to_string();
    let unheld_dir = unheld.path().to_string_lossy().to_string();
    for never in [
        "unheld-repository",
        "private-owner",
        "held-repository",
        BRANCH,
        TEXT,
        &unheld_dir,
        &held_dir,
    ] {
        assert!(!wire.contains(never), "{never:?} reached the wire");
    }
    let bodies: HashMap<String, Value> = sent(&server).await.into_iter().collect();
    assert_eq!(bodies["held-session"]["session"]["scope"], "personal");
    assert_eq!(bodies["held-session"]["session"]["repository_id"], 12);
    assert_eq!(bodies["unheld-session"]["session"]["scope"], "other");
    assert!(bodies["unheld-session"]["session"]
        .get("repository_id")
        .is_none());
}

#[tokio::test]
async fn a_work_rule_keeps_a_session_to_counts_whatever_its_directory() {
    let root = tempfile::tempdir().unwrap();
    let mut machine = Machine::new();
    machine.rule.work_directories = vec![root.path().to_path_buf()];
    let gone = root.path().join("deleted-checkout");
    machine.claude.write("work-session", &gone, &[0, 5]);
    machine
        .runs
        .0
        .insert("work-session".into(), vec![run("WORK-1", "implement", 0)]);
    let server = server().await;
    accept_sessions(&server).await;

    machine.sweep(&server).await;

    let (_, body) = sent(&server).await.remove(0);
    let session = &body["session"];
    assert_eq!(session["scope"], "work");
    for absent in ["repository_id", "ticket", "node", "pull_requests"] {
        assert!(session.get(absent).is_none(), "{absent} sent for work");
    }
    let mut keys: Vec<&str> = session
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "client",
            "client_version",
            "ended_at",
            "interactive",
            "models",
            "prompts",
            "scope",
            "started_at",
            "subagent_runs",
            "tool_calls",
            "turns"
        ]
    );
    assert_eq!(session["models"][0]["requests"], 2);
    assert!(!body.to_string().contains(&*root.path().to_string_lossy()));
}

#[tokio::test]
async fn a_sweep_with_nothing_changed_sends_nothing() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    let server = server().await;
    accept_sessions(&server).await;
    machine.sweep(&server).await;
    let requests = server.received_requests().await.unwrap().len();
    let reads = machine.reads.load(Ordering::SeqCst);

    let report = machine.sweep_with(None, never_connects).await;

    assert_eq!(report.ended, Some(Ended::NothingChanged));
    assert_eq!(report.unchanged, 1);
    assert_eq!(
        machine.reads.load(Ordering::SeqCst),
        reads,
        "no session read"
    );
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        requests,
        "no request"
    );
}

#[tokio::test]
async fn a_second_sweep_exits_while_one_runs() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    let running = machine
        .state()
        .try_lock()
        .unwrap()
        .expect("the first sweep's lock");

    let report = machine.sweep_with(None, never_connects).await;

    assert_eq!(report, Report::default(), "the second sweep did nothing");
    assert_eq!(sweep_exit(&report), 0);
    assert_eq!(machine.reads.load(Ordering::SeqCst), 0);
    drop(running);
    assert!(
        machine.state().load().unwrap().last_sweep.is_none(),
        "nothing recorded"
    );
}

#[tokio::test]
async fn a_session_that_grew_is_sent_again() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    let server = server().await;
    accept_sessions(&server).await;
    machine.sweep(&server).await;

    machine.claude.write("s1", held.path(), &[0, 5, 9]);
    let report = machine.sweep(&server).await;

    assert_eq!(report.sent_total(), 1);
    let sent = sent(&server).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1].1["session"]["prompts"], 3,
        "sent whole, as it now is"
    );
}

#[tokio::test]
async fn a_session_sent_and_unchanged_is_not_sent_again() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("unchanged", held.path(), &[0]);
    machine.claude.write("grows", held.path(), &[0]);
    let server = server().await;
    accept_sessions(&server).await;
    machine.sweep(&server).await;

    machine.claude.write("grows", held.path(), &[0, 4]);
    let report = machine.sweep(&server).await;

    assert_eq!((report.sent_total(), report.unchanged), (1, 1));
    let ids: Vec<String> = sent(&server).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.iter().filter(|id| *id == "unchanged").count(), 1);
}

#[tokio::test]
async fn a_session_not_sent_while_offline_is_sent_by_the_next_sweep() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    machine.claude.write("s2", held.path(), &[3]);

    let offline = machine
        .sweep_with(None, || async {
            Connected::Offline("can't reach identity".into())
        })
        .await;
    assert_eq!(offline.ended, Some(Ended::Offline));
    assert_eq!((offline.left, sweep_exit(&offline)), (2, 3));

    let busy = server().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&busy)
        .await;
    let report = machine.sweep(&busy).await;
    assert_eq!((report.ended, report.left), (Some(Ended::ServerBusy), 2));
    assert_eq!(sent(&busy).await.len(), 1, "the run ended at the first 503");

    let server = server().await;
    accept_sessions(&server).await;
    let report = machine.sweep(&server).await;
    assert_eq!(report.sent_total(), 2);
    assert!(
        !machine.state_dir.path().join("queue.json").exists(),
        "the store is the queue: nothing was queued"
    );
}

#[tokio::test]
async fn the_prompt_another_tool_gave_a_run_is_not_a_persons_prompt() {
    let held = repository(HELD_URL);
    let mut machine = Machine::new();
    machine.claude.write("run-session", held.path(), &[0, 30]);
    machine.claude.write("by-hand", held.path(), &[0, 30]);
    machine
        .runs
        .0
        .insert("run-session".into(), vec![run("1883", "implement", 0)]);
    let server = server().await;
    accept_sessions(&server).await;

    machine.sweep(&server).await;

    let bodies: HashMap<String, Value> = sent(&server).await.into_iter().collect();
    let session = &bodies["run-session"]["session"];
    assert_eq!(session["turns"][0]["by"], "tool", "the brief the tool gave");
    assert_eq!(session["turns"][1]["by"], "person");
    assert_eq!(session["prompts"], 1);
    assert_eq!(
        (session["ticket"].as_str(), session["node"].as_str()),
        (Some("1883"), Some("implement"))
    );

    let by_hand = &bodies["by-hand"]["session"];
    assert_eq!(by_hand["prompts"], 2);
    assert!(by_hand["turns"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["by"] == "person"));
    assert!(by_hand.get("ticket").is_none());
}

#[tokio::test]
async fn each_run_of_a_resumed_session_gave_it_one_prompt_and_the_rest_are_a_persons() {
    let held = repository(HELD_URL);
    let mut machine = Machine::new();
    machine
        .claude
        .write("resumed", held.path(), &[0, 10, 30, 40, 50]);
    machine.runs.0.insert(
        "resumed".into(),
        vec![run("1883", "implement", 0), run("1883", "fix", 29)],
    );
    let server = server().await;
    accept_sessions(&server).await;

    machine.sweep(&server).await;

    let bodies: HashMap<String, Value> = sent(&server).await.into_iter().collect();
    let session = &bodies["resumed"]["session"];
    let by: Vec<&str> = session["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|turn| turn["by"].as_str().unwrap())
        .collect();
    assert_eq!(by, ["tool", "person", "tool", "person", "person"]);
    assert_eq!(session["prompts"], 3);
    assert_eq!(session["node"], "fix", "the latest run names the node");
}

#[tokio::test]
async fn a_sweep_with_no_sign_in_asks_for_nothing_and_exits_non_zero() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    let server = MockServer::start().await;
    let cfg = signin::tests::config(&server);
    let report = machine
        .sweep_with(None, || async {
            signin::connect(&cfg, signin::tests::held(None), Some(KEYCHAIN_PATIENCE)).await
        })
        .await;

    assert_eq!(report.ended, Some(Ended::SignInNeeded));
    assert_ne!(sweep_exit(&report), 0);
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "asked nothing"
    );
    let last = machine.state().load().unwrap().last_sweep.unwrap();
    assert_eq!((last.ended, last.left), (Ended::SignInNeeded, 1));
}

#[tokio::test(start_paused = true)]
async fn a_sweep_the_keychain_holds_for_permission_ends_on_its_own_saying_so() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    let server = MockServer::start().await;
    let cfg = signin::tests::config(&server);

    let report = machine
        .sweep_with(None, || async {
            signin::connect(
                &cfg,
                Arc::new(signin::tests::Waiting),
                Some(KEYCHAIN_PATIENCE),
            )
            .await
        })
        .await;

    assert_eq!(report.ended, Some(Ended::KeychainAsked));
    assert_ne!(report.ended, Some(Ended::SignInNeeded));
    assert_ne!(sweep_exit(&report), 0);
    assert!(server.received_requests().await.unwrap().is_empty());
    let last = machine.state().load().unwrap().last_sweep.unwrap();
    assert_eq!((last.ended, last.left), (Ended::KeychainAsked, 1));
}

#[tokio::test]
async fn a_refused_session_is_kept_back_with_its_reason_and_the_others_are_sent() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write_unreadable("unreadable", held.path());
    machine.claude.write("refused", held.path(), &[0]);
    machine.claude.write("fine", held.path(), &[0]);
    let server = server().await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/capture/agent_sessions/refused"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "title": "Validation failed", "status": 422, "detail": "One or more fields failed validation.",
            "errors": [{ "field": "client_version", "detail": "is invalid" }]
        })))
        .mount(&server)
        .await;
    accept_sessions(&server).await;

    let report = machine.sweep(&server).await;

    assert_eq!(
        (report.ended, report.kept_back, report.sent_total()),
        (Some(Ended::Done), 2, 1)
    );
    let state = machine.state().load().unwrap();
    let unreadable = state.sessions[&key("claude-code", "unreadable")]
        .kept_back
        .clone()
        .unwrap();
    assert!(unreadable.reason.contains("usage"), "{}", unreadable.reason);
    let refused = state.sessions[&key("claude-code", "refused")]
        .kept_back
        .clone()
        .unwrap();
    assert!(
        refused.reason.contains("client_version is invalid"),
        "{}",
        refused.reason
    );

    let again = machine.sweep_with(None, never_connects).await;
    assert_eq!(
        again.ended,
        Some(Ended::NothingChanged),
        "kept back until it changes"
    );

    let read = status(&state, Some(true));
    assert_eq!(read.not_sent.len(), 2);
    assert_eq!(read.not_sent[0].directory.as_deref(), Some(held.path()));
}

#[tokio::test]
async fn a_session_kept_back_is_tried_again_by_a_newer_client() {
    let held = repository(HELD_URL);
    let mut machine = Machine::new();
    machine.claude.write_unreadable("unreadable", held.path());
    let server = server().await;
    accept_sessions(&server).await;
    machine.sweep(&server).await;

    machine.version = "0.12.0";
    let report = machine.sweep(&server).await;

    assert_eq!(
        (report.unchanged, report.kept_back),
        (0, 1),
        "read again, by the newer reader"
    );
}

#[tokio::test]
async fn a_disconnected_source_ends_the_sweep_and_keeps_nothing_back() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0]);
    machine.claude.write("s2", held.path(), &[2]);
    let server = server().await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "title": "Source not connected", "status": 422,
            "detail": "Connect the Coding agents source before sending sessions to it."
        })))
        .mount(&server)
        .await;

    let report = machine.sweep(&server).await;

    assert_eq!(
        (report.ended, report.kept_back, report.left),
        (Some(Ended::SourceNotConnected), 0, 2)
    );
    assert_eq!(sweep_exit(&report), 4);
    assert_eq!(sent(&server).await.len(), 1);
}

#[tokio::test]
async fn a_session_found_personal_stays_personal_after_its_worktree_is_deleted() {
    let checkout = repository(HELD_URL);
    let worktree = checkout.path().join("run");
    std::fs::create_dir_all(&worktree).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let moved = outside.path().join("gone-worktree");
    let machine = Machine::new();
    machine.claude.write("s1", &worktree, &[0]);
    let server = server().await;
    accept_sessions(&server).await;
    machine.sweep(&server).await;

    machine.claude.write("s1", &moved, &[0, 6]);
    machine.sweep(&server).await;

    let sent = sent(&server).await;
    assert_eq!(sent[1].1["session"]["scope"], "personal");
    assert_eq!(sent[1].1["session"]["repository_id"], 12);
}

#[tokio::test]
async fn since_narrows_the_sweep_to_sessions_changed_after_it() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("old", held.path(), &[0]);
    let long_ago =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options()
        .write(true)
        .open(machine.claude.transcript("old"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    machine.claude.write("new", held.path(), &[0]);
    let server = server().await;
    accept_sessions(&server).await;
    let api = api(&server);

    let since = Timestamp::from_millis(1_750_000_000_000);
    machine
        .sweep_with(Some(since), || async move { Connected::Api(Box::new(api)) })
        .await;

    let ids: Vec<String> = sent(&server).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, vec!["new".to_string()]);
}

#[tokio::test]
async fn each_turn_is_sent_with_when_it_was_typed_and_when_its_reply_ended() {
    let held = repository(HELD_URL);
    let machine = Machine::new();
    machine.claude.write("s1", held.path(), &[0, 7]);
    let server = server().await;
    accept_sessions(&server).await;

    machine.sweep(&server).await;

    let (_, body) = sent(&server).await.remove(0);
    assert_eq!(
        body["session"]["turns"],
        json!([
            { "at": "2026-12-01T09:00:00Z", "by": "person", "reply_ended_at": "2026-12-01T09:01:00Z" },
            { "at": "2026-12-01T09:07:00Z", "by": "person", "reply_ended_at": "2026-12-01T09:08:00Z" },
        ])
    );
    assert_eq!(body["session"]["started_at"], "2026-12-01T09:00:00Z");
    assert_eq!(body["session"]["ended_at"], "2026-12-01T09:08:00Z");
    assert_eq!(body["session"]["client"], "claude-code");
    assert_eq!(body["session"]["interactive"], true);
}

#[test]
fn since_reads_a_date_an_instant_or_an_age() {
    let now: jiff::Zoned = "2026-12-29T12:00:00+00:00[UTC]".parse().unwrap();
    let millis = |text| super::parse_since(text, &now).unwrap().as_millis();
    let at = |text: &str| text.parse::<jiff::Timestamp>().unwrap().as_millisecond();
    assert_eq!(millis("2026-12-01"), at("2026-12-01T00:00:00Z"));
    assert_eq!(millis("2026-12-01T09:00:00Z"), at("2026-12-01T09:00:00Z"));
    assert_eq!(millis("7d"), at("2026-12-22T12:00:00Z"));
    assert_eq!(millis("12h"), at("2026-12-29T00:00:00Z"));
    assert!(super::parse_since("last week", &now).is_err());
}

#[test]
fn status_counts_what_was_sent_by_scope_and_names_where_other_sessions_ran() {
    use super::state::{CaptureState, Sent, SessionRecord};
    use crate::api::SentScope;
    let sent = || {
        Some(Sent {
            fingerprint: "f".into(),
            at: jiff::Timestamp::UNIX_EPOCH,
        })
    };
    let mut state = CaptureState::default();
    for (id, scope, dir) in [
        ("a", SentScope::Personal, None),
        ("b", SentScope::Other, Some("/tmp/scratch")),
        ("c", SentScope::Other, Some("/tmp/scratch")),
        ("d", SentScope::Work, None),
    ] {
        state.sessions.insert(
            key("claude-code", id),
            SessionRecord {
                scope: Some(scope),
                sent: sent(),
                directory: dir.map(PathBuf::from),
                ..SessionRecord::default()
            },
        );
    }

    let read = status(&state, Some(false));
    assert_eq!(read.sent["personal"], 1);
    assert_eq!(read.sent["other"], 2);
    assert_eq!(read.other[0].sessions, 2);
    assert_eq!(super::status_exit(&read), 3, "no sweep yet");

    let lines = super::status_lines(&read, crate::ui::theme::tests::piped());
    assert_eq!(lines[0], "last sweep  - never");
    assert!(lines[1].starts_with("timer       not loaded"));
    assert_eq!(lines[2], "sent        other 2 · personal 1 · work 1");
    assert_eq!(lines[3], "not sent    0");
    assert_eq!(lines[5], "  2 /tmp/scratch");
}
