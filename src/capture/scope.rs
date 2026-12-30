//! Personal, work or other, decided on the machine from a session's directory and its git origin.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::api::{Repository, SentScope};
use crate::config::Capture;

/// A remote as `host/owner/name`, lower case, whatever form it was written in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Remote(String);

impl Remote {
    /// `git@host:owner/name.git`, `ssh://git@host:22/owner/name`, `https://host/owner/name`; a local path is none.
    pub fn parse(url: &str) -> Option<Remote> {
        let url = url.trim();
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => {
                let (authority, path) = rest.split_once('/')?;
                let host = authority.rsplit('@').next()?;
                (host.split(':').next()?, path)
            }
            None => {
                let (authority, path) = url.split_once(':')?;
                if authority.contains('/') || authority.is_empty() {
                    return None;
                }
                (authority.rsplit('@').next()?, path)
            }
        };
        let path = path.trim_matches('/');
        let path = path
            .strip_suffix(".git")
            .unwrap_or(path)
            .trim_end_matches('/');
        if host.is_empty() || path.is_empty() {
            return None;
        }
        Some(Remote(format!("{host}/{path}").to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A work rule's remote: a host, or a host/owner prefix, in any form a remote is written in.
fn remote_prefix(rule: &str) -> String {
    let rule = rule.trim();
    let rule = rule.split_once("://").map_or(rule, |(_, rest)| rest);
    let rule = rule.split_once('@').map_or(rule, |(_, rest)| rest);
    let rule = rule.replacen(':', "/", 1);
    let rule = rule.trim_matches('/');
    rule.strip_suffix(".git")
        .unwrap_or(rule)
        .to_ascii_lowercase()
}

/// Where a session worked, as far as the machine can tell.
pub trait Origins {
    /// The origin of the repository holding `directory`, or of the nearest existing ancestor inside a work tree when `directory` is gone.
    fn origin(&self, directory: &Path) -> Option<Remote>;
}

/// The `git` command, asked once per directory.
#[derive(Default)]
pub struct Git {
    asked: std::sync::Mutex<HashMap<PathBuf, Option<Remote>>>,
}

impl Origins for Git {
    fn origin(&self, directory: &Path) -> Option<Remote> {
        if let Some(known) = self.asked.lock().ok()?.get(directory) {
            return known.clone();
        }
        let found = repository_holding(directory).and_then(|dir| origin_url(&dir));
        let remote = found.as_deref().and_then(Remote::parse);
        if let Ok(mut asked) = self.asked.lock() {
            asked.insert(directory.to_path_buf(), remote.clone());
        }
        remote
    }
}

fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

fn inside_work_tree(dir: &Path) -> bool {
    git(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|out| out.status.success() && out.stdout.trim_ascii() == b"true")
}

/// A worktree reads its repository's config, so its origin is the repository's.
fn origin_url(dir: &Path) -> Option<String> {
    let out = git(dir)
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|url| !url.is_empty())
}

fn repository_holding(directory: &Path) -> Option<PathBuf> {
    if directory.is_dir() {
        return inside_work_tree(directory).then(|| directory.to_path_buf());
    }
    directory
        .ancestors()
        .skip(1)
        .filter(|dir| dir.is_dir())
        .find(|dir| inside_work_tree(dir))
        .map(Path::to_path_buf)
}

/// The repositories engineer holds, by the remote each names.
#[derive(Debug, Default)]
pub struct Held(HashMap<Remote, i64>);

impl Held {
    pub fn new(repositories: &[Repository]) -> Self {
        Held(
            repositories
                .iter()
                .filter_map(|repo| {
                    let remote = Remote::parse(repo.repo_url.as_deref()?)?;
                    Some((remote, repo.id))
                })
                .collect(),
        )
    }

    fn id(&self, remote: &Remote) -> Option<i64> {
        self.0.get(remote).copied()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decided {
    Personal { repository_id: i64 },
    Work,
    Other,
}

impl Decided {
    pub fn scope(self) -> SentScope {
        match self {
            Decided::Personal { .. } => SentScope::Personal,
            Decided::Work => SentScope::Work,
            Decided::Other => SentScope::Other,
        }
    }
}

/// A held origin first, then the work rule, then other.
pub fn decide(directory: &Path, origins: &dyn Origins, rule: &Capture, held: &Held) -> Decided {
    let origin = origins.origin(directory);
    if let Some(repository_id) = origin.as_ref().and_then(|remote| held.id(remote)) {
        return Decided::Personal { repository_id };
    }
    if is_work(directory, origin.as_ref(), rule) {
        return Decided::Work;
    }
    Decided::Other
}

/// On the path as written, so a directory since deleted still matches its root.
fn is_work(directory: &Path, origin: Option<&Remote>, rule: &Capture) -> bool {
    let under_root = rule
        .work_directories
        .iter()
        .any(|root| directory.starts_with(root));
    let on_remote = origin.is_some_and(|remote| {
        rule.work_remotes
            .iter()
            .map(|r| remote_prefix(r))
            .any(|prefix| {
                !prefix.is_empty()
                    && (remote.as_str() == prefix
                        || remote.as_str().starts_with(&format!("{prefix}/")))
            })
    });
    under_root || on_remote
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::process::Command;

    /// A git repository in a temporary directory whose origin is `url`.
    pub fn repository(url: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run(&["init", "-q"]);
        run(&["remote", "add", "origin", url]);
        dir
    }

    fn held(id: i64, url: &str) -> Held {
        Held::new(&[Repository {
            id,
            name: "placeholder".into(),
            repo_url: Some(url.into()),
        }])
    }

    #[test]
    fn a_remote_reads_the_same_in_its_ssh_and_https_forms_and_any_case() {
        let forms = [
            "git@github.com:Owner/Name.git",
            "ssh://git@github.com:22/owner/name",
            "https://github.com/owner/name.git",
            "https://user@GitHub.com/owner/name/",
        ];
        for form in forms {
            assert_eq!(
                Remote::parse(form).unwrap().as_str(),
                "github.com/owner/name",
                "{form}"
            );
        }
        assert_eq!(Remote::parse("/srv/git/name.git"), None);
    }

    #[test]
    fn a_session_on_a_held_origin_is_personal_with_that_repository() {
        let repo = repository("git@github.com:owner/held.git");
        let decided = decide(
            repo.path(),
            &Git::default(),
            &Capture::default(),
            &held(12, "https://github.com/owner/held"),
        );
        assert_eq!(decided, Decided::Personal { repository_id: 12 });
    }

    #[test]
    fn a_worktree_is_resolved_to_its_repository() {
        let repo = repository("git@github.com:owner/held.git");
        Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["commit", "-q", "--allow-empty", "-m", "first"])
            .status()
            .unwrap();
        let outside = tempfile::tempdir().unwrap();
        let worktree = outside.path().join("run");
        let status = Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["worktree", "add", "-q"])
            .arg(&worktree)
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());

        let decided = decide(
            &worktree,
            &Git::default(),
            &Capture::default(),
            &held(7, "https://github.com/owner/held"),
        );
        assert_eq!(decided, Decided::Personal { repository_id: 7 });
    }

    #[test]
    fn a_deleted_directory_is_read_from_the_nearest_ancestor_inside_a_work_tree() {
        let repo = repository("https://github.com/owner/held");
        let gone = repo.path().join("worktrees").join("deleted-run");
        let decided = decide(
            &gone,
            &Git::default(),
            &Capture::default(),
            &held(3, "git@github.com:owner/held.git"),
        );
        assert_eq!(decided, Decided::Personal { repository_id: 3 });
    }

    #[test]
    fn a_work_rule_matches_a_root_whether_or_not_it_exists_or_a_remote_prefix() {
        let root = tempfile::tempdir().unwrap();
        let rule = Capture {
            work_directories: vec![root.path().to_path_buf()],
            work_remotes: vec![
                "https://GitLab.acme.example/".into(),
                "github.com/acme".into(),
            ],
        };
        let nowhere = Held::default();

        let deleted = root.path().join("gone").join("checkout");
        assert_eq!(
            decide(&deleted, &Git::default(), &rule, &nowhere),
            Decided::Work
        );

        let elsewhere = repository("git@gitlab.acme.example:team/service.git");
        assert_eq!(
            decide(elsewhere.path(), &Git::default(), &rule, &nowhere),
            Decided::Work
        );

        let owner = repository("https://github.com/acme/service.git");
        assert_eq!(
            decide(owner.path(), &Git::default(), &rule, &nowhere),
            Decided::Work
        );

        let not_the_owner = repository("https://github.com/acmeco/service.git");
        assert_eq!(
            decide(not_the_owner.path(), &Git::default(), &rule, &nowhere),
            Decided::Other
        );
    }

    #[test]
    fn a_session_matching_nothing_is_other() {
        let repo = repository("git@github.com:someone/else.git");
        assert_eq!(
            decide(
                repo.path(),
                &Git::default(),
                &Capture::default(),
                &held(1, "https://github.com/owner/held")
            ),
            Decided::Other
        );
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(
            decide(
                plain.path(),
                &Git::default(),
                &Capture::default(),
                &Held::default()
            ),
            Decided::Other
        );
    }
}
