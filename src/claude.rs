//! Private stdio worker and permission bridge. Never route ACP through the CLI logger.
use crate::{
    bounded_process::{ProcessOptions, ProcessTermination, run_async_command},
    commands::{background_harness_command, resolve_command},
    workflows::types::HarnessKind,
};
use acp_adapter::{
    ClaudeConfig,
    acp::{ConnectTo, Stdio},
    claude,
};
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

pub(crate) const WORKER: &str = "__forgra-claude-acp";
const HELPER: &str = "__forgra-claude-permission";

pub(crate) async fn private_command() -> Result<bool> {
    let mut args = std::env::args_os().skip(1);
    let Some(flag) = args.next() else {
        return Ok(false);
    };
    if flag == HELPER {
        let address = args.next().context("missing permission bridge address")?;
        ensure!(args.next().is_none(), "unexpected helper arguments");
        claude::permission::serve(
            address.to_str().context("invalid bridge address")?,
            tokio::io::stdin(),
            tokio::io::stdout(),
        )
        .await?;
    } else if flag == WORKER {
        let scope = args.next().context("missing Claude Code execution scope")?;
        ensure!(args.next().is_none(), "unexpected worker arguments");
        let mut config = ClaudeConfig::new(vec![
            std::env::current_exe()?.into_os_string(),
            HELPER.into(),
        ]);
        config.program = std::env::var_os("FORGRA_CLAUDE_PROGRAM")
            .context("missing Claude Code executable")?
            .into();
        config.permission_mode = Some("default".into());
        // Forgra checks auth explicitly in an empty directory. Do not run auth
        // with the agent's tool flags or from an untrusted project.
        config.check_sign_in = false;
        if scope != "write" {
            let tools = match scope.to_str() {
                Some("research") => "Read,Glob,Grep,AskUserQuestion,WebSearch",
                Some("review") => "Read,Glob,Grep,Bash",
                Some("inspect") => "Read,Glob,Grep",
                _ => bail!("unknown Claude Code execution scope"),
            };
            config
                .args
                .extend(["--restricted", "--strict-mcp-config", "--tools", tools].map(Into::into));
        }
        let result = claude::adapter(config).connect_to(Stdio::new()).await;
        // EOF may race a session/load reply while the adapter is still
        // writing initialization to a Windows pipe. Let its driver observe
        // the closed channel and reap the CLI before dropping the runtime.
        let runtime = tokio::runtime::Handle::current().metrics();
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while runtime.num_alive_tasks() != 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        result.map_err(|_| anyhow::anyhow!("Claude Code ACP worker stopped"))?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

async fn probe(
    program: &Path,
    args: &[&str],
    dir: &Path,
    cancel: &CancellationToken,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Result<String> {
    let mut command = background_harness_command(HarnessKind::Claude, program);
    temp_context.apply_tokio(&mut command);
    command.current_dir(dir).args(args);
    let timeout = Duration::from_secs(8);
    let output = run_async_command(
        command,
        "Claude Code capability check",
        ProcessOptions {
            deadline: tokio::time::Instant::now() + timeout,
            timeout,
            termination: ProcessTermination::ProcessTree,
        },
        Some(cancel),
    )
    .await?;
    ensure!(output.status.success(), "Claude Code probe failed");
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn compatible(version: &str, help: &str) -> bool {
    let Some(word) = version.split_whitespace().next() else {
        return false;
    };
    let mut components = word
        .trim_start_matches('v')
        .split('.')
        .map(str::parse::<u32>);
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) = (
        components.next(),
        components.next(),
        components.next(),
        components.next(),
    ) else {
        return false;
    };
    (major, minor, patch) >= (2, 1, 248)
        && [
            "--restricted",
            "--tools",
            "--strict-mcp-config",
            "--permission-mode",
            "--permission-prompt-tool",
        ]
        .iter()
        .all(|flag| {
            help.split_whitespace()
                .any(|v| v.trim_end_matches(',') == *flag)
        })
}

pub(crate) async fn validate(
    program: &Path,
    cancel: &CancellationToken,
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> Result<String> {
    let temp = tempfile::tempdir()?;
    let version = probe(program, &["--version"], temp.path(), cancel, temp_context).await?;
    let help = probe(program, &["--help"], temp.path(), cancel, temp_context).await?;
    ensure!(
        compatible(&version, &help),
        "Claude Code 2.1.248+ with --restricted, --tools, --strict-mcp-config and permission controls is required before submission"
    );
    let login = "Claude Code authentication required. Run `claude auth login`";
    let auth = probe(
        program,
        &["auth", "status", "--json"],
        temp.path(),
        cancel,
        temp_context,
    )
    .await
    .context(login)?;
    ensure!(
        serde_json::from_str::<serde_json::Value>(&auth)
            .ok()
            .is_some_and(|v| v["loggedIn"] == true),
        "{login}"
    );
    Ok(version
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}

pub(crate) fn diagnose(
    temp_context: &crate::repo_temp::ProbeTempContext,
) -> crate::doctor::HarnessCapability {
    let program = resolve_command("claude").ok();
    let mut report = crate::doctor::HarnessCapability {
        name: "claude".into(),
        available: false,
        version: None,
        path: program.as_ref().map(|p| p.display().to_string()),
        auth: "unknown".into(),
        adapter: "Claude Code not found on PATH".into(),
    };
    let Some(path) = program else { return report };
    let temp_context = temp_context.clone();
    let check = std::thread::spawn(move || -> Result<_> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let version = rt.block_on(validate(&path, &CancellationToken::new(), &temp_context))?;
        let ready = rt.block_on(crate::acp::claude::discover(&path, false, &temp_context));
        Ok((version, ready))
    })
    .join()
    .unwrap_or_else(|_| Err(anyhow::anyhow!("Claude Code discovery failed")));
    match check {
        Ok((version, ready)) => {
            report.version = Some(version);
            report.auth = "signed in".into();
            report.available = ready.is_ok();
            report.adapter = if report.available {
                "Embedded ACP v1 confirmed · restricted inspection"
            } else {
                "Embedded ACP v1 handshake failed"
            }
            .into();
        }
        Err(e) => {
            report.adapter = crate::log_redaction::redact_secrets(&e.to_string());
            if report.adapter.contains("authentication required") {
                report.auth = report.adapter.clone();
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_requires_restricted_capabilities() {
        let flags =
            "--restricted --tools --strict-mcp-config --permission-mode --permission-prompt-tool";
        assert!(compatible("2.1.248 (Claude Code)", flags));
        assert!(!compatible("2.1.247", flags));
        assert!(!compatible(
            "2.2.0",
            &flags.replace("--tools", "--allowed-tools")
        ));
        assert!(!compatible("unknown", flags));
    }
}
