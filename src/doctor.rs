use std::fmt::Write as _;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::artifacts::current_utf8_dir;
use crate::bounded_process::{
    DOCTOR_PROBE_TIMEOUT, ProcessOptions, ProcessTermination, run_blocking_command,
};
use crate::codex_process_pool::CodexProcessPool;
use crate::codex_trust::evaluate_codex_trust;
use crate::commands::resolve_command;
use crate::connectors::collect_jira_host_trust_warnings;
use crate::crash::{CrashSummary, recent_crashes_for_current_dir};
use crate::git::GitRepo;
use crate::harness_config::load_validated_forgra_config;
use crate::workflows::types::HarnessKind;

#[derive(Debug, Clone, Serialize)]
pub struct ToolCheck {
    pub name: String,
    pub path: Option<String>,
    pub available: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HarnessCapability {
    pub name: String,
    pub path: Option<String>,
    pub available: bool,
    pub version: Option<String>,
    pub auth: String,
    pub adapter: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Readiness {
    Ready,
    Unknown,
    Attention,
    Unavailable,
}

impl HarnessCapability {
    pub(crate) fn executable_available(&self) -> bool {
        self.available
            || (matches!(
                self.name.as_str(),
                "antigravity" | "opencode" | "muse" | "claude" | "copilot"
            ) && self.path.is_some())
    }

    pub(crate) fn readiness(&self) -> Readiness {
        if !self.executable_available() {
            Readiness::Unavailable
        } else if self.auth.contains("sign-in")
            || self.auth.contains("codex login")
            || self.auth.contains("authentication required")
            || self.auth.contains("trust")
        {
            Readiness::Attention
        } else if !self.available {
            Readiness::Unknown
        } else if self.name == "muse"
            || self.auth.contains("signed in")
            || self.auth.contains("not required")
            || self.auth.contains("ACP v1 confirmed")
            || self.auth.contains("ACP v1 session ready")
        {
            Readiness::Ready
        } else {
            Readiness::Unknown
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub tools: Vec<ToolCheck>,
    pub harnesses: Vec<HarnessCapability>,
    pub config_trust_warnings: Vec<String>,
    pub recent_crashes: Vec<CrashSummary>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DoctorOptions {
    pub verbose_identity: bool,
}

struct CommandSpec<'a> {
    name: &'a str,
    args: &'a [&'a str],
}

const VERSION_ARGS: &[&str] = &["--version"];
const CARGO_CLIPPY_VERSION_ARGS: &[&str] = &["clippy", "--version"];

const TOOL_SPECS: &[CommandSpec<'_>] = &[
    CommandSpec {
        name: "cargo",
        args: VERSION_ARGS,
    },
    CommandSpec {
        name: "rustc",
        args: VERSION_ARGS,
    },
    CommandSpec {
        name: "rustfmt",
        args: VERSION_ARGS,
    },
    CommandSpec {
        name: "cargo",
        args: CARGO_CLIPPY_VERSION_ARGS,
    },
    GIT_SPEC,
];

const GIT_SPEC: CommandSpec<'static> = CommandSpec {
    name: "git",
    args: VERSION_ARGS,
};

pub(crate) fn git_available() -> bool {
    check_tool(&GIT_SPEC).available
}

pub fn run_doctor() -> DoctorReport {
    run_doctor_with_options(DoctorOptions::default())
}

pub fn run_doctor_with_options(options: DoctorOptions) -> DoctorReport {
    DoctorReport {
        tools: TOOL_SPECS.iter().map(check_tool).collect(),
        harnesses: HarnessKind::REAL_HARNESSES
            .iter()
            .copied()
            .map(|harness| check_harness(harness, options))
            .collect(),
        config_trust_warnings: collect_config_trust_warnings(),
        recent_crashes: recent_crashes_for_current_dir(),
    }
}

pub fn format_report(report: &DoctorReport) -> String {
    let mut out = String::new();
    out.push_str("Tools\n");
    for tool in &report.tools {
        push_command_status(
            &mut out,
            &tool.name,
            tool.available,
            tool.version.as_deref(),
            tool.path.as_deref(),
        );
    }
    out.push_str("\nHarnesses\n");
    for harness in &report.harnesses {
        push_command_status(
            &mut out,
            &harness.name,
            harness.available,
            harness.version.as_deref(),
            harness.path.as_deref(),
        );
        let _ = write!(
            out,
            "           auth: {}\n           adapter: {}\n",
            harness.auth, harness.adapter
        );
    }
    out.push_str("\nConfig Trust\n");
    if report.config_trust_warnings.is_empty() {
        out.push_str("  ok\n");
    } else {
        for warning in &report.config_trust_warnings {
            let _ = writeln!(out, "  warning {warning}");
        }
    }
    out.push_str("\nRecent Crashes\n");
    if report.recent_crashes.is_empty() {
        out.push_str("  none\n");
    } else {
        for crash in &report.recent_crashes {
            let _ = writeln!(
                out,
                "  {} {} pid={} {}",
                crash.timestamp_utc, crash.kind, crash.pid, crash.summary
            );
            let _ = writeln!(out, "           path: {}", crash.path);
        }
    }
    out
}

fn collect_config_trust_warnings() -> Vec<String> {
    let Ok(cwd) = current_utf8_dir() else {
        return Vec::new();
    };
    let Ok(Some(repo)) = GitRepo::discover(&cwd) else {
        return Vec::new();
    };
    let config = load_validated_forgra_config(&repo.root).ok();
    let mut warnings = config
        .as_ref()
        .and_then(|config| {
            evaluate_codex_trust(&repo.root, config)
                .map(|evaluation| evaluation.warnings)
                .ok()
        })
        .unwrap_or_default();
    if let Some(config) = &config {
        warnings.extend(
            crate::opencode_trust::evaluate_opencode_trust(&repo.root, config)
                .map(|evaluation| evaluation.warnings)
                .unwrap_or_default(),
        );
        use crate::harness_adapters::ApprovalPolicy;
        let uses = |kind: HarnessKind| {
            config
                .harness_profiles
                .values()
                .any(|profile| profile.harness.real_kind() == kind)
        };
        let uses_full = |kind: HarnessKind| {
            config.harness_profiles.values().any(|profile| {
                profile.harness.real_kind() == kind
                    && profile.approval_policy == Some(ApprovalPolicy::FullAccess)
            })
        };
        if uses(HarnessKind::Antigravity) {
            if !crate::antigravity_trust::trusted(&repo.root) {
                warnings.push(
                    "Antigravity writable profiles need repository trust; run `forgra trust antigravity grant repository`."
                        .into(),
                );
            }
            if uses_full(HarnessKind::Antigravity)
                && !crate::antigravity_trust::load(&repo.root)
                    .is_ok_and(|g| g.enabled(crate::antigravity_trust::Scope::WorkflowFullAccess))
            {
                warnings.push(
                    "Antigravity Full Access profiles are configured without a grant; run `forgra trust antigravity grant workflow-full-access`."
                        .into(),
                );
            }
        }
        if uses(HarnessKind::Claude) {
            let grants =
                crate::claude_trust::update(&repo.root, crate::claude_trust::Action::Inspect, None)
                    .ok();
            if !grants
                .as_ref()
                .is_some_and(|g| g.enabled(crate::claude_trust::Scope::Repository))
            {
                warnings.push(
                    "Claude Code writable profiles need repository trust; run `forgra trust claude grant repository`."
                        .into(),
                );
            }
            if uses_full(HarnessKind::Claude)
                && !grants
                    .as_ref()
                    .is_some_and(|g| g.enabled(crate::claude_trust::Scope::WorkflowFullAccess))
            {
                warnings.push(
                    "Claude Code Full Access profiles are configured without a grant; run `forgra trust claude grant workflow-full-access`."
                        .into(),
                );
            }
        }
        if uses(HarnessKind::Copilot) {
            if !crate::copilot_trust::trusted(&repo.root) {
                warnings.push(
                    "Copilot writable profiles need repository trust; run `forgra trust copilot grant repository`."
                        .into(),
                );
            }
            if uses_full(HarnessKind::Copilot)
                && !crate::copilot_trust::snapshot(&repo.root)
                    .is_some_and(|g| g.enabled(crate::copilot_trust::Scope::WorkflowFullAccess))
            {
                warnings.push(
                    "Copilot Full Access profiles are configured without a grant; run `forgra trust copilot grant workflow-full-access`."
                        .into(),
                );
            }
        }
        if uses(HarnessKind::Muse) {
            let grants = crate::muse_trust::Grants::for_verified_root(&repo.root).ok();
            if !grants
                .as_ref()
                .is_some_and(|g| g.enabled(crate::muse_trust::Scope::Workspace))
            {
                warnings.push(
                    "Muse writable profiles need workspace trust; run `forgra trust muse grant workspace`."
                        .into(),
                );
            }
            if uses_full(HarnessKind::Muse)
                && !grants
                    .as_ref()
                    .is_some_and(|g| g.enabled(crate::muse_trust::Scope::WorkflowFullAccess))
            {
                warnings.push(
                    "Muse Full Access profiles are configured without a grant; run `forgra trust muse grant workflow-full-access`."
                        .into(),
                );
            }
        }
    }
    warnings.extend(collect_jira_host_trust_warnings(&repo.root));
    warnings
}

fn push_command_status(
    out: &mut String,
    name: &str,
    available: bool,
    version: Option<&str>,
    path: Option<&str>,
) {
    let status = if available {
        "ok"
    } else if path.is_some() {
        "check"
    } else {
        "missing"
    };
    let _ = writeln!(out, "  {status:7} {name:12} {}", version.unwrap_or("-"));
    if let Some(path) = path {
        let _ = writeln!(out, "           path: {path}");
    }
}

fn check_tool(spec: &CommandSpec<'_>) -> ToolCheck {
    let status = command_status(spec.name, spec.args);
    ToolCheck {
        name: spec.name.to_owned(),
        available: status.version.is_some(),
        path: status.path,
        version: status.version,
    }
}

const MUSE_VERSION_MAX_CHARS: usize = 80;

/// Shared Muse capability for CLI Doctor, the TUI Doctor report and onboarding.
///
/// Detection only confirms that the launcher resolved and `muse --version`
/// succeeded with a non-empty version. That confirmation sets `available`
/// and readiness `Ready`; it claims nothing about authentication, trust,
/// MSP compatibility, or whether a turn will succeed.
pub(crate) fn check_muse_harness() -> HarnessCapability {
    check_muse_harness_for_path(crate::commands::resolve_muse().ok(), DOCTOR_PROBE_TIMEOUT)
}

fn check_muse_harness_for_path(
    path: Option<std::path::PathBuf>,
    timeout: Duration,
) -> HarnessCapability {
    let version = path
        .as_deref()
        .and_then(|executable| muse_version_probe(executable, timeout));
    muse_capability(path, version)
}

fn muse_capability(path: Option<std::path::PathBuf>, version: Option<String>) -> HarnessCapability {
    let available = path.is_some()
        && version
            .as_deref()
            .is_some_and(|version| !version.trim().is_empty());
    HarnessCapability {
        name: HarnessKind::Muse.harness_id().into(),
        available,
        version,
        path: path.map(|p| p.display().to_string()),
        auth: "unknown".into(),
        adapter: format!(
            "{}. {}",
            harness_adapter_detail(HarnessKind::Muse).unwrap(),
            crate::muse_trust::SHELL_WARNING
        ),
    }
}

// The upstream launcher prints a `Muse Code ...` version prefix. Preserve it
// verbatim; it belongs to the external product and is intentionally
// independent of Forgra's `Muse` provider label.
fn muse_version_probe(executable: &Path, timeout: Duration) -> Option<String> {
    // A temporary directory keeps the probe out of the repository whether it
    // runs in the CLI or on a background TUI thread.
    let neutral_dir = tempfile::tempdir().ok();
    let mut command = crate::commands::muse_std_command(executable);
    command.arg("--version");
    match &neutral_dir {
        Some(dir) => {
            command.current_dir(dir.path());
        }
        None => {
            command.current_dir(std::env::temp_dir());
        }
    }
    let label = format!("{} --version", executable.display());
    let output = run_blocking_command(
        command,
        label,
        ProcessOptions {
            deadline: Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        },
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    normalize_version_line(&output.stdout).or_else(|| normalize_version_line(&output.stderr))
}

fn normalize_version_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let cleaned: String = line
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let redacted = crate::log_redaction::redact_secrets(cleaned.trim());
    let bounded: String = redacted.chars().take(MUSE_VERSION_MAX_CHARS).collect();
    let bounded = bounded.trim_end().to_owned();
    (!bounded.is_empty()).then_some(bounded)
}

fn check_harness(harness: HarnessKind, options: DoctorOptions) -> HarnessCapability {
    if harness.real_kind() == HarnessKind::Codex {
        return check_codex_harness(options);
    }
    let name = harness.harness_id();
    if harness.real_kind() == HarnessKind::Muse {
        return check_muse_harness();
    }
    if harness.real_kind() == HarnessKind::Claude {
        return crate::claude::diagnose();
    }
    let status = command_status(harness.command_name(), VERSION_ARGS);
    if harness.real_kind() == HarnessKind::Copilot {
        let trusted = current_utf8_dir().is_ok_and(|cwd| crate::copilot_trust::trusted(&cwd));
        let probe = if status.version.is_some() {
            std::thread::spawn(|| -> anyhow::Result<_> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(crate::acp::copilot::discover(false))
            })
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Copilot probe interrupted")))
        } else {
            Err(anyhow::anyhow!("Copilot executable or version unavailable"))
        };
        return HarnessCapability {
            name: name.into(),
            available: probe.is_ok(),
            path: status.path,
            version: status.version,
            auth: match probe {
                Ok(entry) => format!("ACP v1 session ready, {} model choices", entry.models.len()),
                Err(error) => crate::log_redaction::redact_secrets(&format!("{error:#}")),
            },
            adapter: format!(
                "{} · repository trusted {trusted} · writable shell sandbox unconfirmed",
                harness_adapter_detail(harness).unwrap()
            ),
        };
    }
    let acp_available = status.version.is_some()
        && command_status(harness.command_name(), &["acp", "--help"])
            .version
            .is_some();
    let mut auth = match harness.real_kind() {
        HarnessKind::OpenCode => {
            "authentication unknown · run `opencode auth login` externally if needed"
        }
        _ => "managed by the harness CLI; Forgra only checks command availability",
    };
    let adapter = if harness.real_kind() == HarnessKind::OpenCode {
        opencode_diagnostics(acp_available, &mut auth)
    } else {
        harness_adapter_detail(harness)
            .expect("real harnesses have adapter metadata")
            .to_owned()
    };
    HarnessCapability {
        name: name.to_owned(),
        available: acp_available,
        path: status.path,
        version: status.version,
        auth: auth.into(),
        adapter,
    }
}

fn opencode_diagnostics(acp_available: bool, auth: &mut &str) -> String {
    let mut details = format!(
        "OpenCode ACP command {} · ACP v1 required",
        if acp_available {
            "available"
        } else {
            "unavailable"
        }
    );
    if let Ok(cwd) = current_utf8_dir() {
        let root = GitRepo::discover(&cwd)
            .ok()
            .flatten()
            .map(|r| r.root)
            .unwrap_or(cwd);
        if acp_available {
            let path = root.clone();
            let compatible = std::thread::spawn(move || -> anyhow::Result<bool> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(crate::acp::sessions::compatible(&path))
            })
            .join();
            details.push_str(match compatible {
                Ok(Ok(true)) => {
                    *auth = "ACP v1 confirmed";
                    " · ACP v1 confirmed"
                }
                Ok(Ok(false)) => " · incompatible ACP protocol",
                Ok(Err(error))
                    if error
                        .to_string()
                        .starts_with("OpenCode authentication required") =>
                {
                    *auth = "authentication required · run `opencode auth login` externally";
                    " · ACP handshake requires authentication"
                }
                _ => " · ACP handshake unverified",
            });
        }
        let (config, warning) = crate::harness_config::load_forgra_config(&root);
        if let Ok(trust) = crate::opencode_trust::evaluate_opencode_trust(&root, &config) {
            let full = if trust.has_untrusted_full_access() {
                "missing profile authorization"
            } else if crate::opencode_trust::launch_trust_for_repo(&root).full_access {
                "acknowledged"
            } else {
                "not granted"
            };
            details.push_str(&format!(
                " · repository trusted {} · Full Access {full}",
                trust.repository_trusted
            ));
        }
        let (catalog, error) = crate::harness_catalog::load_tui_model_catalog(&root);
        let entry = catalog.harness(HarnessKind::OpenCode);
        details.push_str(&format!(
            " · cached discovery {} models, {} agents, {} effort probes",
            entry.models.len(),
            entry.opencode_agents.len(),
            entry.discovered_effort_models.len()
        ));
        for note in warning.into_iter().chain(error) {
            details.push_str(&format!(
                " · {}",
                crate::log_redaction::redact_secrets(&note)
            ));
        }
    }
    details
}

fn check_codex_harness(options: DoctorOptions) -> HarnessCapability {
    let name = HarnessKind::Codex.harness_id();
    let status = command_status(name, VERSION_ARGS);
    let probe = status
        .path
        .as_ref()
        .map(|_| run_codex_app_server_probe(options).map_err(|error| format!("{error:#}")));
    codex_harness_capability_from_probe(name, status, probe)
}

fn codex_harness_capability_from_probe(
    name: &str,
    status: CommandStatus,
    probe: Option<Result<String, String>>,
) -> HarnessCapability {
    let (available, auth) = match probe {
        Some(Ok(auth)) => (true, format!("app-server account/read: {auth}")),
        Some(Err(error)) => (
            status.path.is_some(),
            if error.to_lowercase().contains("trust") {
                "Check repository trust in Codex before retrying".into()
            } else {
                "codex app-server unavailable, account unknown".into()
            },
        ),
        None => (false, "codex command not found on PATH".to_owned()),
    };
    HarnessCapability {
        name: name.to_owned(),
        available,
        path: status.path,
        version: status.version,
        auth,
        adapter: harness_adapter_detail(HarnessKind::Codex)
            .expect("real harnesses have adapter metadata")
            .to_owned(),
    }
}

fn harness_adapter_detail(harness: HarnessKind) -> Option<&'static str> {
    match harness {
        HarnessKind::Codex => Some(
            "codex app-server --stdio; sandbox read-only/workspace-write/danger-full-access; reasoning effort medium/high/xhigh",
        ),
        HarnessKind::Antigravity => Some(
            "agy acp (ACP v1), --sandbox for read-only roles unless Full Access is selected, sign in with agy acp --login",
        ),
        HarnessKind::Claude => {
            Some("Claude Code (embedded ACP v1), restricted inspection, forgra trust claude")
        }
        HarnessKind::Copilot => Some("copilot --acp --stdio (ACP v1, minimum 1.0.129)"),
        HarnessKind::Muse => {
            Some("muse serve --disable-sandbox (MSP), run CLI Doctor for a live probe")
        }
        HarnessKind::OpenCode => Some(
            "opencode acp (ACP v1), OPENCODE_CONFIG_CONTENT read-only agent for read-only roles, repository trust with forgra trust opencode",
        ),
        HarnessKind::FakeCodex
        | HarnessKind::FakeAntigravity
        | HarnessKind::FakeOpenCode
        | HarnessKind::FakeCopilot
        | HarnessKind::FakeMuse => None,
    }
}

struct CommandStatus {
    path: Option<String>,
    version: Option<String>,
}

fn command_status(name: &str, args: &[&str]) -> CommandStatus {
    let path = resolve_command(name).ok();
    let version = path
        .as_deref()
        .and_then(|executable| command_version(executable, args));
    CommandStatus {
        path: path.map(|path| path.to_string_lossy().into_owned()),
        version,
    }
}

fn command_version(executable: &Path, args: &[&str]) -> Option<String> {
    command_version_with_timeout(executable, args, DOCTOR_PROBE_TIMEOUT)
}

fn command_version_with_timeout(
    executable: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let mut command = Command::new(executable);
    command.args(args);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let label = format!("{} {}", executable.display(), args.join(" "));
    let output = run_blocking_command(
        command,
        label,
        ProcessOptions {
            deadline: Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        },
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(line.to_owned())
}

fn run_codex_app_server_probe(options: DoctorOptions) -> Result<String, anyhow::Error> {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        tokio::task::block_in_place(|| handle.block_on(run_codex_app_server_probe_async(options)))
    } else {
        tokio::runtime::Runtime::new()?.block_on(run_codex_app_server_probe_async(options))
    }
}

async fn run_codex_app_server_probe_async(options: DoctorOptions) -> Result<String, anyhow::Error> {
    let cwd = crate::artifacts::current_utf8_dir()?;
    let mut client = tokio::time::timeout(
        DOCTOR_PROBE_TIMEOUT,
        CodexProcessPool::global().borrow(&cwd),
    )
    .await??;
    client.initialize().await?;
    let account = client
        .read_account(false, std::time::Duration::from_secs(10))
        .await?;
    Ok(codex_account_auth_summary(&account, options))
}

fn codex_account_auth_summary(value: &serde_json::Value, options: DoctorOptions) -> String {
    let account = &value["account"];
    if !account.is_object() {
        return match value["requiresOpenaiAuth"].as_bool() {
            Some(false) => "OpenAI account not required",
            Some(true) if value.get("account").is_some_and(serde_json::Value::is_null) => {
                "sign in with codex login"
            }
            _ => "account unknown",
        }
        .to_owned();
    }
    match account.get("type").and_then(serde_json::Value::as_str) {
        Some("chatgpt") => {
            if !options.verbose_identity {
                return "signed in (ChatGPT)".to_owned();
            }
            let email = account
                .get("email")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown email");
            let plan = account
                .get("planType")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown plan");
            format!("ChatGPT {email} ({plan})")
        }
        Some("apiKey") => {
            if options.verbose_identity {
                "API key".to_owned()
            } else {
                "signed in (API key)".to_owned()
            }
        }
        Some("gcp") => "signed in (GCP)".to_owned(),
        Some("amazonBedrock") => {
            if options.verbose_identity {
                "Amazon Bedrock".to_owned()
            } else {
                "signed in (Amazon Bedrock)".to_owned()
            }
        }
        _ => "account unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use tempfile::tempdir;

    use crate::artifacts::forgra_root;
    use crate::test_support::{ENV_LOCK, temp_git_repo};

    use super::*;

    #[test]
    fn check_tool_reports_resolved_path_for_available_command() {
        let _env = ENV_LOCK.lock().expect("environment lock");
        let spec = CommandSpec {
            name: "cargo",
            args: &["--version"],
        };
        let tool = check_tool(&spec);

        assert!(tool.available);
        assert!(
            tool.version
                .as_deref()
                .is_some_and(|text| text.contains("cargo"))
        );
        assert!(tool.path.is_some());
    }

    #[test]
    fn doctor_harness_details_follow_real_harnesses_without_command_probe() {
        assert_eq!(
            HarnessKind::REAL_HARNESSES
                .iter()
                .map(|harness| {
                    (
                        *harness,
                        harness.harness_id(),
                        harness_adapter_detail(*harness).unwrap(),
                    )
                })
                .collect::<Vec<_>>(),
            vec![
                (
                    HarnessKind::Codex,
                    "codex",
                    "codex app-server --stdio; sandbox read-only/workspace-write/danger-full-access; reasoning effort medium/high/xhigh",
                ),
                (
                    HarnessKind::Antigravity,
                    "antigravity",
                    "agy acp (ACP v1), --sandbox for read-only roles unless Full Access is selected, sign in with agy acp --login",
                ),
                (
                    HarnessKind::OpenCode,
                    "opencode",
                    "opencode acp (ACP v1), OPENCODE_CONFIG_CONTENT read-only agent for read-only roles, repository trust with forgra trust opencode",
                ),
                (
                    HarnessKind::Muse,
                    "muse",
                    "muse serve --disable-sandbox (MSP), run CLI Doctor for a live probe"
                ),
                (
                    HarnessKind::Claude,
                    "claude",
                    "Claude Code (embedded ACP v1), restricted inspection, forgra trust claude"
                ),
                (
                    HarnessKind::Copilot,
                    "copilot",
                    "copilot --acp --stdio (ACP v1, minimum 1.0.129)"
                ),
            ]
        );
    }

    #[test]
    fn opencode_acp_confirmation_controls_readiness() {
        let capability = |auth: &str| HarnessCapability {
            name: "opencode".to_owned(),
            path: Some("opencode".to_owned()),
            available: true,
            version: Some("opencode v2".to_owned()),
            auth: auth.to_owned(),
            adapter: "OpenCode ACP command available · ACP v1 confirmed".to_owned(),
        };

        assert_eq!(capability("ACP v1 confirmed").readiness(), Readiness::Ready);
        assert_eq!(
            capability("authentication required · run `opencode auth login` externally")
                .readiness(),
            Readiness::Attention
        );
        assert_eq!(
            capability("authentication unknown · run `opencode auth login` externally if needed")
                .readiness(),
            Readiness::Unknown
        );
    }

    #[test]
    fn account_requirements_are_independent_of_executable_availability() {
        assert_eq!(
            codex_account_auth_summary(
                &serde_json::json!({"account":{"type":"gcp"}}),
                DoctorOptions::default()
            ),
            "signed in (GCP)"
        );
        for (required, expected) in [
            (serde_json::json!(false), "not required"),
            (serde_json::json!(true), "codex login"),
            (serde_json::Value::Null, "unknown"),
        ] {
            let account = serde_json::json!({"account":null,"requiresOpenaiAuth":required});
            assert!(
                codex_account_auth_summary(&account, DoctorOptions::default()).contains(expected)
            );
        }
    }

    #[test]
    fn codex_harness_version_uses_cli_version_not_app_server_user_agent() {
        let capability = codex_harness_capability_from_probe(
            "codex",
            CommandStatus {
                path: Some("codex".to_owned()),
                version: Some("codex-cli 0.142.4".to_owned()),
            },
            Some(Ok("signed in (ChatGPT)".to_owned())),
        );

        assert!(capability.available);
        assert_eq!(capability.version.as_deref(), Some("codex-cli 0.142.4"));
        assert!(
            !capability
                .version
                .as_deref()
                .unwrap_or_default()
                .contains("forgra")
        );
        assert!(capability.auth.contains("app-server account/read"));
    }

    #[test]
    fn codex_chatgpt_auth_summary_is_redacted_by_default() {
        let account = serde_json::json!({
            "account": {
                "type": "chatgpt",
                "email": "user@example.com",
                "planType": "pro"
            }
        });

        let summary = codex_account_auth_summary(&account, DoctorOptions::default());

        assert_eq!(summary, "signed in (ChatGPT)");
        assert!(!summary.contains("user@example.com"));
        assert!(!summary.contains("pro"));
    }

    #[test]
    fn codex_chatgpt_auth_summary_includes_identity_when_verbose() {
        let account = serde_json::json!({
            "account": {
                "type": "chatgpt",
                "email": "user@example.com",
                "planType": "pro"
            }
        });

        let summary = codex_account_auth_summary(
            &account,
            DoctorOptions {
                verbose_identity: true,
            },
        );

        assert_eq!(summary, "ChatGPT user@example.com (pro)");
    }

    #[test]
    fn codex_unknown_auth_summary_is_redacted_by_default() {
        let account = serde_json::json!({
            "account": {
                "type": "internal-secret-account-type",
                "email": "user@example.com",
                "planType": "secret-plan"
            }
        });

        let summary = codex_account_auth_summary(&account, DoctorOptions::default());

        assert_eq!(summary, "account unknown");
        for malformed in [serde_json::json!({}), serde_json::json!({"type": 4})] {
            assert_eq!(
                codex_account_auth_summary(
                    &serde_json::json!({"account": malformed}),
                    DoctorOptions::default()
                ),
                "account unknown"
            );
        }
        assert!(!summary.contains("internal-secret-account-type"));
        assert!(!summary.contains("user@example.com"));
        assert!(!summary.contains("secret-plan"));
    }

    #[test]
    fn harness_adapter_detail_rejects_fake_harnesses() {
        for harness in [
            HarnessKind::FakeCodex,
            HarnessKind::FakeAntigravity,
            HarnessKind::FakeOpenCode,
        ] {
            assert_eq!(harness_adapter_detail(harness), None);
        }
    }

    #[test]
    fn command_status_reports_missing_command_without_path() {
        let _env = ENV_LOCK.lock().expect("environment lock");
        let status = command_status("definitely-not-a-forgra-harness", &["--version"]);

        assert!(status.version.is_none());
        assert!(status.path.is_none());
    }

    #[test]
    fn muse_launcher_detection_reports_ready_without_verifying_access() {
        let installed = muse_capability(Some("fake-muse".into()), Some("Muse Code 1.0".into()));
        assert_eq!(installed.path.as_deref(), Some("fake-muse"));
        assert!(installed.executable_available() && installed.available);
        assert_eq!(installed.version.as_deref(), Some("Muse Code 1.0"));
        assert_eq!(installed.auth, "unknown");
        assert!(installed.adapter.contains("--disable-sandbox"));
        assert!(installed.adapter.contains(crate::muse_trust::SHELL_WARNING));
        assert_eq!(installed.readiness(), Readiness::Ready);

        let unconfirmed = muse_capability(Some("fake-muse".into()), None);
        assert!(unconfirmed.executable_available() && !unconfirmed.available);
        assert_eq!(unconfirmed.readiness(), Readiness::Unknown);

        assert_eq!(
            muse_capability(None, None).readiness(),
            Readiness::Unavailable
        );
        assert!(!muse_capability(None, None).executable_available());
        // Installed-but-unconfirmed OpenCode counts as executable-available.
        let opencode = HarnessCapability {
            name: "opencode".into(),
            path: Some("fake-opencode".into()),
            available: false,
            version: None,
            auth: "unknown".into(),
            adapter: String::new(),
        };
        assert!(opencode.executable_available() && !opencode.available);
        assert_eq!(opencode.readiness(), Readiness::Unknown);

        // Attention-producing auth still takes precedence over Ready.
        let mut attention = installed.clone();
        attention.auth = "sign-in required".into();
        assert_eq!(attention.readiness(), Readiness::Attention);
    }

    #[test]
    fn muse_doctor_probe_exposes_version_and_reports_ready() {
        let temp = tempdir().unwrap();
        let script = write_muse_script(temp.path(), MuseScriptMode::Success);
        let capability = check_muse_harness_for_path(Some(script.clone()), DOCTOR_PROBE_TIMEOUT);

        assert_eq!(
            capability.path.as_deref(),
            Some(script.display().to_string().as_str())
        );
        assert_eq!(capability.version.as_deref(), Some("Muse Code 9.9.9-test"));
        assert!(capability.available);
        assert_eq!(capability.auth, "unknown");
        assert!(capability.executable_available());
        assert_eq!(capability.readiness(), Readiness::Ready);

        // The upstream launcher's `Muse Code ...` version prefix is preserved
        // verbatim, independent of Forgra's `Muse` provider label.
        let upstream_script = write_muse_script(temp.path(), MuseScriptMode::UpstreamVersion);
        let upstream = check_muse_harness_for_path(Some(upstream_script), DOCTOR_PROBE_TIMEOUT);
        assert_eq!(
            upstream.version.as_deref(),
            Some("Muse Code 1.5.4 (1.5.4-R11531.1)")
        );
    }

    #[test]
    fn muse_doctor_probe_failures_retain_launcher_without_version() {
        let temp = tempdir().unwrap();
        for mode in [MuseScriptMode::Empty, MuseScriptMode::Failure] {
            let script = write_muse_script(temp.path(), mode);
            let capability =
                check_muse_harness_for_path(Some(script.clone()), DOCTOR_PROBE_TIMEOUT);
            assert_eq!(
                capability.path.as_deref(),
                Some(script.display().to_string().as_str())
            );
            assert_eq!(capability.version, None);
            assert!(!capability.available);
            assert!(capability.executable_available());
            assert_eq!(capability.readiness(), Readiness::Unknown);
        }

        let missing = temp.path().join("missing-muse.cmd");
        let capability = check_muse_harness_for_path(Some(missing.clone()), Duration::from_secs(1));
        assert_eq!(
            capability.path.as_deref(),
            Some(missing.display().to_string().as_str())
        );
        assert_eq!(capability.version, None);
        assert!(capability.executable_available());
    }

    #[test]
    fn muse_doctor_probe_timeout_terminates_process_tree() {
        let temp = tempdir().unwrap();
        let script = write_muse_script(temp.path(), MuseScriptMode::Hanging);
        let timeout = Duration::from_secs(2);
        let started = Instant::now();

        let capability = check_muse_harness_for_path(Some(script), timeout);
        assert_eq!(capability.version, None);
        assert!(capability.path.is_some());
        let elapsed = started.elapsed();
        assert!(
            elapsed < timeout + Duration::from_secs(3),
            "probe took {elapsed:?}"
        );
        let lock = fs::File::open(temp.path().join("descendant.lock"))
            .expect("muse-probe descendant did not start");
        lock.try_lock()
            .expect("muse-probe descendant survived the timeout");
        assert_eq!(std::io::read_to_string(lock).unwrap(), "ready");
    }

    #[test]
    fn muse_doctor_probe_uses_noninteractive_env_outside_repository() {
        let temp = tempdir().unwrap();
        let script = write_muse_record_script(temp.path());
        let repo = std::env::current_dir().unwrap();
        let capability = check_muse_harness_for_path(Some(script), DOCTOR_PROBE_TIMEOUT);

        assert_eq!(capability.version.as_deref(), Some("Muse Code 9.9.9-test"));
        let record = fs::read_to_string(temp.path().join("probe-record.txt")).unwrap();
        assert!(record.contains("args:--version"), "{record}");
        assert!(record.contains("no_auto=1"), "{record}");
        assert!(record.contains("login=0"), "{record}");
        let cwd = record
            .lines()
            .find_map(|line| line.strip_prefix("cwd:"))
            .expect("probe did not record its working directory");
        assert_ne!(cwd, repo.display().to_string());
    }

    #[test]
    fn muse_doctor_probe_is_not_started_without_a_launcher() {
        let capability = check_muse_harness_for_path(None, Duration::from_millis(1));
        assert_eq!(capability.path, None);
        assert_eq!(capability.version, None);
        assert!(!capability.executable_available());
        assert_eq!(capability.readiness(), Readiness::Unavailable);
    }

    #[test]
    fn muse_version_line_is_one_safe_bounded_line() {
        assert_eq!(
            normalize_version_line(b"\r\nMuse\tCode\x1b[31m 1.0\r\nsecond line\n").as_deref(),
            Some("Muse Code [31m 1.0")
        );
        assert_eq!(normalize_version_line(b" \r\n\t\n"), None);
        let bounded = normalize_version_line("x".repeat(200).as_bytes()).unwrap();
        assert_eq!(bounded.chars().count(), MUSE_VERSION_MAX_CHARS);
    }

    #[test]
    fn muse_doctor_text_and_json_share_the_probe_capability() {
        let temp = tempdir().unwrap();
        let script = write_muse_script(temp.path(), MuseScriptMode::Success);
        let capability = check_muse_harness_for_path(Some(script), DOCTOR_PROBE_TIMEOUT);
        let report = DoctorReport {
            tools: vec![],
            harnesses: vec![capability],
            config_trust_warnings: vec![],
            recent_crashes: vec![],
        };

        let text = format_report(&report);
        assert!(text.contains("ok      muse"), "{text}");
        assert!(text.contains("muse"), "{text}");
        assert!(text.contains("Muse Code 9.9.9-test"), "{text}");

        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains(r#""name":"muse""#), "{json}");
        assert!(json.contains(r#""available":true"#), "{json}");
        assert!(
            json.contains(r#""version":"Muse Code 9.9.9-test""#),
            "{json}"
        );
    }

    #[test]
    fn muse_installed_with_failed_probe_is_not_missing() {
        let capability = HarnessCapability {
            name: "muse".into(),
            path: Some("bin/muse".into()),
            available: false,
            version: Some("1.5.4".into()),
            auth: "unknown".into(),
            adapter: "Missing MSP sandboxAvailability".into(),
        };
        assert_eq!(capability.readiness(), Readiness::Unknown);
        let text = format_report(&DoctorReport {
            tools: vec![],
            harnesses: vec![capability],
            config_trust_warnings: vec![],
            recent_crashes: vec![],
        });
        assert!(text.contains("check   muse"));
        assert!(text.contains("Missing MSP sandboxAvailability"));
    }

    #[test]
    fn doctor_report_and_text_format_include_tools_and_harnesses() {
        let _env = ENV_LOCK.lock().expect("environment lock");
        let report = run_doctor();
        assert_eq!(report.tools.len(), TOOL_SPECS.len());
        assert_eq!(report.harnesses.len(), HarnessKind::REAL_HARNESSES.len());

        let text = format_report(&DoctorReport {
            tools: vec![ToolCheck {
                name: "tool".to_owned(),
                path: Some("C:/tool".to_owned()),
                available: true,
                version: Some("tool 1.0".to_owned()),
            }],
            harnesses: vec![HarnessCapability {
                name: "codex".to_owned(),
                path: None,
                available: false,
                version: None,
                auth: "auth text".to_owned(),
                adapter: "adapter text".to_owned(),
            }],
            config_trust_warnings: vec!["untrusted repo Codex dangerous config ignored".to_owned()],
            recent_crashes: vec![CrashSummary {
                path: ".forgra/crashes/1-2.md".to_owned(),
                timestamp_utc: "1970-01-01T00:00:00Z".to_owned(),
                unix_ms: 1,
                pid: 2,
                kind: "panic".to_owned(),
                summary: "boom".to_owned(),
            }],
        });

        assert!(text.contains("Tools"));
        assert!(text.contains("ok      "));
        assert!(text.contains("path: C:/tool"));
        assert!(text.contains("Harnesses"));
        assert!(text.contains("missing"));
        assert!(text.contains("auth: auth text"));
        assert!(text.contains("adapter: adapter text"));
        assert!(text.contains("Config Trust"));
        assert!(text.contains("untrusted repo Codex dangerous config ignored"));
        assert!(text.contains("Recent Crashes"));
        assert!(text.contains("panic pid=2 boom"));
        assert!(text.contains(".forgra/crashes/1-2.md"));
    }

    #[test]
    fn doctor_config_trust_warns_for_untrusted_jira_custom_host_until_trusted() {
        let _env = ENV_LOCK.lock().expect("environment lock");
        let (_temp, root) = temp_git_repo();
        fs::create_dir_all(forgra_root(&root)).unwrap();
        fs::write(
            forgra_root(&root).join("tui.json"),
            r#"{
  "connectors": {
    "trackers": {
      "jira-main": {
        "enabled": true,
        "provider": "jira",
        "site_url": "https://jira.example.test",
        "project_key": "FGR"
      }
    }
  }
}"#,
        )
        .unwrap();
        let _cwd = CurrentDirGuard::enter(&root);

        let warnings = collect_config_trust_warnings();
        assert!(warnings.iter().any(|warning| {
            warning.contains("jira-main") && warning.contains("forgra trust jira-host")
        }));

        crate::connectors::trust_jira_host(&root, "https://jira.example.test").unwrap();
        let warnings = collect_config_trust_warnings();
        assert!(!warnings.iter().any(|warning| warning.contains("jira-main")));
    }

    #[test]
    fn command_version_reads_stdout_stderr_and_ignores_failures() {
        let temp = tempdir().unwrap();
        let stdout = write_version_script(temp.path(), "stdout-version", ScriptMode::Stdout);
        let stderr = write_version_script(temp.path(), "stderr-version", ScriptMode::Stderr);
        let empty = write_version_script(temp.path(), "empty-version", ScriptMode::Empty);
        let failure = write_version_script(temp.path(), "failed-version", ScriptMode::Failure);

        assert_eq!(
            command_version(&stdout, &["--version"]).as_deref(),
            Some("stdout-version 1.0")
        );
        assert_eq!(
            command_version(&stderr, &["--version"]).as_deref(),
            Some("stderr-version 1.0")
        );
        assert!(command_version(&empty, &["--version"]).is_none());
        assert!(command_version(&failure, &["--version"]).is_none());
    }

    #[test]
    fn command_version_timeout_returns_promptly() {
        let temp = tempdir().unwrap();
        let hanging = write_version_script(temp.path(), "hanging-version", ScriptMode::Hanging);
        // Starting the fixture binary and locking the file are part of the probe's deadline.
        let timeout = DOCTOR_PROBE_TIMEOUT;
        let started = Instant::now();

        assert!(command_version(&hanging, &[]).is_none());
        let elapsed = started.elapsed();
        assert!(
            (timeout..timeout + Duration::from_secs(2)).contains(&elapsed),
            "probe took {elapsed:?}"
        );
        let lock = fs::File::open(temp.path().join("descendant.lock"))
            .expect("version-probe descendant did not start");
        lock.try_lock()
            .expect("version-probe descendant survived the timeout");
        assert_eq!(std::io::read_to_string(lock).unwrap(), "ready");
    }

    #[cfg(windows)]
    #[test]
    fn command_version_and_help_preserve_console_title_in_isolated_process() {
        let temp = tempdir().unwrap();
        let probe = write_title_probe_script(temp.path(), "title-probe");
        let test_binary = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(test_binary);
        {
            use std::os::windows::process::CommandExt;
            child.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let output = child
            .args(["--exact", "doctor::tests::console_title_probe_descendant"])
            .env("FORGRA_TEST_TITLE_PROBE_SCRIPT", &probe)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn console_title_probe_descendant() {
        use windows_sys::Win32::System::Console::{GetConsoleTitleW, SetConsoleTitleW};

        let Some(script) = std::env::var_os("FORGRA_TEST_TITLE_PROBE_SCRIPT") else {
            return;
        };
        let script = PathBuf::from(script);
        let expected_title = "Forgra Doctor title probe";
        let wide_title = expected_title
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        // SAFETY: the title is NUL-terminated and lives for the duration of the call.
        assert_ne!(unsafe { SetConsoleTitleW(wide_title.as_ptr()) }, 0);
        let console_title = || {
            let mut buffer = [0u16; 256];
            // SAFETY: the buffer holds the supplied count of UTF-16 code units.
            let len = unsafe { GetConsoleTitleW(buffer.as_mut_ptr(), buffer.len() as u32) };
            assert!(len > 0 && (len as usize) < buffer.len());
            String::from_utf16(&buffer[..len as usize]).unwrap()
        };
        assert_eq!(console_title(), expected_title);

        assert_eq!(
            command_version(&script, &["--version"]).as_deref(),
            Some("title-probe 1.0")
        );
        assert_eq!(console_title(), expected_title);

        assert_eq!(
            command_version(&script, &["acp", "--help"]).as_deref(),
            Some("title-probe help")
        );
        assert_eq!(console_title(), expected_title);
    }

    enum ScriptMode {
        Stdout,
        Stderr,
        Empty,
        Failure,
        Hanging,
    }

    enum MuseScriptMode {
        Success,
        UpstreamVersion,
        Empty,
        Failure,
        Hanging,
    }

    #[cfg(windows)]
    fn write_muse_script(dir: &Path, mode: MuseScriptMode) -> PathBuf {
        let path = dir.join("muse.cmd");
        let body = match mode {
            MuseScriptMode::Success => "@echo off\r\necho Muse Code 9.9.9-test\r\n".to_owned(),
            MuseScriptMode::UpstreamVersion => {
                "@echo off\r\necho Muse Code 1.5.4 (1.5.4-R11531.1)\r\n".to_owned()
            }
            MuseScriptMode::Empty => "@echo off\r\nexit /b 0\r\n".to_owned(),
            MuseScriptMode::Failure => "@echo off\r\necho failed 1>&2\r\nexit /b 7\r\n".to_owned(),
            MuseScriptMode::Hanging => {
                let exe = crate::test_support::fixture_exe(dir);
                format!(
                    "@echo off\r\nset \"FORGRA_TEST_VERSION_PROBE_LOCK=%~dp0descendant.lock\"\r\nset \"FORGRA_FIXTURE_CHILD_MODE=version-probe\"\r\n\"{}\"\r\n",
                    exe.display()
                )
            }
        };
        fs::write(&path, body).unwrap();
        path
    }

    #[cfg(windows)]
    fn write_muse_record_script(dir: &Path) -> PathBuf {
        let path = dir.join("muse.cmd");
        let body = concat!(
            "@echo off\r\n",
            "echo args:%*>\"%~dp0probe-record.txt\"\r\n",
            "echo no_auto=%MUSE_NO_AUTO_UPDATE% >>\"%~dp0probe-record.txt\"\r\n",
            "echo login=%MUSE_LOGIN% >>\"%~dp0probe-record.txt\"\r\n",
            "echo cwd:%CD% >>\"%~dp0probe-record.txt\"\r\n",
            "echo Muse Code 9.9.9-test\r\n",
        );
        fs::write(&path, body).unwrap();
        path
    }

    #[cfg(unix)]
    fn write_muse_script(dir: &Path, mode: MuseScriptMode) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("muse");
        let body = match mode {
            MuseScriptMode::Success => {
                "#!/bin/sh\nprintf '%s\\n' 'Muse Code 9.9.9-test'\n".to_owned()
            }
            MuseScriptMode::UpstreamVersion => {
                "#!/bin/sh\nprintf '%s\\n' 'Muse Code 1.5.4 (1.5.4-R11531.1)'\n".to_owned()
            }
            MuseScriptMode::Empty => "#!/bin/sh\nexit 0\n".to_owned(),
            MuseScriptMode::Failure => "#!/bin/sh\necho failed >&2\nexit 7\n".to_owned(),
            MuseScriptMode::Hanging => {
                let exe = crate::test_support::fixture_exe(dir);
                format!(
                    "#!/bin/sh\nexport FORGRA_TEST_VERSION_PROBE_LOCK=\"$(dirname \"$0\")/descendant.lock\"\nexport FORGRA_FIXTURE_CHILD_MODE=version-probe\n'{}'\nexit $?\n",
                    exe.display()
                )
            }
        };
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        path
    }

    #[cfg(unix)]
    fn write_muse_record_script(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("muse");
        let body = concat!(
            "#!/bin/sh\n",
            "{ echo \"args:$*\"; echo \"no_auto=$MUSE_NO_AUTO_UPDATE\"; ",
            "echo \"login=$MUSE_LOGIN\"; echo \"cwd:$PWD\"; } ",
            "> \"$(dirname \"$0\")/probe-record.txt\"\n",
            "printf '%s\\n' 'Muse Code 9.9.9-test'\n",
        );
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        path
    }

    struct CurrentDirGuard {
        previous: PathBuf,
    }

    impl CurrentDirGuard {
        fn enter(path: &camino::Utf8Path) -> Self {
            let previous = std::env::current_dir().unwrap();
            std::env::set_current_dir(path.as_std_path()).unwrap();
            Self { previous }
        }
    }

    impl Drop for CurrentDirGuard {
        fn drop(&mut self) {
            std::env::set_current_dir(&self.previous).unwrap();
        }
    }

    #[cfg(windows)]
    fn write_title_probe_script(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(format!("{name}.cmd"));
        let body = concat!(
            "@echo off\r\n",
            "title %COMSPEC%\r\n",
            "if \"%~1\"==\"--version\" echo title-probe 1.0\r\n",
            "if \"%~1\"==\"acp\" echo title-probe help\r\n",
        );
        fs::write(&path, body).unwrap();
        path
    }

    #[cfg(windows)]
    fn write_version_script(dir: &Path, name: &str, mode: ScriptMode) -> PathBuf {
        let path = dir.join(format!("{name}.cmd"));
        let body = match mode {
            ScriptMode::Stdout => format!("@echo off\r\necho {name} 1.0\r\n"),
            ScriptMode::Stderr => format!("@echo off\r\necho {name} 1.0 1>&2\r\n"),
            ScriptMode::Empty => "@echo off\r\nexit /b 0\r\n".to_owned(),
            ScriptMode::Failure => "@echo off\r\necho failed 1>&2\r\nexit /b 7\r\n".to_owned(),
            ScriptMode::Hanging => {
                let exe = crate::test_support::fixture_exe(dir);
                format!(
                    "@echo off\r\nset \"FORGRA_TEST_VERSION_PROBE_LOCK=%~dp0descendant.lock\"\r\nset \"FORGRA_FIXTURE_CHILD_MODE=version-probe\"\r\n\"{}\"\r\n",
                    exe.display()
                )
            }
        };
        fs::write(&path, body).unwrap();
        path
    }

    #[cfg(unix)]
    fn write_version_script(dir: &Path, name: &str, mode: ScriptMode) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        let body = match mode {
            ScriptMode::Stdout => format!("#!/bin/sh\nprintf '%s\\n' '{name} 1.0'\n"),
            ScriptMode::Stderr => format!("#!/bin/sh\nprintf '%s\\n' '{name} 1.0' >&2\n"),
            ScriptMode::Empty => "#!/bin/sh\nexit 0\n".to_owned(),
            ScriptMode::Failure => "#!/bin/sh\necho failed >&2\nexit 7\n".to_owned(),
            ScriptMode::Hanging => {
                let exe = crate::test_support::fixture_exe(dir);
                format!(
                    "#!/bin/sh\nexport FORGRA_TEST_VERSION_PROBE_LOCK=\"$(dirname \"$0\")/descendant.lock\"\nexport FORGRA_FIXTURE_CHILD_MODE=version-probe\n'{}'\nexit $?\n",
                    exe.display()
                )
            }
        };
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        path
    }
}
