//! Which ticket and node a session served, from `errands runs --json` when errands is installed.

use std::collections::HashMap;
use std::process::{Command, Stdio};

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub ticket: Option<String>,
    pub node: Option<String>,
    /// When errands launched the agent for this run, handing it one prompt as an argument.
    pub started_at: Option<jiff::Timestamp>,
}

/// The runs a tool on the machine started, by the session id it handed the agent; a session resumed for a later round has several.
pub trait Runs {
    fn by_session(&self) -> HashMap<String, Vec<Run>>;
}

/// The `errands` command on `PATH`; absent, failing or older than its session ids, it names no run.
pub struct Errands;

impl Runs for Errands {
    fn by_session(&self) -> HashMap<String, Vec<Run>> {
        let out = Command::new("errands")
            .args(["runs", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(out) if out.status.success() => parse(&out.stdout),
            Ok(out) => {
                tracing::info!(status = ?out.status, "errands runs answered no runs");
                HashMap::new()
            }
            Err(e) => {
                tracing::debug!(error = %e, "errands is not installed");
                HashMap::new()
            }
        }
    }
}

#[derive(Deserialize)]
struct Listed {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default, rename = "ref")]
    item_ref: Option<String>,
    #[serde(default)]
    node: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
}

/// The array `errands runs --json` prints, one object a run.
pub fn parse(json: &[u8]) -> HashMap<String, Vec<Run>> {
    let Ok(listed) = serde_json::from_slice::<Vec<Listed>>(json) else {
        tracing::info!("errands runs printed no list this client reads");
        return HashMap::new();
    };
    let mut runs: HashMap<String, Vec<Run>> = HashMap::new();
    for run in listed {
        let Some(session) = run.session_id else {
            continue;
        };
        runs.entry(session).or_default().push(Run {
            ticket: run.item_ref,
            node: run.node,
            started_at: run.started_at.and_then(|at| at.parse().ok()),
        });
    }
    for of_session in runs.values_mut() {
        of_session.sort_by_key(|run| run.started_at);
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_found_by_its_session_id_with_its_ticket_node_and_start() {
        let json = br#"[
          {"run_id":3,"route":"engineer","ref":"1883","node":"review","stage":"ended",
           "harness":"claude","session_id":"6f1c2d9e","started_at":"2026-12-01T10:00:00Z","ended_at":null},
          {"run_id":2,"route":"engineer","ref":"1883","node":"implement","stage":"ended",
           "harness":"claude","session_id":"6f1c2d9e","started_at":"2026-12-01T09:00:00Z",
           "ended_at":"2026-12-01T09:40:00Z","branch":"b","worktree":"/w","usage":null},
          {"run_id":1,"route":"engineer","ref":"1882","node":null,"stage":"ended",
           "harness":"claude","session_id":null,"started_at":"2026-11-30T09:00:00Z"}
        ]"#;
        let runs = parse(json);
        assert_eq!(runs.len(), 1);
        let of_session = &runs["6f1c2d9e"];
        assert_eq!(of_session.len(), 2, "a resumed session has a run a round");
        assert_eq!(
            of_session[0],
            Run {
                ticket: Some("1883".into()),
                node: Some("implement".into()),
                started_at: Some("2026-12-01T09:00:00Z".parse().unwrap()),
            },
            "oldest first"
        );
    }

    #[test]
    fn output_that_is_not_the_list_names_no_run() {
        assert!(parse(b"run_id route ref\n").is_empty());
        assert!(parse(br#"{"run":{}}"#).is_empty());
    }
}
