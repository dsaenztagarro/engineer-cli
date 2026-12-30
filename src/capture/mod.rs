//! Headless `engineer capture` — the sweep of coding-agent sessions, its timer and its status.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use color_eyre::eyre::{eyre, Result};
use serde::Serialize;

use crate::api::SentScope;
use crate::config::Config;
use crate::ui::theme::{paint, Ink, Palette};

pub mod errands;
pub mod launchd;
pub mod scope;
pub mod signin;
pub mod state;
pub mod sweep;

#[cfg(test)]
mod tests;

use state::{CaptureState, Ended, StateFile};

#[derive(Args)]
pub struct CaptureArgs {
    #[command(subcommand)]
    cmd: CaptureCmd,
}

#[derive(Subcommand)]
enum CaptureCmd {
    /// Send every coding-agent session not yet sent in its current state;
    /// exit 0 done · 3 not now (offline, server busy) · 4 needs you (sign in, source).
    Sweep {
        /// Only sessions changed since then: a date (`2026-12-01`), an instant, or `7d` / `12h` ago.
        #[arg(long)]
        since: Option<String>,
    },
    /// When the last sweep ran and how it ended, whether the timer is loaded,
    /// what was sent by scope and each session not sent, with why.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Install the launchd agent that sweeps every 10 minutes and at login (macOS).
    Install,
    /// Remove that agent (macOS).
    Uninstall,
}

pub async fn run(cfg: &Config, environment: &str, args: CaptureArgs) -> Result<i32> {
    let dir = Config::log_dir()?;
    let palette = Palette::headless(cfg.ui.glyphs);
    match args.cmd {
        CaptureCmd::Sweep { since } => sweep_cli(cfg, &dir, since.as_deref(), palette).await,
        CaptureCmd::Status { json } => {
            let state = StateFile::in_dir(&dir).load()?;
            let loaded = cfg!(target_os = "macos").then(|| {
                use launchd::Launchctl as _;
                launchd::System.is_loaded()
            });
            let read = status(&state, loaded);
            if json {
                println!("{}", serde_json::to_string(&read)?);
            } else {
                for line in status_lines(&read, palette) {
                    println!("{line}");
                }
            }
            Ok(status_exit(&read))
        }
        CaptureCmd::Install => {
            if !cfg!(target_os = "macos") {
                eprintln!("{}", launchd::refused_off_macos("install"));
                return Ok(1);
            }
            let program = std::env::current_exe()?.canonicalize()?;
            std::fs::create_dir_all(&dir)?;
            let log = dir.join(launchd::LOG_FILE);
            let env = launchd::carried_environment(std::env::vars(), environment);
            let contents = launchd::plist(&program, &log, &env);
            let path = launchd::install(&launchd::agents_dir()?, &contents, &launchd::System)?;
            println!(
                "timer installed · {} · every {} minutes and at login",
                path.display(),
                launchd::INTERVAL_SECONDS / 60
            );
            println!("  log  {}", log.display());
            Ok(0)
        }
        CaptureCmd::Uninstall => {
            if !cfg!(target_os = "macos") {
                eprintln!("{}", launchd::refused_off_macos("uninstall"));
                return Ok(1);
            }
            if launchd::uninstall(&launchd::agents_dir()?, &launchd::System)? {
                println!("timer removed");
            } else {
                println!("no timer was installed");
            }
            Ok(0)
        }
    }
}

async fn sweep_cli(cfg: &Config, dir: &Path, since: Option<&str>, palette: Palette) -> Result<i32> {
    let since = since
        .map(|text| parse_since(text, &jiff::Zoned::now()))
        .transpose()?;
    let stores = session_reader::stores_from_env();
    let file = StateFile::in_dir(dir);
    let origins = scope::Git::default();
    let sweep = sweep::Sweep {
        stores: &stores,
        state: &file,
        since,
        rule: &cfg.capture,
        origins: &origins,
        runs: &errands::Errands,
        version: env!("CARGO_PKG_VERSION"),
    };
    let report = sweep
        .run(|| async {
            use std::io::IsTerminal as _;
            let attended = std::io::stdin().is_terminal();
            let tokens = std::sync::Arc::new(signin::Keyring {
                cfg: cfg.clone(),
                attended,
            });
            let patience = (!attended).then_some(signin::KEYCHAIN_PATIENCE);
            signin::connect(cfg, tokens, patience).await
        })
        .await?;
    let (out, err) = sweep_lines(&report, palette);
    if let Some(line) = out {
        println!("{line}");
    }
    if let Some(line) = err {
        eprintln!("{line}");
    }
    Ok(sweep_exit(&report))
}

/// `0` done or nothing to do · `3` not now: offline or the server busy, the rest wait · `4` needs you: sign in, or connect the source.
pub fn sweep_exit(report: &sweep::Report) -> i32 {
    match report.ended {
        None | Some(Ended::Done | Ended::NothingChanged) => 0,
        Some(Ended::Offline | Ended::ServerBusy) => 3,
        Some(Ended::SignInNeeded | Ended::KeychainAsked | Ended::SourceNotConnected) => 4,
    }
}

fn what_to_do(ended: Ended) -> Option<&'static str> {
    match ended {
        Ended::SignInNeeded => Some("run `engineer login`"),
        Ended::KeychainAsked => {
            Some("run `engineer capture sweep` once by hand and allow it when the keychain asks")
        }
        Ended::SourceNotConnected => Some("run `engineer inbox connect agent`"),
        Ended::Offline | Ended::ServerBusy => Some("the next sweep sends the rest"),
        Ended::Done | Ended::NothingChanged => None,
    }
}

fn sent_words(sent: &BTreeMap<&'static str, u64>) -> String {
    let total: u64 = sent.values().sum();
    if total == 0 {
        return "sent 0".into();
    }
    let parts: Vec<String> = sent
        .iter()
        .map(|(scope, n)| format!("{scope} {n}"))
        .collect();
    format!("sent {total} ({})", parts.join(" · "))
}

/// The line on stdout, and the line on stderr when the sweep could not finish.
fn sweep_lines(report: &sweep::Report, palette: Palette) -> (Option<String>, Option<String>) {
    let Some(ended) = report.ended else {
        return (
            Some("a sweep is already running — nothing to do".into()),
            None,
        );
    };
    let now = jiff::Timestamp::now();
    let summary = format!(
        "{now} {} · {} · kept back {} · unchanged {}",
        ended.words(),
        sent_words(&report.sent),
        report.kept_back,
        report.unchanged
    );
    let err = what_to_do(ended).map(|todo| {
        let detail = report
            .detail
            .as_deref()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        paint(
            &format!("{}{detail} — {} left; {todo}", ended.words(), report.left),
            Ink::Warn,
            palette,
        )
    });
    (Some(summary), err)
}

/// `2026-12-01` (from that day's start, here), an RFC 3339 instant, or `7d` / `12h` before now.
pub fn parse_since(text: &str, now: &jiff::Zoned) -> Result<session_reader::Timestamp> {
    let text = text.trim();
    let millis = |ts: jiff::Timestamp| session_reader::Timestamp::from_millis(ts.as_millisecond());
    if let Some((n, unit)) = text
        .strip_suffix('d')
        .map(|n| (n, 24))
        .or_else(|| text.strip_suffix('h').map(|n| (n, 1)))
    {
        if let Ok(n) = n.parse::<i64>() {
            let ago = jiff::SignedDuration::from_hours(n * unit);
            return Ok(millis(now.timestamp() - ago));
        }
    }
    if let Ok(ts) = text.parse::<jiff::Timestamp>() {
        return Ok(millis(ts));
    }
    if let Ok(date) = text.parse::<jiff::civil::Date>() {
        let start = date.to_zoned(now.time_zone().clone())?;
        return Ok(millis(start.timestamp()));
    }
    Err(eyre!(
        "--since {text:?}: give a date (2026-12-01), an instant (2026-12-01T09:00:00Z), or 7d / 12h"
    ))
}

#[derive(Debug, Serialize, PartialEq)]
pub struct NotSent {
    pub client: String,
    pub id: String,
    pub reason: String,
    pub at: jiff::Timestamp,
    pub directory: Option<PathBuf>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct OtherDirectory {
    pub directory: PathBuf,
    pub sessions: u64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Status {
    pub last_sweep: Option<state::LastSweep>,
    /// None where there is no launchd.
    pub agent_loaded: Option<bool>,
    pub sent: BTreeMap<&'static str, u64>,
    pub not_sent: Vec<NotSent>,
    /// Where the sessions kept to counts as `other` ran, so a work rule can be written for them.
    pub other: Vec<OtherDirectory>,
}

pub fn status(state: &CaptureState, agent_loaded: Option<bool>) -> Status {
    let mut sent: BTreeMap<&'static str, u64> =
        [SentScope::Personal, SentScope::Work, SentScope::Other]
            .into_iter()
            .map(|scope| (scope.word(), 0))
            .collect();
    let mut other: BTreeMap<PathBuf, u64> = BTreeMap::new();
    let mut not_sent = Vec::new();
    for (key, record) in &state.sessions {
        if let (Some(scope), Some(_)) = (record.scope, &record.sent) {
            *sent.entry(scope.word()).or_default() += 1;
            if scope == SentScope::Other {
                if let Some(dir) = &record.directory {
                    *other.entry(dir.clone()).or_default() += 1;
                }
            }
        }
        if let Some(kept) = &record.kept_back {
            let (client, id) = key.split_once('/').unwrap_or((key, ""));
            not_sent.push(NotSent {
                client: client.into(),
                id: id.into(),
                reason: kept.reason.clone(),
                at: kept.at,
                directory: record.directory.clone(),
            });
        }
    }
    let mut other: Vec<OtherDirectory> = other
        .into_iter()
        .map(|(directory, sessions)| OtherDirectory {
            directory,
            sessions,
        })
        .collect();
    other.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then(a.directory.cmp(&b.directory))
    });
    Status {
        last_sweep: state.last_sweep.clone(),
        agent_loaded,
        sent,
        not_sent,
        other,
    }
}

/// `0` the last sweep finished · `3` none yet, or the last could not finish for now · `4` the last needs you.
pub fn status_exit(status: &Status) -> i32 {
    match status.last_sweep.as_ref().map(|s| s.ended) {
        Some(Ended::Done | Ended::NothingChanged) => 0,
        None | Some(Ended::Offline | Ended::ServerBusy) => 3,
        Some(Ended::SignInNeeded | Ended::KeychainAsked | Ended::SourceNotConnected) => 4,
    }
}

/// Fixed lines in a fixed order, `-` for what is absent.
pub fn status_lines(status: &Status, palette: Palette) -> Vec<String> {
    let mut lines = Vec::new();
    match &status.last_sweep {
        Some(last) => {
            let ink = match last.ended {
                Ended::Done | Ended::NothingChanged => Ink::Muted,
                _ => Ink::Warn,
            };
            let detail = last
                .detail
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            lines.push(format!(
                "last sweep  {} {} · sent {} · kept back {} · left {}{detail}",
                last.ended_at,
                paint(last.ended.words(), ink, palette),
                last.sent,
                last.kept_back,
                last.left
            ));
            if let Some(todo) = what_to_do(last.ended) {
                lines.push(paint(&format!("            {todo}"), Ink::Warn, palette));
            }
        }
        None => lines.push("last sweep  - never".into()),
    }
    lines.push(format!(
        "timer       {}",
        match status.agent_loaded {
            Some(true) => "loaded".to_string(),
            Some(false) => paint(
                "not loaded — `engineer capture install`",
                Ink::Warn,
                palette
            ),
            None => "- no launchd here; run `engineer capture sweep` yourself".into(),
        }
    ));
    let parts: Vec<String> = status
        .sent
        .iter()
        .map(|(scope, n)| format!("{scope} {n}"))
        .collect();
    lines.push(format!("sent        {}", parts.join(" · ")));
    lines.push(format!("not sent    {}", status.not_sent.len()));
    for kept in &status.not_sent {
        let dir = kept
            .directory
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "-".into());
        lines.push(format!(
            "  {} {} {dir} — {}",
            kept.client, kept.id, kept.reason
        ));
    }
    if !status.other.is_empty() {
        lines.push(format!("other in    {} directories", status.other.len()));
        for other in &status.other {
            lines.push(format!(
                "  {} {}",
                other.sessions,
                other.directory.display()
            ));
        }
    }
    lines
}
