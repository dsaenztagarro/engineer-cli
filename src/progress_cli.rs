//! Headless `engineer progress` (alias `pace`) — the one-shot twin of the pace
//! meters (the terminal-surface record).

use clap::Args;
use color_eyre::eyre::Result;

use crate::api::{ApiClient, PaceState, Progress, ProgressReading};
use crate::auth::TokenProvider;
use crate::config::Config;
use crate::ui::theme::{paint, Ink, Palette};

#[derive(Args)]
pub struct ProgressArgs {
    /// Emit the structured payload as JSON.
    #[arg(long)]
    json: bool,
    /// Status-bar form: a single line — `✓ pace` on track, `⚠ pace behind Nh`
    /// when trailing, empty when no targets are declared.
    #[arg(long)]
    short: bool,
    /// An ISO week id (`YYYY-Www`); defaults to the current study week.
    #[arg(long)]
    week: Option<String>,
}

pub async fn run(cfg: &Config, args: ProgressArgs) -> Result<i32> {
    let provider = TokenProvider::new(cfg.clone()).await?;
    let token = provider.access_token().await?;
    let api = ApiClient::with_token(cfg.api_url.clone(), token);
    let palette = Palette::headless(cfg.ui.glyphs);

    let progress = api.get_progress(args.week.as_deref()).await?;

    if args.json {
        println!("{}", json_progress(&progress));
    } else if args.short {
        let line = short_line(&progress, palette);
        if !line.is_empty() {
            println!("{line}");
        }
    } else {
        for line in human_lines(&progress, palette) {
            println!("{line}");
        }
    }
    Ok(exit_code(&progress))
}

fn behind(progress: &Progress) -> Vec<&ProgressReading> {
    progress
        .targets
        .iter()
        .filter(|r| r.state == PaceState::Behind)
        .collect()
}

/// `1` is left to the eyre error path — a failed read.
fn exit_code(progress: &Progress) -> i32 {
    if behind(progress).is_empty() {
        0
    } else {
        2
    }
}

fn human_lines(progress: &Progress, palette: Palette) -> Vec<String> {
    let mut out = Vec::new();
    let pct = (progress.week.now_fraction * 100.0).round() as i64;
    out.push(paint(
        &format!("{}  ·  now {pct}%", progress.week.id),
        Ink::Muted,
        palette,
    ));

    if progress.targets.is_empty() {
        out.push(paint(
            "no targets — declare one: engineer target declare --domain <id> --hours <n>",
            Ink::Muted,
            palette,
        ));
        return out;
    }

    for r in &progress.targets {
        out.push(target_line(r, palette));
    }
    out.push(summary_line(progress, palette));
    out
}

fn target_line(r: &ProgressReading, palette: Palette) -> String {
    let name = r.target.scope.name().to_lowercase();
    let nums = format!("{:.1}/{}h", r.actual_hours(), fmt_hours(r.hours_per_week));
    let words = match r.state {
        PaceState::Met => "met".to_string(),
        _ => format!("{:+.1}h {}", r.delta_hours(), r.state.word()),
    };
    let state = paint(&words, r.state.mark().ink, palette);
    format!("{name}  {nums}  {state}")
}

fn summary_line(progress: &Progress, palette: Palette) -> String {
    let behind = behind(progress);
    if behind.is_empty() {
        let on_pace = PaceState::OnPace.mark();
        return paint(
            &format!("all targets on pace {}", on_pace.text(&palette)),
            on_pace.ink,
            palette,
        );
    }
    let total: f64 = behind.iter().map(|r| r.delta_hours().abs()).sum();
    // Readings arrive largest-gap-first, so the first behind row is the worst.
    let worst = behind[0].target.scope.name().to_lowercase();
    paint(
        &format!("behind {total:.1}h total · largest gap \"{worst}\""),
        PaceState::Behind.mark().ink,
        palette,
    )
}

fn short_line(progress: &Progress, palette: Palette) -> String {
    if progress.targets.is_empty() {
        return String::new();
    }
    let behind = behind(progress);
    if behind.is_empty() {
        return format!("{} pace", PaceState::OnPace.mark().painted(palette));
    }
    let total: f64 = behind.iter().map(|r| r.delta_hours().abs()).sum();
    format!(
        "{} pace behind {total:.1}h",
        PaceState::Behind.mark().painted(palette)
    )
}

fn json_progress(progress: &Progress) -> serde_json::Value {
    let targets: Vec<serde_json::Value> = progress
        .targets
        .iter()
        .map(|r| {
            serde_json::json!({
                "scope": r.target.scope.name(),
                "axis": r.target.axis,
                "hours_per_week": r.hours_per_week,
                "actual_minutes": r.actual_minutes,
                "expected_minutes": r.expected_minutes,
                "delta_minutes": r.delta_minutes,
                "state": state_machine(r.state),
            })
        })
        .collect();

    let behind = behind(progress);
    let behind_json = serde_json::json!({
        "count": behind.len(),
        "total_hours": behind.iter().map(|r| r.delta_hours().abs()).sum::<f64>(),
        "worst": behind.first().map(|r| r.target.scope.name()),
    });

    let kind_mix: Vec<serde_json::Value> = progress
        .kind_mix
        .iter()
        .map(|k| serde_json::json!({ "kind": k.kind, "minutes": k.minutes }))
        .collect();
    let rollup = serde_json::json!({
        "by_kind": kind_mix.clone(),
        "by_domain": serde_json::Value::Null,
        "by_intent": serde_json::Value::Null,
    });

    serde_json::json!({
        "week": {
            "id": progress.week.id,
            "monday": progress.week.monday.to_string(),
            "elapsed_days": progress.week.elapsed_days,
            "now_fraction": progress.week.now_fraction,
        },
        "targets": targets,
        "behind": behind_json,
        "kind_mix": kind_mix,
        "rollup": rollup,
        "totals": {
            "actual_minutes": progress.totals.actual_minutes,
            "activity_count": progress.totals.activity_count,
            "thin": progress.totals.thin,
        },
    })
}

fn state_machine(state: PaceState) -> &'static str {
    match state {
        PaceState::Met => "met",
        PaceState::Behind => "behind",
        PaceState::OnPace => "on_pace",
    }
}

fn fmt_hours(hours: f64) -> String {
    if hours.fract().abs() < 1e-9 {
        format!("{hours:.0}")
    } else {
        format!("{hours:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::tests::{coloured, drawn, piped};
    use url::Url;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn body(states: &[(&str, &str, f64, i64, i64)]) -> serde_json::Value {
        // (scope_name, state, hours_per_week, actual_minutes, delta_minutes)
        let targets: Vec<serde_json::Value> = states
            .iter()
            .enumerate()
            .map(|(i, (name, state, hpw, actual, delta))| {
                serde_json::json!({
                    "target": {
                        "id": i as i64 + 1, "axis": "domain",
                        "scope": { "axis": "domain", "value": i as i64 + 1,
                                   "domain": { "id": i as i64 + 1, "name": name } },
                        "hours_per_week": hpw, "active": true, "retired": false
                    },
                    "hours_per_week": hpw, "actual_minutes": actual,
                    "expected_minutes": actual - delta, "delta_minutes": delta, "state": state
                })
            })
            .collect();
        serde_json::json!({
            "week": { "id": "2026-W29", "monday": "2026-07-13", "sunday": "2026-07-19",
                      "elapsed_days": 2, "now_fraction": 0.28 },
            "targets": targets,
            "kind_mix": [ { "kind": "coding", "minutes": 180 } ], "bloom": [],
            "totals": { "actual_minutes": 132, "activity_count": 3, "thin": false }
        })
    }

    async fn fetch(server: &MockServer) -> Progress {
        let api = ApiClient::with_token(Url::parse(&server.uri()).unwrap(), "t".into());
        api.get_progress(None).await.unwrap()
    }

    async fn serve(body: serde_json::Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/progress"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn behind_target_sets_exit_2_and_short_names_the_gap() {
        // 132 actual min = 2.2h against 6h, 108 min behind.
        let server = serve(body(&[("Distributed Systems", "behind", 6.0, 132, -108)])).await;
        let p = fetch(&server).await;
        assert_eq!(exit_code(&p), 2);
        assert!(
            short_line(&p, piped()).contains("behind 1.8h"),
            "{}",
            short_line(&p, piped())
        );
        // Bare form: greppable, no ANSI when not coloured.
        let lines = human_lines(&p, piped());
        assert!(lines
            .iter()
            .any(|l| l.contains("distributed systems  2.2/6h  -1.8h behind")));
        assert!(
            lines.iter().all(|l| !l.contains('\x1b')),
            "no ANSI when uncoloured"
        );
    }

    #[tokio::test]
    async fn on_pace_is_calm_and_exits_0() {
        let server = serve(body(&[("Coding", "met", 4.0, 240, 60)])).await;
        let p = fetch(&server).await;
        assert_eq!(exit_code(&p), 0);
        assert_eq!(
            short_line(&p, piped()),
            format!("{} pace", drawn(PaceState::OnPace.mark()))
        );
        assert!(human_lines(&p, piped()).iter().any(|l| l.contains(&format!(
            "all targets on pace {}",
            drawn(PaceState::OnPace.mark())
        ))));
    }

    #[tokio::test]
    async fn a_met_target_reads_in_the_success_ink_on_a_terminal() {
        let server = serve(body(&[("Coding", "met", 4.0, 240, 60)])).await;
        let p = fetch(&server).await;
        let line = target_line(&p.targets[0], coloured());
        assert!(
            line.ends_with(&format!(
                "\x1b[38;5;{}mmet\x1b[0m",
                crate::ui::tokens::NOTICE_SUCCESS
            )),
            "{line:?}"
        );
    }

    #[tokio::test]
    async fn no_targets_short_is_empty_and_exits_0() {
        let server = serve(body(&[])).await;
        let p = fetch(&server).await;
        assert_eq!(exit_code(&p), 0);
        assert_eq!(short_line(&p, piped()), "");
        assert!(human_lines(&p, piped())
            .iter()
            .any(|l| l.contains("no targets")));
    }

    #[tokio::test]
    async fn json_carries_targets_behind_fold_and_totals() {
        let server = serve(body(&[
            ("Distributed Systems", "behind", 6.0, 132, -108),
            ("Coding", "met", 4.0, 240, 60),
        ]))
        .await;
        let p = fetch(&server).await;
        let v = json_progress(&p);
        assert_eq!(v["week"]["id"], "2026-W29");
        assert_eq!(v["targets"].as_array().unwrap().len(), 2);
        assert_eq!(v["targets"][0]["state"], "behind");
        assert_eq!(v["behind"]["count"], 1);
        assert_eq!(v["behind"]["worst"], "Distributed Systems");
        assert_eq!(v["kind_mix"][0]["kind"], "coding");
        assert_eq!(v["kind_mix"][0]["minutes"], 180);
        assert_eq!(v["totals"]["activity_count"], 3);
    }

    #[tokio::test]
    async fn json_rollup_carries_by_kind_and_marks_absent_facets() {
        let server = serve(body(&[("Coding", "met", 4.0, 240, 60)])).await;
        let p = fetch(&server).await;
        let v = json_progress(&p);
        assert_eq!(v["rollup"]["by_kind"][0]["kind"], "coding");
        assert_eq!(v["rollup"]["by_kind"][0]["minutes"], 180);
        // The payload carries no by-domain / by-intent split.
        assert!(v["rollup"]["by_domain"].is_null());
        assert!(v["rollup"]["by_intent"].is_null());
        // The top-level `kind_mix` stays byte-stable beside the rollup.
        assert_eq!(v["kind_mix"][0]["kind"], "coding");
        assert_eq!(v["kind_mix"][0]["minutes"], 180);
    }

    #[tokio::test]
    async fn piped_plain_form_is_byte_stable() {
        // The rollup belongs to `--json`; the greppable form must not gain a line.
        let server = serve(body(&[("Coding", "met", 4.0, 240, 60)])).await;
        let p = fetch(&server).await;
        let lines = human_lines(&p, piped());
        assert_eq!(
            lines,
            vec![
                "2026-W29  ·  now 28%".to_string(),
                "coding  4.0/4h  met".to_string(),
                format!("all targets on pace {}", drawn(PaceState::OnPace.mark())),
            ]
        );
        assert!(lines.iter().all(|l| !l.contains("where it went")));
        assert!(lines.iter().all(|l| !l.contains("rollup")));
    }

    #[tokio::test]
    async fn every_progress_verb_piped_prints_no_private_use_codepoint() {
        use crate::ui::theme::tests::{assert_no_private_use, piped_declaring};
        let met = fetch(&serve(body(&[("Coding", "met", 4.0, 240, 60)])).await).await;
        let behind = fetch(&serve(body(&[("Coding", "behind", 4.0, 60, -180)])).await).await;
        let mut printed = Vec::new();
        for declared in [None, Some(cli_ui::GlyphForm::Nerd)] {
            let palette = piped_declaring(declared);
            let mut lines = Vec::new();
            for p in [&met, &behind] {
                lines.push(short_line(p, palette));
                lines.extend(human_lines(p, palette));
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
            .any(|l| l.contains(drawn(PaceState::Behind.mark()))));
    }
}
