//! Which ticket and node a session served, from `errands runs --json` when errands is installed.

use std::collections::HashMap;
use std::process::{Command, Stdio};

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub ticket: Option<String>,
    pub node: Option<String>,
}

/// The runs a tool on the machine started, by the session id it handed the agent.
pub trait Runs {
    fn by_session(&self) -> HashMap<String, Run>;
}

/// The `errands` command on `PATH`; absent, failing or older than its session ids, it names no run.
pub struct Errands;

impl Runs for Errands {
    fn by_session(&self) -> HashMap<String, Run> {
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
}

/// The array `errands runs --json` prints, one object a run.
pub fn parse(json: &[u8]) -> HashMap<String, Run> {
    let Ok(listed) = serde_json::from_slice::<Vec<Listed>>(json) else {
        tracing::info!("errands runs printed no list this client reads");
        return HashMap::new();
    };
    listed
        .into_iter()
        .filter_map(|run| {
            Some((
                run.session_id?,
                Run {
                    ticket: run.item_ref,
                    node: run.node,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_found_by_its_session_id_with_its_ticket_and_node() {
        let json = br#"[
          {"run_id":2,"route":"engineer","ref":"1883","node":"implement","stage":"ended",
           "harness":"claude","session_id":"6f1c2d9e","branch":"b","worktree":"/w","usage":null},
          {"run_id":1,"route":"engineer","ref":"1882","node":null,"stage":"ended",
           "harness":"claude","session_id":null}
        ]"#;
        let runs = parse(json);
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs["6f1c2d9e"],
            Run {
                ticket: Some("1883".into()),
                node: Some("implement".into())
            }
        );
    }

    #[test]
    fn output_that_is_not_the_list_names_no_run() {
        assert!(parse(b"run_id route ref\n").is_empty());
        assert!(parse(br#"{"run":{}}"#).is_empty());
    }
}
