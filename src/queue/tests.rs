mod conflicts;
mod delivery;
mod enqueue;
mod locking;
mod priority;
mod publication;
mod recovery;
mod rehearsal;

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Barrier, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::json;

use crate::connectors::{TrackerProvider, load_connector_state};
use crate::github::{
    CreateGitHubIssueRequest, CreateGitHubPullRequestRequest, GitHubApi, GitHubIssue,
    GitHubPullRequest, GitHubRepo, GitHubRepository,
};
use crate::harness_adapters::{FakeAction, FakeEffect, FakeHarnessAdapter};
use crate::task_dependencies::{TaskDependencyState, evaluate_task_dependencies};
use crate::test_support::{commit_all, dead_test_pid, temp_git_repo, temp_utf8_dir};
use crate::workflows::types::{
    HarnessKind, HarnessRole, ImplementationResult, PermissionPosture, RunTestsResult, Step,
    ToolSpec, WorkflowGraph, WorkflowInput,
};

use super::*;

struct FakeGitHubApiForQueue;

impl GitHubApi for FakeGitHubApiForQueue {
    fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
        Ok(Vec::new())
    }

    fn create_issue(
        &self,
        _repo: &GitHubRepo,
        _request: &CreateGitHubIssueRequest,
    ) -> Result<GitHubIssue> {
        bail!("issue creation is not expected in queue tests")
    }

    fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
        Ok(GitHubRepository {
            default_branch: "main".to_owned(),
        })
    }

    fn list_open_pull_requests_for_branch(
        &self,
        _repo: &GitHubRepo,
        _branch: &str,
    ) -> Result<Vec<GitHubPullRequest>> {
        Ok(Vec::new())
    }

    fn create_pull_request(
        &self,
        _repo: &GitHubRepo,
        _request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        Ok(GitHubPullRequest {
            number: 1,
            html_url: "https://github.com/owner/repo/pull/1".to_owned(),
        })
    }

    fn update_pull_request(
        &self,
        _repo: &GitHubRepo,
        number: u64,
        _request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        Ok(GitHubPullRequest {
            number,
            html_url: format!("https://github.com/owner/repo/pull/{number}"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CapturedPullRequestPayload {
    repo: GitHubRepo,
    head: String,
    base: String,
    title: String,
    body: String,
}

struct CapturingGitHubApiForQueue {
    default_branch: String,
    pulls: Mutex<BTreeMap<String, GitHubPullRequest>>,
    payloads: Mutex<Vec<CapturedPullRequestPayload>>,
    next_number: AtomicUsize,
}

impl CapturingGitHubApiForQueue {
    fn with_default_branch(default_branch: &str) -> Self {
        Self {
            default_branch: default_branch.to_owned(),
            pulls: Mutex::new(BTreeMap::new()),
            payloads: Mutex::new(Vec::new()),
            next_number: AtomicUsize::new(1),
        }
    }

    fn payloads(&self) -> Vec<CapturedPullRequestPayload> {
        self.payloads.lock().expect("fake PR payload lock").clone()
    }

    fn capture(&self, repo: &GitHubRepo, request: &CreateGitHubPullRequestRequest) {
        self.payloads
            .lock()
            .expect("fake PR payload lock")
            .push(CapturedPullRequestPayload {
                repo: repo.clone(),
                head: request.head.clone(),
                base: request.base.clone(),
                title: request.title.clone(),
                body: request.body.clone(),
            });
    }
}

impl Default for CapturingGitHubApiForQueue {
    fn default() -> Self {
        Self::with_default_branch("main")
    }
}

impl GitHubApi for CapturingGitHubApiForQueue {
    fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
        Ok(Vec::new())
    }

    fn create_issue(
        &self,
        _repo: &GitHubRepo,
        _request: &CreateGitHubIssueRequest,
    ) -> Result<GitHubIssue> {
        bail!("issue creation is not expected in queue tests")
    }

    fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
        Ok(GitHubRepository {
            default_branch: self.default_branch.clone(),
        })
    }

    fn list_open_pull_requests_for_branch(
        &self,
        _repo: &GitHubRepo,
        branch: &str,
    ) -> Result<Vec<GitHubPullRequest>> {
        Ok(self
            .pulls
            .lock()
            .expect("fake PR lock")
            .get(branch)
            .cloned()
            .into_iter()
            .collect())
    }

    fn create_pull_request(
        &self,
        repo: &GitHubRepo,
        request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        self.capture(repo, request);
        let number = self.next_number.fetch_add(1, Ordering::SeqCst) as u64;
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/{}/pull/{number}", repo.slug()),
        };
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(pr)
    }

    fn update_pull_request(
        &self,
        repo: &GitHubRepo,
        number: u64,
        request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        self.capture(repo, request);
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/{}/pull/{number}", repo.slug()),
        };
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(pr)
    }
}

#[derive(Default)]
struct ReusingGitHubApiForQueue {
    pulls: Mutex<BTreeMap<String, GitHubPullRequest>>,
    creates: AtomicUsize,
    updates: AtomicUsize,
}

impl GitHubApi for ReusingGitHubApiForQueue {
    fn list_open_issues(&self, _repo: &GitHubRepo) -> Result<Vec<GitHubIssue>> {
        Ok(Vec::new())
    }

    fn create_issue(
        &self,
        _repo: &GitHubRepo,
        _request: &CreateGitHubIssueRequest,
    ) -> Result<GitHubIssue> {
        bail!("issue creation is not expected in queue tests")
    }

    fn repository(&self, _repo: &GitHubRepo) -> Result<GitHubRepository> {
        Ok(GitHubRepository {
            default_branch: "main".to_owned(),
        })
    }

    fn list_open_pull_requests_for_branch(
        &self,
        _repo: &GitHubRepo,
        branch: &str,
    ) -> Result<Vec<GitHubPullRequest>> {
        Ok(self
            .pulls
            .lock()
            .expect("fake PR lock")
            .get(branch)
            .cloned()
            .into_iter()
            .collect())
    }

    fn create_pull_request(
        &self,
        _repo: &GitHubRepo,
        request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        let number = self.creates.fetch_add(1, Ordering::SeqCst) as u64 + 1;
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/owner/repo/pull/{number}"),
        };
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(pr)
    }

    fn update_pull_request(
        &self,
        _repo: &GitHubRepo,
        number: u64,
        request: &CreateGitHubPullRequestRequest,
    ) -> Result<GitHubPullRequest> {
        self.updates.fetch_add(1, Ordering::SeqCst);
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/owner/repo/pull/{number}"),
        };
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(pr)
    }
}

async fn check_dead_pid_recovery(chat_first: bool) {
    let (_temp, root) = temp_git_repo();
    let store = QueueStore::new(root.clone());
    write_test_drain_lock(
        &store,
        json!({
            "pid": dead_test_pid(),
            "started_at": format_lock_timestamp(OffsetDateTime::now_utc()),
            "token": "dead-owner"
        }),
    );
    let mut item = QueueItem::new(
        QueueItemKind::GitCommand {
            args: vec!["status".to_owned()],
            queue_commit: false,
            stage_all: false,
        },
        QueueItemSource::User {
            label: "/git".to_owned(),
        },
    );
    item.mark_running();
    let item_id = item.id;
    store.write_item(&item).unwrap();

    if chat_first {
        let _guard = lock_chat_transfer(&root).unwrap();
        assert!(lock_chat_transfer(&root).is_err());
        assert_eq!(
            store.read_item(item_id).unwrap().status,
            QueueItemStatus::Interrupted
        );
    }
    let report = QueueExecutor::new(root, HarnessAdapterMap::new())
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 0);
    assert!(report.busy.is_none());
    assert_eq!(
        report.blocked.as_ref().map(|blocked| blocked.status),
        Some(QueueItemStatus::Interrupted)
    );
    assert_eq!(
        store.read_item(item_id).unwrap().status,
        QueueItemStatus::Interrupted
    );
}

fn selected_path_commit_adapters(subject: &str) -> HarnessAdapterMap {
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": subject,
            "body": null
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    adapters
}

async fn check_delivery_conflict(deleted: bool) {
    let (_temp, root) = temp_git_repo();
    if deleted && !crate::test_support::supports_direct_tree_merge(&root) {
        return;
    }
    let (store, mut metadata) = completed_task_delivery_fixture(&root, "run side\n");
    let plan_step = Step::harness_markdown(
        "plan",
        HarnessKind::FakeCodex,
        "plan",
        Vec::new(),
        StepMode::ReadOnly,
        Duration::from_secs(1),
        PermissionPosture::ReadOnly,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowPlan);
    let implement_step = Step::harness::<ImplementationResult>(
        "implement",
        HarnessKind::FakeCodex,
        "implement",
        vec!["plan".to_owned()],
        StepMode::Mutating,
        Duration::from_secs(1),
        PermissionPosture::WorkspaceWrite,
    )
    .unwrap()
    .with_harness_role(HarnessRole::WorkflowImplement);
    let graph = WorkflowGraph::new(vec![plan_step, implement_step.clone()]).unwrap();
    metadata.prompt = "queue task delivery prompt".to_owned();
    metadata.input = Some(crate::workflows::types::WorkflowInput {
        user_prompt: "queue task delivery prompt".to_owned(),
        target: root.clone(),
        input: None,
        image_attachments: Vec::new(),
    });
    metadata.set_test_graph(graph);
    store
        .write_markdown_artifact("plan", "## Plan\n- preserve target and task edits")
        .unwrap();
    store
        .write_artifact(
            "implement",
            &json!({
                "summary": "implementation complete",
                "validation_summary": "queued tests not run",
                "changed_files": ["README.md"],
                "file_line_stats": null,
                "patch_artifact": "02-implement/patch.patch"
            }),
            &implement_step.output_schema,
        )
        .unwrap();
    let mut persisted = store.read_metadata().unwrap();
    if !deleted {
        let mut repair = crate::artifacts::StepTaskMetadata::pending(&implement_step);
        repair.id = "rework-1".into();
        repair.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
            trigger: crate::artifacts::ReworkTrigger::Checkpoint,
            execution: persisted
                .latest_step_execution("implement")
                .unwrap()
                .sequence,
        });
        let mut result = store.read_artifact("implement").unwrap();
        result["summary"] = json!("repair complete");
        repair.mark_completed(
            store
                .write_artifact(&repair.id, &result, &implement_step.output_schema)
                .unwrap(),
        );
        persisted = store.read_metadata().unwrap();
        persisted.steps.push(repair);
    }
    metadata.step_executions = persisted.step_executions;
    metadata.steps = persisted.steps;
    store.replace_metadata(&metadata).unwrap();
    if deleted {
        fs::remove_file(root.join("README.md")).unwrap();
    } else {
        fs::write(root.join("README.md"), "target side\n").unwrap();
    }
    commit_all(&root, "advance target");
    let id =
        enqueue_task_commit(&root, metadata.id, crate::artifacts::FINAL_PATCH_SELECTOR).unwrap();
    if !deleted {
        // The default template omits the optional implementation context.
        let queue = QueueStore::new(root.clone());
        let mut item = queue.read_item(id).unwrap();
        item.prompt_snapshot
            .as_mut()
            .unwrap()
            .templates
            .get_mut("queue.conflict_resolution")
            .unwrap()
            .template
            .push_str("\n{{implementation_context}}");
        write_json(queue.item_path(id), &item).unwrap();
    }

    let fake = Arc::new(FakeHarnessAdapter::with_actions([
        (
            "queue_conflict_resolution".to_owned(),
            vec![FakeAction::json_with_effects(
                json!({
                    "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
                    "summary": "resolved README"
                }),
                [FakeEffect::write_file_and_stage(
                    "README.md".to_owned(),
                    "resolved\n".to_owned(),
                )],
            )],
        ),
        (
            "queue_commit_message".to_owned(),
            vec![FakeAction::json(json!({
                "subject": "Resolve queued apply",
                "body": null
            }))],
        ),
    ]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake.clone());

    let report = QueueExecutor::new(root.clone(), adapters)
        .drain()
        .await
        .unwrap();

    assert_eq!(report.processed, 2);
    assert!(report.blocked.is_none());
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "resolved\n"
    );
    let repo = GitRepo::require(&root).unwrap();
    assert!(
        repo.is_clean().unwrap(),
        "{}",
        repo.status_porcelain().unwrap()
    );
    let subject = crate::git::run_git_at(&root, ["log", "-1", "--pretty=%s"]).unwrap();
    assert_eq!(subject.trim(), "Resolve queued apply");

    let item = QueueStore::new(root.clone())
        .list_items()
        .unwrap()
        .into_iter()
        .find(|item| {
            matches!(item.kind, QueueItemKind::TaskDelivery { task_id, .. } if task_id == metadata.id)
        })
        .expect("task apply item");
    let rehearsed_patch_path = item
        .task_delivery_rehearsal
        .as_ref()
        .and_then(|rehearsal| rehearsal.rehearsed_patch_path.as_ref())
        .expect("rehearsed patch path");
    let resolved_patch_path = item
        .conflict_resolution
        .as_ref()
        .and_then(|conflict| conflict.resolved_patch_path.as_ref())
        .expect("resolved patch path");
    assert!(rehearsed_patch_path.exists());
    assert!(resolved_patch_path.exists());
    let rehearsed_patch = fs::read_to_string(rehearsed_patch_path).unwrap();
    let resolved_patch = fs::read_to_string(resolved_patch_path).unwrap();
    assert_eq!(rehearsed_patch, resolved_patch);
    assert!(resolved_patch.contains("resolved"));

    let requests = fake.requests();
    let resolver_request = requests
        .iter()
        .find(|request| request.step_id == "queue_conflict_resolution")
        .expect("resolver request");
    assert_ne!(resolver_request.cwd, root);
    assert!(resolver_request.timeout.is_zero());
    assert!(resolver_request.cwd.as_str().contains(".forgra"));
    assert!(resolver_request.cwd.as_str().contains("pool"));
    assert!(resolver_request.prompt.contains("## Objective"));
    assert!(resolver_request.prompt.contains("## Context"));
    assert!(resolver_request.prompt.contains("## Output Contract"));
    assert!(
        resolver_request
            .prompt
            .contains("Original request:\nqueue task delivery prompt")
    );
    assert!(resolver_request.prompt.contains("Approved plan:"));
    if !deleted {
        assert!(resolver_request.prompt.contains("Summary: repair complete"));
        assert!(!resolver_request.prompt.contains("implementation complete"));
    }
    assert!(
        resolver_request
            .prompt
            .contains("preserve target and task edits")
    );
    assert!(resolver_request.prompt.contains("Source context:"));
    assert!(
        resolver_request
            .prompt
            .contains("Conflicted paths:\n- README.md")
    );
    assert!(resolver_request.prompt.contains("Allowed edit paths:"));
    for absent in [
        "Task intent:",
        "Workflow: workflow",
        "Implementation result:",
        "Patch-touched paths:",
        "Conflict diff:",
        "diff --cc README.md",
        "Reconstructed patch",
    ] {
        assert!(
            !resolver_request.prompt.contains(absent),
            "unexpected {absent}\n{}",
            resolver_request.prompt
        );
    }
    assert_eq!(
        resolver_request.prompt.contains("Validation summary:"),
        !deleted
    );
    assert_eq!(resolver_request.prompt.contains("Changed files:"), !deleted);
    let commit_request = requests
        .iter()
        .find(|request| request.step_id == "queue_commit_message")
        .expect("commit request");
    assert!(commit_request.timeout.is_zero());
    assert_ne!(commit_request.cwd, root);
    assert!(commit_request.cwd.as_str().contains(".forgra"));
    assert!(commit_request.cwd.as_str().contains("pool"));
}

#[derive(Debug, Clone, Copy)]
enum DirectGitConflictCase {
    Merge,
}

impl DirectGitConflictCase {
    fn label(self) -> &'static str {
        match self {
            Self::Merge => "merge",
        }
    }
}

fn resolved_response(summary: &str) -> serde_json::Value {
    json!({
        "resolved": true,
                    "remaining_paths": [],
                    "blocker": null,
        "summary": summary
    })
}

fn repo_slug(slug: &str) -> GitHubRepo {
    GitHubRepo::parse(slug).unwrap()
}

fn configure_local_origin(root: &Utf8Path) -> Utf8PathBuf {
    GitRepo::require(root)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let remote = root.join(".forgra").join("origin.git");
    crate::git::run_git_checked_at(root, ["init", "--bare", remote.as_str()]).unwrap();
    crate::git::run_git_checked_at(root, ["remote", "add", "origin", remote.as_str()]).unwrap();
    remote
}

fn write_failing_pre_receive_hook(remote: &Utf8Path, token: &str, secret_url: &str) {
    let hook_path = remote.join("hooks").join("pre-receive");
    fs::write(
        &hook_path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' 'Authorization: Bearer {token}' >&2\nprintf '%s\\n' '{secret_url}' >&2\nexit 1\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(&hook_path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook_path, permissions).unwrap();
    }
}

fn write_default_code_host_config(root: &Utf8Path, repo: &str, base_branch: Option<&str>) {
    fs::create_dir_all(forgra_root(root)).unwrap();
    let mut code_host = json!({
        "enabled": true,
        "provider": "github",
        "repo": repo,
        "pr_mode": "pull_request"
    });
    if let Some(base_branch) = base_branch {
        code_host["base_branch"] = json!(base_branch);
    }
    fs::write(
        forgra_root(root).join("tui.json"),
        serde_json::to_string_pretty(&json!({
            "connectors": {
                "default_code_host": "github-prs",
                "code_hosts": {
                    "github-prs": code_host
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
}

fn write_codex_trust_queue_config(root: &Utf8Path, text: &str) {
    let path = crate::harness_config::config_path(root);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn commit_message_adapters(subject: &str, body: Option<&str>) -> HarnessAdapterMap {
    let fake = Arc::new(FakeHarnessAdapter::with_actions([(
        "queue_commit_message".to_owned(),
        vec![FakeAction::json(json!({
            "subject": subject,
            "body": body
        }))],
    )]));
    let mut adapters = HarnessAdapterMap::new();
    adapters.insert(HarnessKind::Codex, fake);
    adapters
}

fn persist_started_replay_queue_item(
    root: &Utf8Path,
    task_id: Uuid,
    base_head: &str,
    source_patch_path: &Utf8Path,
    generated_subject: Option<&str>,
    running: bool,
) -> (QueueStore, Uuid, Utf8PathBuf) {
    let queue_store = QueueStore::new(root.to_path_buf());
    let mut item = QueueItem::new(
        QueueItemKind::TaskDelivery {
            task_id,
            step: crate::artifacts::FINAL_PATCH_SELECTOR.to_owned(),
            destination: QueueTaskDeliveryDestination::CurrentBranch { push: None },
        },
        QueueItemSource::Task { task_id },
    );
    if let Some(subject) = generated_subject {
        item.generated_commit_message = Some(QueueCommitMessage {
            subject: subject.to_owned(),
            body: None,
        });
    }
    let rehearsed_patch_path = queue_store.rehearsed_patch_path(item.id, 1);
    fs::create_dir_all(rehearsed_patch_path.parent().unwrap()).unwrap();
    fs::copy(source_patch_path, &rehearsed_patch_path).unwrap();
    item.task_delivery_rehearsal = Some(QueueTaskDeliveryRehearsalMetadata {
        base_head: Some(base_head.to_owned()),
        attempt_count: 1,
        pooled_worktree_path: None,
        rehearsed_patch_path: Some(rehearsed_patch_path.clone()),
        failure_reason: None,
        target_head_ref: Some(format!("refs/heads/{}", current_branch(root))),
        target_replay_started: true,
    });
    if running {
        item.mark_running();
    }
    let item_id = item.id;
    queue_store.write_item(&item).unwrap();
    (queue_store, item_id, rehearsed_patch_path)
}

fn persist_dirty_started_replay_queue_item(
    root: &Utf8Path,
    store: &ArtifactStore,
    metadata: &TaskMetadata,
    generated_subject: &str,
    generated_body: Option<&str>,
) -> (QueueStore, Uuid, Utf8PathBuf) {
    let base_head = GitRepo::require(root).unwrap().head_sha().unwrap();
    let patch_path = store
        .patch_path_for_step(metadata, crate::artifacts::FINAL_PATCH_SELECTOR)
        .unwrap();
    let (queue_store, item_id, rehearsed_patch_path) =
        persist_started_replay_queue_item(root, metadata.id, &base_head, &patch_path, None, false);
    let mut item = queue_store.read_item(item_id).unwrap();
    item.generated_commit_message = Some(QueueCommitMessage {
        subject: generated_subject.to_owned(),
        body: generated_body.map(str::to_owned),
    });
    queue_store.write_item(&item).unwrap();
    let apply = GitRepo::apply_patch_clean_at(root, &rehearsed_patch_path).unwrap();
    assert!(apply.success, "{}", apply.stderr);
    (queue_store, item_id, rehearsed_patch_path)
}

async fn run_pr_queue_with_capture(
    root: &Utf8Path,
    task_id: Uuid,
    branch: &str,
    base_branch: Option<&str>,
    subject: &str,
    body: Option<&str>,
    api: Arc<CapturingGitHubApiForQueue>,
) -> QueueDrainReport {
    enqueue_task_pr(
        root,
        task_id,
        crate::artifacts::FINAL_PATCH_SELECTOR,
        Some(branch.to_owned()),
        base_branch.map(str::to_owned),
    )
    .unwrap();
    QueueExecutor::new(root.to_path_buf(), commit_message_adapters(subject, body))
        .with_github_api(api)
        .drain()
        .await
        .unwrap()
}

fn write_test_drain_lock(store: &QueueStore, value: serde_json::Value) {
    store.ensure().unwrap();
    write_json(store.drain_lock_path(), &value).unwrap();
}

fn current_branch(root: &Utf8Path) -> String {
    crate::git::run_git_at(root, ["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap()
        .trim()
        .to_owned()
}

fn commit_readme(root: &Utf8Path, contents: &str, message: &str) -> String {
    fs::write(root.join("README.md"), contents).unwrap();
    commit_all(root, message);
    GitRepo::require(root).unwrap().head_sha().unwrap()
}

fn prepare_side_branch_conflict(
    root: &Utf8Path,
    branch: &str,
    side_contents: &str,
    target_contents: &str,
) -> String {
    let base_branch = current_branch(root);
    crate::git::run_git_checked_at(root, ["checkout", "-b", branch]).unwrap();
    let side_sha = commit_readme(root, side_contents, branch);
    crate::git::run_git_checked_at(root, ["checkout", base_branch.as_str()]).unwrap();
    commit_readme(root, target_contents, "target side");
    side_sha
}

fn prepare_direct_git_conflict(root: &Utf8Path, case: DirectGitConflictCase) -> Vec<String> {
    match case {
        DirectGitConflictCase::Merge => {
            prepare_side_branch_conflict(root, "merge-side", "merge side\n", "target side\n");
            vec!["merge".to_owned(), "merge-side".to_owned()]
        }
    }
}

fn prepare_apply_three_way_conflict_patch(
    root: &Utf8Path,
    side_contents: &str,
    target_contents: &str,
) -> Utf8PathBuf {
    let side_sha = prepare_side_branch_conflict(root, "apply-side", side_contents, target_contents);
    let parent = format!("{side_sha}^");
    let patch = crate::git::run_git_checked_at(
        root,
        [
            "diff",
            "--full-index",
            "--binary",
            parent.as_str(),
            side_sha.as_str(),
            "--",
            "README.md",
        ],
    )
    .unwrap()
    .stdout;
    let patch_path = root.join(".forgra").join("apply-side.patch");
    fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
    fs::write(&patch_path, patch).unwrap();
    patch_path
}

fn configure_remote_with_conflicting_update(root: &Utf8Path) {
    let parent = root.parent().expect("temp repo parent");
    let name = root.file_name().unwrap_or("repo");
    let remote = parent.join(format!("{name}-remote.git"));
    let remote_work = parent.join(format!("{name}-remote-work"));
    let branch = current_branch(root);
    crate::git::run_git_checked_at(root, ["clone", "--bare", ".", remote.as_str()]).unwrap();
    crate::git::run_git_checked_at(root, ["remote", "add", "origin", remote.as_str()]).unwrap();
    crate::git::run_git_checked_at(root, ["fetch", "origin"]).unwrap();
    let upstream = format!("origin/{branch}");
    crate::git::run_git_checked_at(root, ["branch", "--set-upstream-to", upstream.as_str()])
        .unwrap();
    crate::git::run_git_checked_at(root, ["clone", remote.as_str(), remote_work.as_str()]).unwrap();
    crate::git::run_git_checked_at(&remote_work, ["config", "user.email", "test@example.com"])
        .unwrap();
    crate::git::run_git_checked_at(&remote_work, ["config", "user.name", "Test User"]).unwrap();
    commit_readme(&remote_work, "remote side\n", "remote side");
    crate::git::run_git_checked_at(&remote_work, ["push", "origin", branch.as_str()]).unwrap();
}

fn write_queue_tests_config(root: &Utf8Path, tests: Vec<Vec<String>>) {
    fs::create_dir_all(root.join(".forgra")).unwrap();
    fs::write(
        root.join(".forgra").join("config.json"),
        serde_json::to_string_pretty(&json!({
            "queue": {
                "tests": tests
            }
        }))
        .unwrap(),
    )
    .unwrap();
}

fn failed_queue_tests(
    command: Vec<&str>,
    status_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> RunTestsResult {
    RunTestsResult {
        passed: false,
        summary: "1 of 1 queue test command(s) failed".to_owned(),
        commands: vec![TestCommandResult {
            command: command.into_iter().map(str::to_owned).collect(),
            status_code,
            success: false,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }],
    }
}

fn write_queue_test_script(
    root: &Utf8Path,
    name: &str,
    windows_body: String,
    unix_body: String,
) -> Vec<String> {
    let dir = root.join(".forgra").join("test-tests");
    fs::create_dir_all(&dir).unwrap();
    if cfg!(windows) {
        let path = dir.join(format!("{name}.cmd"));
        fs::write(&path, format!("@echo off\r\n{windows_body}\r\n")).unwrap();
        vec!["cmd".to_owned(), "/C".to_owned(), path.to_string()]
    } else {
        let path = dir.join(format!("{name}.sh"));
        fs::write(&path, format!("#!/bin/sh\n{unix_body}\n")).unwrap();
        vec!["sh".to_owned(), path.to_string()]
    }
}

fn assert_target_clean_and_print_cwd_command(root: &Utf8Path, name: &str) -> Vec<String> {
    write_queue_test_script(
        root,
        name,
        format!(
            "git -C \"{root}\" diff --quiet --exit-code\r\n\
             if errorlevel 1 exit /b 1\r\n\
             git -C \"{root}\" diff --cached --quiet --exit-code\r\n\
             if errorlevel 1 exit /b 1\r\n\
             git rev-parse --show-toplevel\r\n\
             exit /b 0"
        ),
        format!(
            "git -C {} diff --quiet --exit-code || exit 1\n\
             git -C {} diff --cached --quiet --exit-code || exit 1\n\
             git rev-parse --show-toplevel\n\
             exit 0",
            sh_quote_path(root),
            sh_quote_path(root)
        ),
    )
}

fn print_working_directory_command(root: &Utf8Path, name: &str) -> Vec<String> {
    write_queue_test_script(
        root,
        name,
        "cd\r\nexit /b 0".to_owned(),
        "pwd\nexit 0".to_owned(),
    )
}

fn remove_nested_target_once_command(
    root: &Utf8Path,
    name: &str,
    marker: &Utf8Path,
    relative_dir: &str,
    relative_file: &str,
) -> Vec<String> {
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let removed_dir = root.join(relative_dir);
    write_queue_test_script(
        root,
        name,
        format!(
            "if not exist \"{marker}\" (\r\n\
               git -C \"{root}\" rm -q -- \"{relative_file}\"\r\n\
               if errorlevel 1 exit /b 1\r\n\
               git -C \"{root}\" commit -m \"remove nested cwd during check\"\r\n\
               if errorlevel 1 exit /b 1\r\n\
               if exist \"{removed_dir}\" rmdir \"{removed_dir}\"\r\n\
               echo run>\"{marker}\"\r\n\
             )\r\n\
             exit /b 0"
        ),
        format!(
            "if [ ! -f {} ]; then\n\
               git -C {} rm -q -- {} || exit 1\n\
               git -C {} commit -m 'remove nested cwd during check' || exit 1\n\
               rmdir {} 2>/dev/null || true\n\
               printf 'run\\n' > {}\n\
             fi\n\
             exit 0",
            sh_quote_path(marker),
            sh_quote_path(root),
            sh_quote_str(relative_file),
            sh_quote_path(root),
            sh_quote_path(&removed_dir),
            sh_quote_path(marker)
        ),
    )
}

fn mutate_rehearsal_file_command(
    root: &Utf8Path,
    name: &str,
    path: &str,
    contents: &str,
) -> Vec<String> {
    let line = contents.trim_end_matches(['\r', '\n']);
    write_queue_test_script(
        root,
        name,
        format!("echo {line}>\"{path}\"\r\nexit /b 0"),
        format!(
            "printf '%s\\n' {} > {}\nexit 0",
            sh_quote_str(line),
            sh_quote_str(path)
        ),
    )
}

fn mutate_target_readme_and_fail_command(
    root: &Utf8Path,
    name: &str,
    contents: &str,
) -> Vec<String> {
    let line = contents.trim_end_matches(['\r', '\n']);
    let target_path = root.join("README.md");
    write_queue_test_script(
        root,
        name,
        format!("echo {line}>\"{target_path}\"\r\nexit /b 1"),
        format!(
            "printf '%s\\n' {} > {}\nexit 1",
            sh_quote_str(line),
            sh_quote_path(&target_path)
        ),
    )
}

fn git_index_lock_path(root: &Utf8Path) -> Utf8PathBuf {
    let path = crate::git::run_git_at(root, ["rev-parse", "--git-path", "index.lock"])
        .unwrap()
        .trim()
        .to_owned();
    let path = Utf8PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn status_and_index_snapshot(root: &Utf8Path) -> (String, String) {
    (
        GitRepo::require(root).unwrap().status_porcelain().unwrap(),
        crate::git::run_git_at(
            root,
            ["ls-files", "--stage", "--others", "--exclude-standard"],
        )
        .unwrap(),
    )
}

fn head_commit_time(root: &Utf8Path) -> OffsetDateTime {
    let timestamp = crate::git::run_git_at(root, ["log", "-1", "--format=%ct", "HEAD"])
        .unwrap()
        .trim()
        .parse::<i64>()
        .unwrap();
    OffsetDateTime::from_unix_timestamp(timestamp).unwrap()
}

fn tamper_new_file_patch_index_line(patch: &str) -> String {
    let mut changed = false;
    let lines = patch
        .lines()
        .map(|line| {
            if !changed && line.starts_with("index 000") {
                changed = true;
                let suffix = line
                    .split_once("..")
                    .map(|(_, suffix)| suffix)
                    .unwrap_or("1111111");
                format!(
                    "index 0000000..1111111{}",
                    suffix
                        .split_once(' ')
                        .map(|(_, mode)| format!(" {mode}"))
                        .unwrap_or_default()
                )
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>();
    assert!(changed, "expected new-file index line in patch");
    let mut tampered = lines.join("\n");
    if patch.ends_with('\n') {
        tampered.push('\n');
    }
    tampered
}

fn sh_quote_path(path: &Utf8Path) -> String {
    sh_quote_str(path.as_str())
}

fn sh_quote_str(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn pool_slot_file_paths(worktree: &Utf8Path) -> (Utf8PathBuf, Utf8PathBuf) {
    let slot_id = worktree.file_name().expect("pool slot id");
    let pool_root = worktree.parent().expect("pool root");
    (
        pool_root.join(format!("{slot_id}.json")),
        pool_root.join(format!("{slot_id}.lease")),
    )
}

fn pool_slot_json(path: &Utf8Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn assert_pool_slot_idle(worktree: &Utf8Path) {
    let (metadata_path, lease_path) = pool_slot_file_paths(worktree);
    let metadata = pool_slot_json(&metadata_path);
    assert!(metadata.get("owner").is_none_or(serde_json::Value::is_null));
    assert!(!lease_path.exists());
}

fn assert_pool_slot_leased_to(worktree: &Utf8Path, task_id: Uuid, step_id: &str) {
    let expected_task_id = task_id.to_string();
    let (metadata_path, lease_path) = pool_slot_file_paths(worktree);
    let metadata = pool_slot_json(&metadata_path);
    assert_eq!(
        metadata
            .get("owner")
            .and_then(|owner| owner.get("task_id"))
            .and_then(serde_json::Value::as_str),
        Some(expected_task_id.as_str())
    );
    assert_eq!(
        metadata
            .get("owner")
            .and_then(|owner| owner.get("step_id"))
            .and_then(serde_json::Value::as_str),
        Some(step_id)
    );
    let lease = pool_slot_json(&lease_path);
    assert_eq!(
        lease.get("task_id").and_then(serde_json::Value::as_str),
        Some(expected_task_id.as_str())
    );
    assert_eq!(
        lease.get("step_id").and_then(serde_json::Value::as_str),
        Some(step_id)
    );
}

fn has_quarantined_file(dir: &Utf8Path, original_name: &str) -> bool {
    let corrupt_dir = dir.join(".corrupt");
    corrupt_dir.exists()
        && fs::read_dir(corrupt_dir).unwrap().any(|entry| {
            entry.unwrap().file_name().to_str().is_some_and(|name| {
                name.starts_with(&format!("{original_name}.")) && name.ends_with(".corrupt")
            })
        })
}

fn fast_text_replacement_patch(root: &Utf8Path, path: &str, contents: &str) -> String {
    let old_contents = fs::read_to_string(root.join(path)).unwrap();
    let old_spec = format!("HEAD:{path}");
    let old_hash = run_git_at(root, ["rev-parse", old_spec.as_str()])
        .unwrap()
        .trim()
        .to_owned();
    let new_hash = git_hash_object(root, contents);
    unified_text_patch(
        path,
        Some((&old_contents, old_hash.as_str())),
        contents,
        &new_hash,
    )
}

fn fast_new_file_patch(root: &Utf8Path, path: &str, contents: &str) -> String {
    let new_hash = git_hash_object(root, contents);
    unified_text_patch(path, None, contents, &new_hash)
}

fn git_hash_object(root: &Utf8Path, contents: &str) -> String {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git hash-object failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn unified_text_patch(
    path: &str,
    old: Option<(&str, &str)>,
    new_contents: &str,
    new_hash: &str,
) -> String {
    let mut patch = String::new();
    patch.push_str(&format!("diff --git a/{path} b/{path}\n"));
    match old {
        Some((old_contents, old_hash)) => {
            patch.push_str(&format!("index {old_hash}..{new_hash} 100644\n"));
            patch.push_str(&format!("--- a/{path}\t\n"));
            patch.push_str(&format!("+++ b/{path}\t\n"));
            append_unified_replace_hunk(&mut patch, old_contents, new_contents);
        }
        None => {
            patch.push_str("new file mode 100644\n");
            patch.push_str(&format!(
                "index {}..{new_hash}\n",
                "0".repeat(new_hash.len())
            ));
            patch.push_str("--- /dev/null\n");
            patch.push_str(&format!("+++ b/{path}\t\n"));
            append_unified_new_file_hunk(&mut patch, new_contents);
        }
    }
    patch
}

fn append_unified_replace_hunk(patch: &mut String, old_contents: &str, new_contents: &str) {
    let old_lines = patch_lines(old_contents);
    let new_lines = patch_lines(new_contents);
    patch.push_str(&format!(
        "@@ -{} +{} @@\n",
        hunk_range(1, old_lines.len()),
        hunk_range(1, new_lines.len())
    ));
    for line in old_lines {
        patch.push('-');
        patch.push_str(&line);
        patch.push('\n');
    }
    for line in new_lines {
        patch.push('+');
        patch.push_str(&line);
        patch.push('\n');
    }
}

fn append_unified_new_file_hunk(patch: &mut String, new_contents: &str) {
    let new_lines = patch_lines(new_contents);
    patch.push_str(&format!("@@ -0,0 +{} @@\n", hunk_range(1, new_lines.len())));
    for line in new_lines {
        patch.push('+');
        patch.push_str(&line);
        patch.push('\n');
    }
}

fn patch_lines(contents: &str) -> Vec<String> {
    contents
        .split_terminator('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

fn hunk_range(start: usize, count: usize) -> String {
    if count == 1 {
        start.to_string()
    } else {
        format!("{start},{count}")
    }
}

fn completed_workflow_apply_fixture(
    root: &Utf8Path,
    readme_contents: &str,
) -> (ArtifactStore, TaskMetadata) {
    let repo = GitRepo::require(root).unwrap();
    let graph = WorkflowGraph::builder()
        .steps([
            Step::harness::<ImplementationResult>(
                "implement",
                HarnessKind::FakeCodex,
                "implement",
                Vec::new(),
                StepMode::Mutating,
                Duration::from_secs(1),
                PermissionPosture::WorkspaceWrite,
            )
            .unwrap(),
            Step::tool::<RunTestsResult>(
                "tests",
                ToolSpec::RunTests { commands: vec![] },
                vec!["implement".to_owned()],
                StepMode::ReadOnly,
            )
            .unwrap(),
            Step::git_tool(
                "git",
                "tests",
                vec![],
                "workflow.plan_implement_review.git",
                vec!["implement".to_owned(), "tests".to_owned()],
                Duration::from_secs(1),
            )
            .unwrap(),
        ])
        .final_step("git")
        .build()
        .unwrap();
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    metadata.set_test_graph(graph.clone());
    metadata.steps = graph
        .steps()
        .iter()
        .map(crate::artifacts::StepTaskMetadata::pending)
        .collect();
    for step in &mut metadata.steps {
        step.status = crate::artifacts::StepStatus::Completed;
        step.attempts = 1;
    }
    let worktree = repo.create_worktree(metadata.id, "implement").unwrap();
    fs::write(worktree.join("README.md"), readme_contents).unwrap();
    let patch = GitRepo::diff_binary(&worktree).unwrap();
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let patch_rel = store.write_patch_artifacts("git", &patch).unwrap();
    metadata.step_mut("implement").unwrap().worktree = Some(worktree);
    metadata.step_mut("git").unwrap().patch = patch_rel;
    store.replace_metadata(&metadata).unwrap();
    (store, metadata)
}

fn completed_task_delivery_fixture(
    root: &Utf8Path,
    readme_contents: &str,
) -> (ArtifactStore, TaskMetadata) {
    completed_task_delivery_path_fixture(root, "README.md", readme_contents)
}

fn completed_task_delivery_path_fixture(
    root: &Utf8Path,
    path: &str,
    contents: &str,
) -> (ArtifactStore, TaskMetadata) {
    GitRepo::require(root)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let patch = if root.join(path).is_file() {
        fast_text_replacement_patch(root, path, contents)
    } else {
        fast_new_file_patch(root, path, contents)
    };
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let patch_rel = store.write_patch_artifacts("implement", &patch).unwrap();
    metadata.steps = vec![crate::artifacts::StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: crate::artifacts::StepStatus::Completed,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: patch_rel,
        pending_question: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    store.replace_metadata(&metadata).unwrap();
    (store, metadata)
}

fn completed_task_delivery_new_file_fixture(
    root: &Utf8Path,
    path: &str,
    contents: &str,
) -> (ArtifactStore, TaskMetadata) {
    GitRepo::require(root)
        .unwrap()
        .ensure_forgra_excluded()
        .unwrap();
    let mut metadata =
        TaskMetadata::new("workflow", root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = TaskStatus::Completed;
    let patch = fast_new_file_patch(root, path, contents);
    let store = ArtifactStore::create(root, &metadata).unwrap();
    let patch_rel = store.write_patch_artifacts("implement", &patch).unwrap();
    metadata.steps = vec![crate::artifacts::StepTaskMetadata {
        id: "implement".to_owned(),
        harness: Some(HarnessKind::FakeCodex),
        mode: StepMode::Mutating,
        status: crate::artifacts::StepStatus::Completed,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: patch_rel,
        pending_question: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: None,
        usage: crate::artifacts::StepUsageMetrics::default(),
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: 0,
        started_at: None,
        completed_at: None,
    }];
    store.replace_metadata(&metadata).unwrap();
    (store, metadata)
}

fn completed_delivery_reconciliation_fixture(
    root: &Utf8Path,
    status: TaskStatus,
) -> (ArtifactStore, TaskMetadata) {
    let (store, mut metadata) = completed_task_delivery_fixture(root, "reconciled\n");
    metadata.status = status;
    metadata.git_commit = None;
    metadata.pull_request = None;
    store.replace_metadata(&metadata).unwrap();
    (store, metadata)
}
