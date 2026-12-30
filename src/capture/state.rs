//! What the sweep sent, kept beside the offline queue: per session its fingerprint, the scope decided and when; and how the last sweep ended.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::api::SentScope;

pub const FILE: &str = "capture.json";
const LOCK: &str = "capture.lock";
const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ended {
    /// Every changed session was sent, or kept back with its reason.
    Done,
    NothingChanged,
    SignInNeeded,
    /// The keychain wants a person to allow this binary before it hands over the sign-in.
    KeychainAsked,
    SourceNotConnected,
    /// The server could not be reached; the rest wait for the next sweep.
    Offline,
    /// The server answered "not now" (429 or 5xx); the rest wait for the next sweep.
    ServerBusy,
}

impl Ended {
    pub fn words(self) -> &'static str {
        match self {
            Ended::Done => "done",
            Ended::NothingChanged => "nothing changed",
            Ended::SignInNeeded => "sign in needed",
            Ended::KeychainAsked => "keychain asked for permission",
            Ended::SourceNotConnected => "source not connected",
            Ended::Offline => "offline",
            Ended::ServerBusy => "server busy",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastSweep {
    pub started_at: jiff::Timestamp,
    pub ended_at: jiff::Timestamp,
    pub ended: Ended,
    pub sent: u64,
    pub kept_back: u64,
    pub left: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub fingerprint: String,
    pub at: jiff::Timestamp,
}

/// A session the sweep could not send in its current state, with why; tried again once it changes or this client is upgraded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptBack {
    pub fingerprint: String,
    pub reason: String,
    pub at: jiff::Timestamp,
    pub by_version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<SentScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_back: Option<KeptBack>,
    /// Kept for an `other` or kept-back session only, so `capture status` can name it; it never leaves the machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureState {
    pub version: u32,
    #[serde(default)]
    pub last_sweep: Option<LastSweep>,
    /// Keyed `<client>/<session id>`.
    #[serde(default)]
    pub sessions: BTreeMap<String, SessionRecord>,
}

impl Default for CaptureState {
    fn default() -> Self {
        CaptureState {
            version: VERSION,
            last_sweep: None,
            sessions: BTreeMap::new(),
        }
    }
}

pub fn key(client: &str, id: &str) -> String {
    format!("{client}/{id}")
}

pub struct StateFile {
    dir: PathBuf,
}

/// Held while a sweep runs; a second sweep finds it taken and exits.
pub struct SweepLock {
    file: File,
}

/// Unlocked by name rather than by closing: a process forked on another thread holds a copy of the descriptor until it execs, and the lock would outlive the close.
impl Drop for SweepLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl StateFile {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        StateFile { dir: dir.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    pub fn try_lock(&self) -> std::io::Result<Option<SweepLock>> {
        std::fs::create_dir_all(&self.dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join(LOCK))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(SweepLock { file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// A missing file is a machine that never swept.
    pub fn load(&self) -> color_eyre::Result<CaptureState> {
        let path = self.path();
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| color_eyre::eyre::eyre!("{} is unreadable: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CaptureState::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Written whole and renamed into place, so a reader never sees half of it.
    pub fn save(&self, state: &CaptureState, _lock: &SweepLock) -> std::io::Result<()> {
        write_atomically(&self.path(), &serde_json::to_vec_pretty(state)?)
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_survives_a_round_trip_and_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let file = StateFile::in_dir(dir.path());
        assert_eq!(file.load().unwrap(), CaptureState::default());

        let lock = file.try_lock().unwrap().unwrap();
        let mut state = CaptureState::default();
        state.sessions.insert(
            key("claude-code", "s1"),
            SessionRecord {
                scope: Some(SentScope::Work),
                sent: Some(Sent {
                    fingerprint: "00ff".into(),
                    at: jiff::Timestamp::UNIX_EPOCH,
                }),
                ..SessionRecord::default()
            },
        );
        file.save(&state, &lock).unwrap();
        assert_eq!(file.load().unwrap(), state);
    }

    #[test]
    fn the_lock_is_single_flight() {
        let dir = tempfile::tempdir().unwrap();
        let file = StateFile::in_dir(dir.path());
        let held = file.try_lock().unwrap();
        assert!(held.is_some());
        assert!(file.try_lock().unwrap().is_none());
        drop(held);
        assert!(
            file.try_lock().unwrap().is_some(),
            "a released lock is free again"
        );
    }
}
