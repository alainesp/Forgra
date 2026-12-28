#[path = "support/claude.rs"]
mod claude;
#[path = "support/muse.rs"]
mod muse;
mod support;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

struct Workspace {
    _temp: TempDir,
    root: PathBuf,
    paths: OsString,
    records: PathBuf,
    edit_before_permission: bool,
}

impl Workspace {
    fn with_profile(harness_id: &'static str, profile_name: &'static str, profile: Value) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let bin = temp.path().join("bin");
        fs::create_dir_all(root.join(".forgra")).unwrap();
        fs::create_dir(&bin).unwrap();
        let paths = support::install(&bin, &[harness_id]);
        let records = temp.path().join("calls.jsonl");
        let mut config = json!({
            "harnesses": {"enabled": [harness_id]},
            "harness_profiles": {},
            "roles": {}
        });
        config["harness_profiles"][profile_name] = profile;
        for role in [
            "ask",
            "plan",
            "implement",
            "review",
            "git",
            "git_conflict_resolution",
        ] {
            config["roles"][role] = json!(profile_name);
        }
        if harness_id == "copilot" {
            for role in [
                "implement_low",
                "implement_medium",
                "implement_high",
                "implement_xhigh",
                "review_low",
                "review_medium",
                "review_high",
                "review_xhigh",
                "classification",
                "replan",
            ] {
                config["roles"][role] = json!(profile_name);
            }
        }
        fs::write(root.join(".forgra/config.json"), config.to_string()).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "core.autocrlf", "false"],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.invalid"],
            &["commit", "--allow-empty", "-qm", "baseline"],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        Self {
            _temp: temp,
            root,
            paths,
            records,
            edit_before_permission: true,
        }
    }

    fn command(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forgra"));
        cmd.current_dir(&self.root)
            .env("PATH", &self.paths)
            .env("LOCALAPPDATA", self._temp.path())
            .env("CLAUDE_CONFIG_DIR", self._temp.path().join("claude-home"))
            .env("COPILOT_HOME", self._temp.path().join("home"))
            .env("FORGRA_FAKE_AGENT_RECORD", &self.records)
            .env("FORGRA_FAKE_AGENT_MODE", "integration")
            .env(
                "FORGRA_FAKE_ACP_PARTIAL",
                if self.edit_before_permission {
                    "1"
                } else {
                    "no-edit"
                },
            )
            .args(args);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        cmd
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Value {
        let out = self.command(args, extra_env).output().unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn run_json(&self, args: &[&str]) -> Value {
        self.run_with_env(args, &[])
    }
}
