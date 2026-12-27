//! A capability for exactly one provider turn. Only the scheduler subscribes.
//! The provider owns the receiver and settles all outstanding receipts on drop.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::Result;
use camino::{Utf8Path, Utf8PathBuf};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    acp::{Delivery, Steer},
    artifacts::TranscriptEvent,
    harness_adapters::{HarnessRequest, HarnessStreamEvent},
    workflows::types::{HarnessImageAttachment, HarnessKind, PngAttachment},
};

pub(crate) type Publisher = watch::Sender<Option<Endpoint>>;
pub(crate) type Subscription = watch::Receiver<Option<Endpoint>>;

/// A terminal event can race the last RPC replies. Bound this wait separately
/// so a missing receipt cannot consume the remaining workflow timeout.
pub(crate) fn receipt_deadline(deadline: Option<tokio::time::Instant>) -> tokio::time::Instant {
    let now = tokio::time::Instant::now();
    let grace = Duration::from_secs(1);
    now + deadline.map_or(grace, |end| {
        end.saturating_duration_since(now)
            .saturating_sub(Duration::from_millis(50))
            .min(grace)
    })
}

#[derive(Debug, Clone)]
pub(crate) struct Invocation {
    publisher: Publisher,
    task: Uuid,
    sequence: u32,
    path: String,
    root: Utf8PathBuf,
    invocation: u32,
    step: String,
}

impl Invocation {
    pub fn new(
        publisher: Publisher,
        task: Uuid,
        execution: &crate::artifacts::StepExecutionRecord,
        invocation: u32,
        root: &Utf8Path,
    ) -> Self {
        Self {
            publisher,
            task,
            sequence: execution.sequence,
            step: execution.step_id.clone(),
            path: format!("{}/transcript.md", execution.execution_dir),
            root: root.to_owned(),
            invocation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub task: Uuid,
    pub sequence: u32,
    pub step: String,
    pub path: String,
    pub harness: HarnessKind,
    invocation: u32,
    request_step: String,
    session: String,
    turn: String,
    pub generation: Uuid,
}

#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    pub target: Target,
    pub paused: bool,
    pub images: bool,
    pub model: Option<String>,
    sender: mpsc::UnboundedSender<Submission>,
}

pub(crate) struct Original {
    pub text: String,
    pub images: Vec<PngAttachment>,
}

pub(crate) struct Receipt {
    pub target: Target,
    pub original: Arc<Original>,
    pub status: watch::Receiver<Delivery>,
}

struct Submission {
    target: Target,
    model: Option<String>,
    id: Uuid,
    original: Arc<Original>,
    status: watch::Sender<Delivery>,
    files: Option<tempfile::TempDir>,
}

impl Endpoint {
    pub fn submit(&self, original: Arc<Original>) -> Option<Receipt> {
        if self.paused || (!self.images && !original.images.is_empty()) {
            return None;
        }
        let (status, receiver) = watch::channel(Delivery::Pending);
        self.sender
            .send(Submission {
                id: Uuid::now_v7(),
                target: self.target.clone(),
                model: self.model.clone(),
                original: original.clone(),
                status,
                files: None,
            })
            .ok()?;
        Some(Receipt {
            target: self.target.clone(),
            original,
            status: receiver,
        })
    }
}

impl Submission {
    fn prepare_local_images(&mut self, root: &Utf8Path) -> Result<Steer> {
        let mut images = Vec::new();
        if !self.original.images.is_empty() {
            let temp = tempfile::Builder::new().prefix("steer-").tempdir_in(root)?;
            for (index, image) in self.original.images.iter().enumerate() {
                let name = format!("image-{index}.png");
                let path =
                    crate::artifacts::utf8_path_buf(temp.path().join(&name), "steering image")?;
                std::fs::write(&path, &image.png_bytes)?;
                images.push(HarnessImageAttachment {
                    path,
                    name,
                    mime_type: "image/png".into(),
                    width: image.width,
                    height: image.height,
                    size_bytes: image.size_bytes,
                });
            }
            self.files = Some(temp);
        }
        Ok(Steer {
            id: self.id,
            prompt: self.original.text.clone(),
            images,
        })
    }

    fn record(&self, output: &mpsc::UnboundedSender<HarnessStreamEvent>, status: Delivery) -> bool {
        let mut body = crate::log_redaction::redact_secrets(&self.original.text);
        let count = self.original.images.len();
        if count > 0 {
            if !body.is_empty() {
                body.push(' ');
            }
            body.push_str(&format!("[{count} image(s)]"));
        }
        let name = match status {
            Delivery::Pending => "Steering",
            Delivery::Accepted => "AcceptedCorrection",
            Delivery::NotSent => "Not sent",
            _ => "Unconfirmed",
        };
        if status != Delivery::Accepted {
            body = format!("{name} - {body}");
        }
        let event =
            TranscriptEvent::tool_output(Some("forgra/steer".into()), Some(name.into()), body)
                .with_item_id(Some(self.id.to_string()));
        output
            .send(HarnessStreamEvent::SemanticTranscript {
                step_id: self.target.step.clone(),
                event,
            })
            .is_ok()
    }
}

pub(crate) struct Turn {
    invocation: Invocation,
    endpoint: Endpoint,
    output: mpsc::UnboundedSender<HarnessStreamEvent>,
    token: CancellationToken,
    incoming: mpsc::UnboundedReceiver<Submission>,
    pending: BTreeMap<Uuid, Submission>,
}

impl Turn {
    pub fn open(
        request: &HarnessRequest,
        session: &str,
        turn: &str,
        model: Option<&str>,
        images: bool,
    ) -> Option<Self> {
        let invocation = request.execution.control.steering.clone()?;
        let output = request.execution.output.event_sender.clone()?;
        let token = request.execution.control.cancellation_token.clone();
        if token.is_cancelled()
            || session.is_empty()
            || turn.is_empty()
            || request
                .harness_role
                .is_some_and(|role| role.read_only_role())
            || request.execution.workspace.explanation
            || invocation.step == "tests"
        {
            return None;
        }
        let (sender, incoming) = mpsc::unbounded_channel();
        let endpoint = Endpoint {
            target: Target {
                task: invocation.task,
                sequence: invocation.sequence,
                step: invocation.step.clone(),
                request_step: request.step_id.clone(),
                path: invocation.path.clone(),
                harness: request.harness.real_kind(),
                invocation: invocation.invocation,
                session: session.into(),
                turn: turn.into(),
                generation: Uuid::new_v4(),
            },
            paused: false,
            images: images && request.harness.real_kind() != HarnessKind::Muse,
            sender,
            model: model
                .map(str::to_owned)
                .or_else(|| request.options.model.clone()),
        };
        invocation.publisher.send_replace(Some(endpoint.clone()));
        Some(Self {
            invocation,
            endpoint,
            token,
            output,
            incoming,
            pending: BTreeMap::new(),
        })
    }

    pub fn matches(&self, session: &str, turn: &str) -> bool {
        self.endpoint.target.session == session && self.endpoint.target.turn == turn
    }

    pub fn update_model(&mut self, model: Option<&str>) {
        if let Some(model) = model
            && self.endpoint.model.as_deref() != Some(model)
        {
            self.endpoint.model = Some(model.to_owned());
            self.publish();
        }
    }

    fn publish(&self) {
        self.invocation.publisher.send_if_modified(|slot| {
            if let Some(active) = slot
                && active.target == self.endpoint.target
            {
                active.clone_from(&self.endpoint);
                return true;
            }
            false
        });
    }

    pub fn pause(&mut self, paused: bool) {
        if self.endpoint.paused != paused {
            self.endpoint.paused = paused;
            self.publish();
        }
    }

    fn valid(&self, request: &Submission) -> bool {
        !self.token.is_cancelled()
            && !self.endpoint.paused
            && request.target == self.endpoint.target
            && self
                .invocation
                .publisher
                .borrow()
                .as_ref()
                .is_some_and(|current| current.target == request.target)
            && (request.original.images.is_empty()
                || self.endpoint.images && request.model == self.endpoint.model)
    }

    fn accept(&mut self, request: Submission) -> Option<Uuid> {
        if request.record(&self.output, Delivery::Pending) && self.valid(&request) {
            let id = request.id;
            self.pending.insert(id, request);
            return Some(id);
        }
        request.record(&self.output, Delivery::NotSent);
        request.status.send_replace(Delivery::NotSent);
        None
    }

    // Codex requires localImage paths. Retain the directory until the
    // corresponding RPC settles, including cancellation and transport errors.
    pub fn try_recv(&mut self) -> Option<Steer> {
        let request = self.incoming.try_recv().ok()?;
        let id = self.accept(request)?;
        match self
            .pending
            .get_mut(&id)?
            .prepare_local_images(&self.invocation.root)
        {
            Ok(input) => Some(input),
            Err(_) => {
                self.finish(id, Delivery::NotSent);
                None
            }
        }
    }

    // ACP sends inline blocks and Muse only needs text. Neither needs a
    // filesystem copy of the original.
    pub async fn receive(turn: &mut Option<Self>) -> Option<(Uuid, Arc<Original>)> {
        let Some(turn) = turn else {
            return std::future::pending().await;
        };
        let request = turn.incoming.recv().await?;
        let original = request.original.clone();
        turn.accept(request).map(|id| (id, original))
    }

    pub fn dispatch(&mut self, id: Uuid) -> bool {
        if let Some(request) = self.pending.get(&id)
            && self.valid(request)
        {
            request.status.send_replace(Delivery::Dispatched);
            return true;
        }
        self.finish(id, Delivery::NotSent);
        false
    }

    pub fn finish(&mut self, id: Uuid, status: Delivery) {
        if let Some(request) = self.pending.remove(&id) {
            // Interactive chat can queue a definitive rejection. Workflows never do.
            let status = if status == Delivery::Queued {
                Delivery::NotSent
            } else {
                status
            };
            request.record(&self.output, status);
            request.status.send_replace(status);
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    // Stop accepting submissions before draining any outstanding replies.
    pub fn close_input(&mut self) {
        self.incoming.close();
        self.invocation.publisher.send_if_modified(|slot| {
            if slot
                .as_ref()
                .is_some_and(|e| e.target == self.endpoint.target)
            {
                *slot = None;
                return true;
            }
            false
        });
        while let Ok(request) = self.incoming.try_recv() {
            request.record(&self.output, Delivery::Pending);
            request.record(&self.output, Delivery::NotSent);
            request.status.send_replace(Delivery::NotSent);
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.close_input();
        while let Some((&id, request)) = self.pending.first_key_value() {
            let status = if *request.status.borrow() == Delivery::Dispatched {
                Delivery::Unconfirmed
            } else {
                Delivery::NotSent
            };
            self.finish(id, status);
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture(
    request: &mut HarnessRequest,
    task: Uuid,
    root: &Utf8Path,
) -> (Subscription, mpsc::UnboundedReceiver<HarnessStreamEvent>) {
    let (publisher, receiver) = watch::channel(None);
    let (output, events) = mpsc::unbounded_channel();
    request.execution.control.steering = Some(Invocation {
        publisher,
        task,
        sequence: 1,
        invocation: 1,
        step: request.step_id.clone(),
        path: format!("01-{}/transcript.md", request.step_id),
        root: root.to_owned(),
    });
    request.execution.output.event_sender = Some(output);
    (receiver, events)
}

#[cfg(test)]
pub(crate) fn test_request(root: &Utf8Path, harness: HarnessKind) -> HarnessRequest {
    use crate::workflows::types::{HarnessRole, PermissionPosture, StepArtifactFormat, StepMode};
    HarnessRequest {
        harness,
        harness_role: Some(HarnessRole::WorkflowAsk),
        step_id: "ask".into(),
        skill: None,
        skill_source: None,
        prompt: "interrupt-me".into(),
        image_attachments: vec![],
        cwd: root.to_owned(),
        output_schema: serde_json::json!({}),
        output_format: StepArtifactFormat::Markdown,
        timeout: std::time::Duration::from_secs(15),
        mode: StepMode::ReadOnly,
        permission: PermissionPosture::ReadOnly,
        options: Default::default(),
        execution: Default::default(),
    }
}

#[cfg(test)]
impl Endpoint {
    pub(crate) fn text(&self, text: &str) -> Receipt {
        self.submit(Arc::new(Original {
            text: text.into(),
            images: vec![],
        }))
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workflow_steering_runner_records_both_receipts_without_changing_the_handoff()
    -> Result<()> {
        use crate::{
            artifacts::{ArtifactStore, decode_transcript_events},
            harness_adapters::{
                FakeAction, FakeHarnessAdapter, HarnessAdapter, HarnessAdapterMap, HarnessResponse,
            },
            task_runner::{TaskControl, TaskOptions, TaskRunner},
            workflows::types::{StepArtifactFormat, StepAutomationMode, WorkflowInput},
        };
        struct ControlledAsk;
        #[async_trait::async_trait]
        impl HarnessAdapter for ControlledAsk {
            async fn execute(&self, request: HarnessRequest) -> Result<HarnessResponse> {
                let mut turn = Turn::open(&request, "session", "turn", None, false);
                assert!(turn.is_some());
                let (id, original) = Turn::receive(&mut turn).await.unwrap();
                assert!(original.text.contains("correction"));
                let mut turn = turn.unwrap();
                assert!(turn.dispatch(id));
                turn.finish(id, Delivery::Accepted);
                FakeHarnessAdapter::with_actions([(
                    "ask".into(),
                    vec![FakeAction::text("Answer".into())],
                )])
                .execute(request)
                .await
            }
        }

        let (_dir, root) = crate::test_support::temp_git_repo();
        let mut adapters = HarnessAdapterMap::new();
        adapters.insert(HarnessKind::Codex, Arc::new(ControlledAsk));
        let runner = TaskRunner::new(crate::workflows::built_in_registry()?, adapters);
        let input = WorkflowInput {
            user_prompt: "Inspect".into(),
            target: root.clone(),
            input: None,
            image_attachments: vec![],
        };
        let options = TaskOptions::default()
            .with_step_automation_overrides([("ask".into(), StepAutomationMode::Automatic)]);
        let task = runner
            .prepare_start_with_options("ask", input, 1, options)?
            .task_id;
        let (publisher, mut active) = watch::channel(None);
        let control = TaskControl {
            tui_owned: true,
            steering: Some(publisher),
            ..Default::default()
        };
        let (result, receipt) = tokio::join!(runner.start_prepared(&root, task, control), async {
            active.changed().await.unwrap();
            let endpoint = active.borrow().clone().unwrap();
            endpoint.text("correction api_key=sk-123456789012345678901234567890")
        });
        result?;
        assert_eq!(*receipt.status.borrow(), Delivery::Accepted);
        let store = ArtifactStore::open(&root, task)?;
        let execution = store.step_execution("ask", 1)?;
        assert_eq!(receipt.target.task, task);
        assert_eq!(
            store.root().join(receipt.target.path),
            execution.transcript_path()
        );
        let transcript = std::fs::read_to_string(execution.transcript_path())?;
        assert!(!transcript.contains("1234567890"));
        let corrections = decode_transcript_events(&transcript)?
            .unwrap()
            .into_iter()
            .filter(|e| e.body().contains("correction"))
            .collect::<Vec<_>>();
        assert_eq!(corrections.len(), 2);
        assert_eq!(corrections[0].item_id(), corrections[1].item_id());
        assert!(corrections[0].body().starts_with("Steering"));
        assert!(corrections[1].body().starts_with("correction"));
        assert!(!std::fs::read_to_string(execution.prompt_path())?.contains("correction api_key"));
        assert_eq!(
            std::fs::read_to_string(execution.output_path(StepArtifactFormat::Markdown))?.trim(),
            "Answer"
        );
        Ok(())
    }

    #[test]
    fn workflow_steering_excludes_auxiliary_requests_and_rechecks_cancellation() {
        use crate::workflows::types::HarnessRole;
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut request = test_request(&root, HarnessKind::Codex);
        let (rx, _events) = fixture(&mut request, Uuid::new_v4(), &root);
        for role in [HarnessRole::Explain, HarnessRole::Classification] {
            request.harness_role = Some(role);
            assert!(Turn::open(&request, "s", "one", None, true).is_none());
            assert!(rx.borrow().is_none());
        }
        request.harness_role = Some(HarnessRole::WorkflowAsk);
        let mut turn = Turn::open(&request, "s", "one", None, true).unwrap();
        let endpoint = rx.borrow().clone().unwrap();
        let first = endpoint.text("before cancel");
        let sent = turn.try_recv().unwrap();
        assert!(turn.dispatch(sent.id));
        let second = endpoint.text("cancel before dispatch");
        let pending = turn.try_recv().unwrap();
        let third = endpoint.text("cancel before read");
        request.execution.control.cancellation_token.cancel();
        assert!(!turn.dispatch(pending.id));
        drop(turn);
        assert_eq!(*first.status.borrow(), Delivery::Unconfirmed);
        assert_eq!(*second.status.borrow(), Delivery::NotSent);
        assert_eq!(*third.status.borrow(), Delivery::NotSent);
        assert!(rx.borrow().is_none());
        assert!(Turn::open(&request, "s", "two", None, true).is_none());
    }

    #[test]
    fn workflow_steering_isolates_tasks_and_expires_invocations_and_attachments() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut request = test_request(&root, HarnessKind::Codex);
        let (rx, mut events) = fixture(&mut request, Uuid::new_v4(), &root);
        let mut active = Turn::open(&request, "same", "one", None, true).unwrap();
        let endpoint = rx.borrow().clone().unwrap();
        let mut other = test_request(&root, HarnessKind::Codex);
        let (_other_rx, _events) = fixture(&mut other, Uuid::new_v4(), &root);
        let mut second = Turn::open(&other, "same", "one", None, true).unwrap();
        let original = Arc::new(Original {
            text: "api_key=sk-123456789012345678901234567890".into(),
            images: vec![PngAttachment {
                name: "../unsafe".into(),
                width: 1,
                height: 1,
                size_bytes: 3,
                png_bytes: vec![1, 2, 3],
            }],
        });
        let receipt = endpoint.submit(original.clone()).unwrap();
        assert!(second.try_recv().is_none());
        let correction = active.try_recv().unwrap();
        let path = &correction.images[0].path;
        assert!(path.starts_with(&root));
        assert_eq!(std::fs::read(path).unwrap(), [1, 2, 3]);
        assert!(active.dispatch(correction.id));
        let stale = endpoint.text("late");
        let _next = Turn::open(&request, "same", "one", None, true).unwrap();
        assert!(active.try_recv().is_none());
        assert_eq!(*stale.status.borrow(), Delivery::NotSent);
        drop(active);
        assert!(!path.exists());
        assert_eq!(*receipt.status.borrow(), Delivery::Unconfirmed);
        assert_eq!(receipt.original.text, original.text);
        assert!(endpoint.submit(original).is_none());
        assert_ne!(endpoint.target, rx.borrow().as_ref().unwrap().target);
        let mut log = vec![];
        while let Ok(HarnessStreamEvent::SemanticTranscript { event, .. }) = events.try_recv() {
            assert!(!event.body().contains("1234567890"));
            log.push(event);
        }
        assert_eq!(log.len(), 4);
        assert!(log[0].body().contains("[1 image(s)]"));
        assert_eq!(log[0].item_id(), log[3].item_id());
        assert_ne!(log[0].item_id(), log[1].item_id());
    }

    #[tokio::test]
    async fn workflow_steering_codex_settles_receipts_after_completion() {
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut request = test_request(&root, HarnessKind::Codex);
        let (mut active, _events) = fixture(&mut request, Uuid::new_v4(), &root);
        let adapters = crate::harness_adapters::HarnessAdapterMap::real();
        let (result, (missing, delayed)) = tokio::join!(adapters.execute(request), async {
            active.changed().await.unwrap();
            let endpoint = active.borrow().clone().unwrap();
            (
                endpoint.text("hold-first"),
                endpoint.text("ack-after-completion"),
            )
        });
        let result = result.unwrap();
        assert_eq!(result.output.unwrap().markdown(), Some("Original handoff"));
        assert_eq!(result.final_prompt.as_deref(), Some("interrupt-me"));
        assert_eq!(*missing.status.borrow(), Delivery::Unconfirmed);
        assert_eq!(*delayed.status.borrow(), Delivery::Accepted);
        assert!(active.borrow().is_none());
    }

    #[tokio::test]
    async fn workflow_steering_codex_reverses_acknowledgments_without_new_turns() {
        let _shim = crate::codex_process_pool::CodexAppServerShim::new_with_mode("ask-chat");
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let mut request = test_request(&root, HarnessKind::Codex);
        let (mut active, _events) = fixture(&mut request, Uuid::new_v4(), &root);
        let adapters = crate::harness_adapters::HarnessAdapterMap::real();
        let (result, (first, last)) = tokio::join!(adapters.execute(request), async {
            active.changed().await.unwrap();
            let endpoint = active.borrow().clone().unwrap();
            (endpoint.text("hold-first"), endpoint.text("second"))
        });
        result.unwrap();
        assert_eq!(*first.status.borrow(), Delivery::NotSent);
        assert_eq!(*last.status.borrow(), Delivery::Accepted);
        assert!(active.borrow().is_none());
        let calls = std::fs::read_to_string(root.join("requests.jsonl")).unwrap();
        let calls = calls
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            calls.iter().filter(|c| c["method"] == "turn/start").count(),
            1
        );
        let steering = calls
            .iter()
            .filter(|c| c["method"] == "turn/steer")
            .collect::<Vec<_>>();
        assert_eq!(steering.len(), 2);
        assert_eq!(steering[0]["params"]["expectedTurnId"], "reply");
        assert_eq!(steering[1]["params"]["input"][0]["text"], "second");
    }
}
