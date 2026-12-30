//! The launchd user agent that starts `capture sweep` on a timer, macOS only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use color_eyre::eyre::{eyre, Result};

pub const LABEL: &str = "dev.dsaenz.engineer.capture";

/// A constant of the client, not a setting.
pub const INTERVAL_SECONDS: u32 = 600;

pub const LOG_FILE: &str = "capture-agent.log";

/// The variables that move a store or this client's config; launchd hands an agent none of the shell's.
const CARRIED: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "OPENCODE_DB",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
];

/// Where `git` and `errands` resolve when the shell's `PATH` is not known.
const FALLBACK_PATH: &str = "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin";

pub fn refused_off_macos(verb: &str) -> String {
    format!("capture {verb} needs macOS's launchd — run `engineer capture sweep` by hand, or from your own scheduler")
}

/// `launchctl`, behind a seam so a test never touches the real one.
pub trait Launchctl {
    fn bootstrap(&self, plist: &Path) -> Result<()>;
    fn bootout(&self) -> Result<()>;
    fn is_loaded(&self) -> bool;
}

pub struct System;

impl System {
    fn domain() -> Result<String> {
        let out = Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if uid.is_empty() {
            return Err(eyre!("could not read the user id"));
        }
        Ok(format!("gui/{uid}"))
    }
}

impl Launchctl for System {
    fn bootstrap(&self, plist: &Path) -> Result<()> {
        let status = Command::new("launchctl")
            .arg("bootstrap")
            .arg(Self::domain()?)
            .arg(plist)
            .stdin(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(eyre!("launchctl bootstrap failed ({status})"));
        }
        Ok(())
    }

    fn bootout(&self) -> Result<()> {
        Command::new("launchctl")
            .arg("bootout")
            .arg(format!("{}/{LABEL}", Self::domain()?))
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        Ok(())
    }

    fn is_loaded(&self) -> bool {
        Self::domain().is_ok_and(|domain| {
            Command::new("launchctl")
                .arg("print")
                .arg(format!("{domain}/{LABEL}"))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    }
}

pub fn agents_dir() -> Result<PathBuf> {
    let base =
        directories::BaseDirs::new().ok_or_else(|| eyre!("could not resolve home directory"))?;
    Ok(base.home_dir().join("Library").join("LaunchAgents"))
}

pub fn plist_path(agents_dir: &Path) -> PathBuf {
    agents_dir.join(format!("{LABEL}.plist"))
}

/// What the agent runs with: the store and config variables set now, every `ENGINEER_*` override, the environment chosen, and a `PATH`.
pub fn carried_environment(
    vars: impl IntoIterator<Item = (String, String)>,
    environment: &str,
) -> BTreeMap<String, String> {
    let mut carried: BTreeMap<String, String> = vars
        .into_iter()
        .filter(|(name, value)| {
            !value.is_empty()
                && (CARRIED.contains(&name.as_str())
                    || name.starts_with("ENGINEER_")
                    || name == "PATH")
        })
        .collect();
    carried.insert("ENGINEER_ENV".into(), environment.into());
    carried
        .entry("PATH".into())
        .or_insert_with(|| FALLBACK_PATH.into());
    carried
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn plist(program: &Path, log: &Path, environment: &BTreeMap<String, String>) -> String {
    let string = |s: &str| format!("<string>{}</string>", escape(s));
    let env: String = environment
        .iter()
        .map(|(name, value)| format!("\t\t<key>{}</key>\n\t\t{}\n", escape(name), string(value)))
        .collect();
    let log = log.to_string_lossy();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	{label}
	<key>ProgramArguments</key>
	<array>
		{program}
		<string>capture</string>
		<string>sweep</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>StartInterval</key>
	<integer>{INTERVAL_SECONDS}</integer>
	<key>ProcessType</key>
	<string>Background</string>
	<key>StandardOutPath</key>
	{log}
	<key>StandardErrorPath</key>
	{log}
	<key>EnvironmentVariables</key>
	<dict>
{env}	</dict>
</dict>
</plist>
"#,
        label = string(LABEL),
        program = string(&program.to_string_lossy()),
        log = string(&log),
    )
}

/// Replaces any agent already there, so installing twice leaves one, reloaded.
pub fn install(agents_dir: &Path, contents: &str, launchctl: &dyn Launchctl) -> Result<PathBuf> {
    std::fs::create_dir_all(agents_dir)?;
    let path = plist_path(agents_dir);
    if launchctl.is_loaded() {
        launchctl.bootout()?;
    }
    std::fs::write(&path, contents)?;
    launchctl.bootstrap(&path)?;
    Ok(path)
}

/// True when there was an agent to remove.
pub fn uninstall(agents_dir: &Path, launchctl: &dyn Launchctl) -> Result<bool> {
    let path = plist_path(agents_dir);
    let loaded = launchctl.is_loaded();
    if loaded {
        launchctl.bootout()?;
    }
    let existed = path.exists();
    if existed {
        std::fs::remove_file(&path)?;
    }
    Ok(loaded || existed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    /// launchctl as a list of loaded plists.
    #[derive(Default)]
    pub struct Fake {
        pub loaded: RefCell<Vec<PathBuf>>,
    }

    impl Launchctl for Fake {
        fn bootstrap(&self, plist: &Path) -> Result<()> {
            if self.is_loaded() {
                return Err(eyre!("service already loaded"));
            }
            self.loaded.borrow_mut().push(plist.to_path_buf());
            Ok(())
        }
        fn bootout(&self) -> Result<()> {
            self.loaded.borrow_mut().clear();
            Ok(())
        }
        fn is_loaded(&self) -> bool {
            !self.loaded.borrow().is_empty()
        }
    }

    fn agents_in(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .map(|entries| entries.filter_map(|e| e.ok()).count())
            .unwrap_or(0)
    }

    #[test]
    fn installing_twice_leaves_one_timer() {
        let dir = tempfile::tempdir().unwrap();
        let launchctl = Fake::default();
        install(dir.path(), "first", &launchctl).unwrap();
        let path = install(dir.path(), "second", &launchctl).unwrap();

        assert_eq!(agents_in(dir.path()), 1);
        assert_eq!(*launchctl.loaded.borrow(), vec![path.clone()]);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "second");
    }

    #[test]
    fn uninstalling_leaves_none() {
        let dir = tempfile::tempdir().unwrap();
        let launchctl = Fake::default();
        install(dir.path(), "agent", &launchctl).unwrap();

        assert!(uninstall(dir.path(), &launchctl).unwrap());
        assert_eq!(agents_in(dir.path()), 0);
        assert!(!launchctl.is_loaded());
        assert!(
            !uninstall(dir.path(), &launchctl).unwrap(),
            "nothing left to remove"
        );
    }

    #[test]
    fn the_timer_carries_the_environment_that_locates_the_stores() {
        let shell = [
            ("CLAUDE_CONFIG_DIR", "/cfg/claude"),
            ("OPENCODE_DB", "/data/opencode.db"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_STATE_HOME", "/state"),
            ("ENGINEER_API_URL", "http://localhost:4001"),
            ("PATH", "/opt/bin:/usr/bin"),
            ("HOMEBREW_PREFIX", "/opt/homebrew"),
            ("SECRET_TOKEN", "not carried"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let env = carried_environment(shell, "development");

        for name in [
            "CLAUDE_CONFIG_DIR",
            "OPENCODE_DB",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "ENGINEER_API_URL",
        ] {
            assert!(env.contains_key(name), "{name} is carried");
        }
        assert_eq!(env["PATH"], "/opt/bin:/usr/bin");
        assert_eq!(env["ENGINEER_ENV"], "development");
        assert!(!env.contains_key("SECRET_TOKEN") && !env.contains_key("HOMEBREW_PREFIX"));

        let written = plist(
            Path::new("/opt/bin/engineer"),
            Path::new("/state/engineer-cli/capture-agent.log"),
            &env,
        );
        for line in [
            "<string>/opt/bin/engineer</string>",
            "<key>CLAUDE_CONFIG_DIR</key>",
            "<string>/cfg/claude</string>",
            "<key>StartInterval</key>\n\t<integer>600</integer>",
            "<key>RunAtLoad</key>\n\t<true/>",
            "<string>/state/engineer-cli/capture-agent.log</string>",
        ] {
            assert!(written.contains(line), "{line} in\n{written}");
        }
    }

    #[test]
    fn off_macos_the_timer_is_refused_by_name_and_the_sweep_offered() {
        let refusal = refused_off_macos("install");
        assert!(refusal.contains("launchd"), "{refusal}");
        assert!(refusal.contains("engineer capture sweep"), "{refusal}");
    }

    #[test]
    fn with_no_path_set_the_agent_still_finds_git() {
        let env = carried_environment(Vec::new(), "production");
        assert!(env["PATH"].split(':').any(|dir| dir == "/usr/bin"));
    }
}
