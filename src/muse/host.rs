//! Persistent Muse host owned by one interactive chat.
//!
//! One process launch builds exactly one command with one
//! `--disable-sandbox`. The specification (workspace, cwd, project
//! environment, resolved posture) is immutable for the host's life;
//! a relaunch is a new launch with a new epoch. This type owns the
//! child, process tree, routed connection, and the bounded,
//! secret-redacted stderr buffer. It never runs on the UI thread.

use super::run::{Attached, Chat};
use super::transport::RoutedConnection;
use super::{HostKind, serve_command};
use crate::bounded_process::{AsyncProcessTree, ProcessTermination};
#[cfg(not(test))]
use crate::commands::resolve_muse;
use crate::log_redaction::{StderrObjects, redact_secrets};
use crate::muse_trust::Policy;
use crate::project_environment::ProjectCommandEnvironment;
use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::time::timeout;

pub(crate) const STDERR_CAPACITY: usize = 65536;

/// Shared runtime for persistent-host I/O tasks and idle pumps. Per-turn
/// chat workers run on short-lived runtimes, so host tasks must not be
/// spawned on those runtimes or they would stop when the turn ends.
pub(super) fn background_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("forgra-muse-host")
            .enable_all()
            .build()
            .expect("Muse background runtime")
    })
}

/// Immutable launch specification for one host generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostSpec {
    pub root: Utf8PathBuf,
    pub cwd: Utf8PathBuf,
    pub target: Option<Utf8PathBuf>,
    pub policy: Policy,
    pub project_environment: ProjectCommandEnvironment,
}

impl HostSpec {
    pub(crate) fn matches(&self, other: &HostSpec) -> bool {
        self == other
    }
}

impl std::fmt::Debug for PersistentHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentHost")
            .field("epoch", &self.epoch)
            .field("pid", &self.pid)
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

pub(crate) struct PersistentHost {
    pub spec: HostSpec,
    pub epoch: u64,
    pub pid: Option<u32>,
    pub wire: RoutedConnection,
    pub attached: Option<Attached>,
    child: tokio::process::Child,
    tree: AsyncProcessTree,
    stderr_raw: Arc<Mutex<Vec<u8>>>,
    stderr_task: tokio::task::JoinHandle<()>,
    _fixture: Option<tempfile::TempDir>,
}

impl Drop for PersistentHost {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.tree.terminate(&mut self.child, "Muse host");
            let _ = self.child.start_kill();
        }
        self.stderr_task.abort();
    }
}

impl PersistentHost {
    pub(crate) async fn launch(spec: HostSpec, epoch: u64) -> Result<Self> {
        #[cfg(not(test))]
        let (fixture, exe) = (None, resolve_muse()?);
        #[cfg(test)]
        let (fixture_dir, exe) = crate::test_support::muse_fixture()?;
        #[cfg(test)]
        let fixture = Some(fixture_dir);
        let runtime = background_runtime();
        let _entered = runtime.enter();
        let mut cmd = serve_command(&exe, HostKind::Execution(&spec.policy));
        spec.project_environment.apply_to_tokio_command(&mut cmd);
        cmd.env("MUSE_NO_AUTO_UPDATE", "1")
            .env("MUSE_LOGIN", "0")
            .current_dir(&spec.cwd);
        let mut child = cmd.spawn().context("Muse launcher failed")?;
        let pid = child.id();
        let tree = AsyncProcessTree::attach(&child, "Muse host", ProcessTermination::ProcessTree);
        let mut stderr = child.stderr.take().expect("Muse stderr pipe");
        let stderr_raw: Arc<Mutex<Vec<u8>>> = Default::default();
        let retained = stderr_raw.clone();
        let stderr_task = runtime.spawn(async move {
            let mut buf = [0; 4096];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut retained = retained.lock().expect("stderr buffer lock");
                        let room = STDERR_CAPACITY.saturating_sub(retained.len());
                        retained.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
            }
        });
        let wire = RoutedConnection::spawn_on(
            runtime.handle(),
            BufReader::new(child.stdout.take().expect("Muse stdout pipe")),
            child.stdin.take().expect("Muse stdin pipe"),
        );
        Ok(Self {
            spec,
            epoch,
            pid,
            wire,
            attached: None,
            child,
            tree,
            stderr_raw,
            stderr_task,
            _fixture: fixture,
        })
    }

    /// Bounded, secret-redacted lifetime diagnostics.
    pub(crate) fn diagnostics(&self) -> String {
        let retained = self.stderr_raw.lock().expect("stderr buffer lock");
        let mut objects = StderrObjects::default();
        let mut safe = objects.filter(&String::from_utf8_lossy(&retained));
        safe.push_str(objects.finish());
        redact_secrets(&safe)
    }

    pub(crate) fn failed(&self) -> bool {
        // Child exit closes stdout, which the reader task surfaces
        // as a routing failure; checking the wire is sufficient and
        // keeps this callable on shared references.
        self.wire.failed()
    }

    pub(crate) fn session_id(&self) -> Option<&str> {
        self.attached.as_ref().map(|attached| attached.id.as_str())
    }

    /// Teardown: close input, wait with the existing bounded
    /// shutdown timeouts, drain diagnostics, terminate the tree if
    /// the host does not exit. Returns the drained diagnostics.
    pub(crate) async fn shutdown(mut self) -> String {
        self.wire.close_input();
        let exited = matches!(
            timeout(Duration::from_secs(3), self.child.wait()).await,
            Ok(Ok(_))
        );
        if exited {
            let _ = self.tree.root_exited();
        } else {
            let _ = self.tree.terminate(&mut self.child, "Muse host");
            let _ = timeout(Duration::from_secs(1), self.child.wait()).await;
        }
        let _ = timeout(Duration::from_secs(1), &mut self.stderr_task).await;
        self.stderr_task.abort();
        self.diagnostics()
    }

    /// Confirm a preceding process exited before a relaunch spawns
    /// its replacement. `shutdown` already reaps; this covers the
    /// failure path where the child died on its own.
    pub(crate) async fn confirm_exited(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        self.wire.close_input();
        if matches!(
            timeout(Duration::from_secs(3), self.child.wait()).await,
            Ok(Ok(_))
        ) {
            self.tree.root_exited()?;
            return Ok(());
        }
        self.tree.terminate(&mut self.child, "Muse host")?;
        let _ = timeout(Duration::from_secs(1), self.child.wait()).await;
        Ok(())
    }
}

/// Verify chat-side authorization without touching the UI thread.
/// Provider answers use the same check and never bundle a grant.
pub(crate) fn verify_chat(
    chat: &Option<&mut dyn Chat>,
    req: &crate::harness_adapters::HarnessRequest,
    policy: &Policy,
) -> Result<()> {
    if let Some(host) = chat.as_ref() {
        host.verify_permissions()?;
    }
    policy.recheck(req, true)
}
