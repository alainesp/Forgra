use super::*;
use crate::artifacts::StepStatus;
use crate::diagnostic::{Origin, evidence, owner};
use crate::prompt_catalog::{PromptCatalog, PromptValues};

impl TuiApp {
    pub(super) fn is_active_diagnostic(&self, task_key: TaskKey) -> bool {
        self.active_tasks
            .get(&task_key)
            .is_some_and(|a| a.diagnostic)
    }

    pub(super) fn queue_fix(&self) -> Option<Origin> {
        let item = self.queue_items.get(self.selected_queue_item)?;
        let run = self.recent_task(owner(item)?)?;
        Origin::delivery(&run.metadata, std::slice::from_ref(item))
    }

    pub(super) fn popup_fix(&self) -> Option<Origin> {
        let dialog = self.pending_step_failure_dialog()?;
        let m = &self.recent_task(dialog.task_id)?.metadata;
        Origin::workflow(m).filter(|_| {
            m.steps.iter().any(|s| {
                s.id == dialog.step_id
                    && matches!(s.status, StepStatus::Failed | StepStatus::Blocked)
            })
        })
    }

    pub(super) fn launch_fix(
        &mut self,
        origin: Option<Origin>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !self.ensure_workspace_owner("diagnose failures") {
            return false;
        }
        let Some(origin) = origin else {
            self.error_message = Some("Select a current failure or refresh tasks and queue".into());
            return false;
        };
        let selection = self.selected_task_card;
        let result = self.prepare_fix(origin, tx);
        self.selected_task_card = selection;
        match result {
            Ok((id, pending)) => {
                let status = if pending { "Already pending" } else { "Queued" };
                self.status_message = Some(format!("{status} Fix investigation {id}"));
                true
            }
            Err(e) => {
                self.error_message = Some(format!(
                    "Cannot diagnose {}. Refresh tasks and queue. {e:#}",
                    origin.source
                ));
                false
            }
        }
    }

    fn prepare_fix(
        &mut self,
        origin: Origin,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<(Uuid, bool)> {
        let target = self
            .recent_task(origin.source)
            .ok_or_else(|| anyhow!("Source task unavailable"))?
            .metadata
            .target
            .clone();
        if let Some(id) = self
            .active_tasks
            .values()
            .filter(|active| active.diagnostic)
            .filter_map(|active| active.task_id)
            .find(|id| {
                self.recent_task(*id)
                    .is_some_and(|run| crate::diagnostic::origin(&run.metadata) == Some(origin))
            })
        {
            return Ok((id, true));
        }
        let (m, item) = origin.validate(&self.state_dir, &target)?;
        if let Some(id) = origin.pending(&self.state_dir)? {
            return Ok((id, true));
        }
        let options = TaskOptions::for_diagnostic(origin);
        let snapshot = evidence(&self.state_dir, &m, item.as_ref());
        let mut input = WorkflowInput {
            user_prompt: format!("Fix failure in {:.8}", m.id.to_string()),
            target,
            input: None,
            image_attachments: Vec::new(),
        };
        let prepared = (|| {
            let body = PromptCatalog::load_from_owner(&self.state_dir)?.render(
                "tui.task.why",
                None,
                &PromptValues::new().with("source_prompt", &snapshot),
            )?;
            input.user_prompt.push_str(&format!("\n\n{body}"));
            TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
                .prepare_start_with_storage_base(
                    "ask",
                    input.clone(),
                    1,
                    options.clone(),
                    Some(&self.state_dir),
                )
        })();
        let outcome = match prepared {
            Ok(outcome) => outcome,
            Err(error) => crate::task_runner::fix::local_attempt(
                &self.state_dir,
                input.clone(),
                &options,
                &error,
            )?,
        };
        let id = outcome.task_id;
        crate::artifacts::write_atomic_text(
            outcome.task_dir.join("fix-source.json"),
            &serde_json::to_string(&(origin, m.updated_at))?,
        )?;
        if outcome.status == TaskStatus::Blocked {
            crate::task_runner::fix::preparation_report(&self.state_dir, id, &m, &snapshot)?;
            self.pending_finishes.push(super::app::PendingFinish {
                task_id: id,
                status: Some(TaskStatus::Blocked),
                suppress_step_failure_dialog: true,
            });
            if self.runtime_tx.is_some() {
                self.request_workflow_refresh(true);
            } else {
                self.refresh_tasks();
                self.apply_pending_finishes(Some(tx));
            }
            return Ok((id, false));
        }
        let prompt = input.user_prompt.clone();
        let manifest = TuiLaunchManifest::start_workflow("ask".into(), input, 1, options);
        self.enqueue_prepared_task(
            outcome,
            "ask".into(),
            Some(prompt),
            None,
            false,
            true,
            &manifest,
            tx,
        )?;
        Ok((id, false))
    }
}
