mod conflicts;
mod delivery;
mod enqueue;
mod locking;
mod non_utf8_patches;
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
    GitHubIssueComment, GitHubPullRequest, GitHubPullRequestAttachmentOutcome,
    GitHubPullRequestWithAttachmentsRequest, GitHubRepo, GitHubRepository,
};
use crate::harness_adapters::{FakeAction, FakeHarnessAdapter};
use crate::test_support::{commit_all, dead_test_pid, temp_git_repo, temp_utf8_dir};
use crate::workflows::types::{HarnessKind, RunTestsResult, Step, ToolSpec, WorkflowGraph};

use super::*;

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

#[derive(Default)]
struct ReusingGitHubApiForQueue {
    pulls: Mutex<BTreeMap<String, GitHubPullRequest>>,
    creates: AtomicUsize,
    updates: AtomicUsize,
    recorded_bodies: Mutex<Vec<String>>,
    closed_issues: Mutex<Vec<(GitHubRepo, u64)>>,
    issue_comments: Mutex<Vec<(GitHubRepo, u64, String)>>,
    close_issue_error: Option<String>,
    create_issue_comment_error: Option<String>,
    live_bodies: Mutex<BTreeMap<u64, String>>,
    attach_requests: Mutex<Vec<GitHubPullRequestWithAttachmentsRequest>>,
    attach_error: Option<String>,
    partial_attachment_failure: bool,
    disconnect_after_create: bool,
}

fn queue_rewritten_attach_body(
    body: &str,
    attachments: &[crate::github::GitHubPullRequestAttachment],
    partial: bool,
) -> String {
    let mut rewritten = body.to_owned();
    for (index, attachment) in attachments.iter().enumerate() {
        if partial && index > 0 {
            continue;
        }
        rewritten = rewritten.replace(
            &format!("](./{})", attachment.filename),
            &format!(
                "](https://github.com/user-attachments/assets/{})",
                attachment.filename
            ),
        );
    }
    rewritten
}

impl GitHubApi for ReusingGitHubApiForQueue {
    fn authenticated_user(&self) -> Result<crate::github::GitHubUser> {
        Ok(crate::github::GitHubUser {
            login: "queue-bot".to_owned(),
        })
    }

    fn get_issue(&self, _repo: &GitHubRepo, _issue_number: u64) -> Result<GitHubIssue> {
        bail!("get_issue is not expected in queue tests")
    }

    fn add_issue_assignees(
        &self,
        _repo: &GitHubRepo,
        _issue_number: u64,
        _assignees: &[String],
    ) -> Result<GitHubIssue> {
        bail!("add_issue_assignees is not expected in queue tests")
    }

    fn add_issue_labels(
        &self,
        _repo: &GitHubRepo,
        _issue_number: u64,
        _labels: &[String],
    ) -> Result<Vec<crate::github::GitHubLabel>> {
        bail!("add_issue_labels is not expected in queue tests")
    }

    fn create_label(&self, _repo: &GitHubRepo, _name: &str, _color_hex: &str) -> Result<()> {
        bail!("create_label is not expected in queue tests")
    }

    fn remove_issue_label(
        &self,
        _repo: &GitHubRepo,
        _issue_number: u64,
        _label: &str,
    ) -> Result<()> {
        bail!("remove_issue_label is not expected in queue tests")
    }

    fn list_repository_labels(
        &self,
        _repo: &GitHubRepo,
    ) -> Result<Vec<crate::github::GitHubLabel>> {
        Ok(Vec::new())
    }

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

    fn update_issue(
        &self,
        _repo: &GitHubRepo,
        _issue_number: u64,
        _request: &crate::github::UpdateGitHubIssueRequest,
    ) -> Result<GitHubIssue> {
        bail!("issue update is not expected in queue tests")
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
        self.recorded_bodies
            .lock()
            .expect("fake PR body lock")
            .push(request.body.clone());
        self.live_bodies
            .lock()
            .expect("fake live body lock")
            .insert(pr.number, request.body.clone());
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
        self.recorded_bodies
            .lock()
            .expect("fake PR body lock")
            .push(request.body.clone());
        self.live_bodies
            .lock()
            .expect("fake live body lock")
            .insert(number, request.body.clone());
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

    fn get_pull_request_body(&self, _repo: &GitHubRepo, number: u64) -> Result<Option<String>> {
        Ok(self
            .live_bodies
            .lock()
            .expect("fake live body lock")
            .get(&number)
            .cloned())
    }

    fn create_pull_request_with_attachments(
        &self,
        _repo: &GitHubRepo,
        request: &GitHubPullRequestWithAttachmentsRequest,
    ) -> Result<GitHubPullRequestAttachmentOutcome> {
        self.attach_requests
            .lock()
            .expect("fake attach lock")
            .push(request.clone());
        if self.disconnect_after_create {
            let number = self.creates.fetch_add(1, Ordering::SeqCst) as u64 + 1;
            let pr = GitHubPullRequest {
                number,
                html_url: format!("https://github.com/owner/repo/pull/{number}"),
            };
            self.live_bodies
                .lock()
                .expect("fake live body lock")
                .insert(
                    number,
                    queue_rewritten_attach_body(&request.body, &request.attachments, false),
                );
            self.pulls
                .lock()
                .expect("fake PR lock")
                .insert(request.head.clone(), pr);
            bail!("simulated disconnect after PR creation");
        }
        if let Some(error) = &self.attach_error {
            bail!("{error}");
        }
        let number = self.creates.fetch_add(1, Ordering::SeqCst) as u64 + 1;
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/owner/repo/pull/{number}"),
        };
        self.live_bodies
            .lock()
            .expect("fake live body lock")
            .insert(
                number,
                queue_rewritten_attach_body(
                    &request.body,
                    &request.attachments,
                    self.partial_attachment_failure,
                ),
            );
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(GitHubPullRequestAttachmentOutcome {
            pr,
            partial_attachment_warning: self.partial_attachment_failure.then(|| {
                "simulated partial attachment failure GITHUB_TOKEN=supersecretattach".to_owned()
            }),
        })
    }

    fn update_pull_request_with_attachments(
        &self,
        _repo: &GitHubRepo,
        number: u64,
        request: &GitHubPullRequestWithAttachmentsRequest,
    ) -> Result<GitHubPullRequestAttachmentOutcome> {
        self.attach_requests
            .lock()
            .expect("fake attach lock")
            .push(request.clone());
        if let Some(error) = &self.attach_error {
            bail!("{error}");
        }
        self.updates.fetch_add(1, Ordering::SeqCst);
        self.live_bodies
            .lock()
            .expect("fake live body lock")
            .insert(
                number,
                queue_rewritten_attach_body(
                    &request.body,
                    &request.attachments,
                    self.partial_attachment_failure,
                ),
            );
        let pr = GitHubPullRequest {
            number,
            html_url: format!("https://github.com/owner/repo/pull/{number}"),
        };
        self.pulls
            .lock()
            .expect("fake PR lock")
            .insert(request.head.clone(), pr.clone());
        Ok(GitHubPullRequestAttachmentOutcome {
            pr,
            partial_attachment_warning: self.partial_attachment_failure.then(|| {
                "simulated partial attachment failure GITHUB_TOKEN=supersecretattach".to_owned()
            }),
        })
    }

    fn close_issue(&self, repo: &GitHubRepo, issue_number: u64) -> Result<GitHubIssue> {
        if let Some(error) = &self.close_issue_error {
            bail!("{error}");
        }
        self.closed_issues
            .lock()
            .expect("fake closed issues lock")
            .push((repo.clone(), issue_number));
        Ok(GitHubIssue {
            id: 1000 + issue_number,
            number: issue_number,
            title: "Closed issue".to_owned(),
            body: None,
            html_url: format!(
                "https://github.com/{}/{}/issues/{}",
                repo.owner, repo.name, issue_number
            ),
            labels: Vec::new(),
            pull_request: None,
            state: Some("closed".to_owned()),
            assignee: None,
            assignees: Vec::new(),
        })
    }

    fn create_issue_comment(
        &self,
        repo: &GitHubRepo,
        issue_number: u64,
        body: &str,
    ) -> Result<GitHubIssueComment> {
        if let Some(error) = &self.create_issue_comment_error {
            bail!("{error}");
        }
        self.issue_comments
            .lock()
            .expect("fake issue comments lock")
            .push((repo.clone(), issue_number, body.to_owned()));
        Ok(GitHubIssueComment {
            id: 5000 + issue_number,
            html_url: format!(
                "https://github.com/{}/{}/issues/{issue_number}#issuecomment-1",
                repo.owner, repo.name
            ),
        })
    }

    fn update_issue_comment(
        &self,
        _repo: &GitHubRepo,
        _comment_id: u64,
        _body: &str,
    ) -> Result<Option<GitHubIssueComment>> {
        bail!("issue comment update is not expected in queue tests")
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

#[derive(Debug, Clone, Copy)]
enum DirectGitConflictCase {
    Merge,
}

impl DirectGitConflictCase {}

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
    let patch_rel = store
        .write_patch_artifacts("implement", patch.as_bytes())
        .unwrap();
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
