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

    pub(super) fn queue_why(&self) -> Option<Origin> {
        let item = self.queue_items.get(self.selected_queue_item)?;
        let run = self.recent_task(owner(item)?)?;
        Origin::delivery(&run.metadata, std::slice::from_ref(item))
    }

    pub(super) fn popup_why(&self) -> Option<Origin> {
        let dialog = self.pending_step_failure_dialog()?;
        let m = &self.recent_task(dialog.task_id)?.metadata;
        Origin::workflow(m).filter(|_| {
            m.steps.iter().any(|s| {
                s.id == dialog.step_id
                    && matches!(s.status, StepStatus::Failed | StepStatus::Blocked)
            })
        })
    }

    pub(super) fn launch_why(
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
        let result = self.prepare_why(origin, tx);
        self.selected_task_card = selection;
        match result {
            Ok(None) => false,
            Ok(Some((id, pending))) => {
                let status = if pending { "Already pending" } else { "Queued" };
                self.status_message = Some(format!("{status} Why Ask {id}"));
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

    fn prepare_why(
        &mut self,
        origin: Origin,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> Result<Option<(Uuid, bool)>> {
        let target = self
            .recent_task(origin.source)
            .ok_or_else(|| anyhow!("Source task unavailable"))?
            .metadata
            .target
            .clone();
        let (m, item) = origin.validate(&self.state_dir, &target)?;
        if let Some(id) = origin.pending(&self.state_dir)? {
            return Ok(Some((id, true)));
        }
        let mut options = self.workflow_options("ask");
        options.diagnostic = Some(origin);
        if let Some(scope) = self.ask_launch_consent(&target, &options)? {
            self.confirm_ask_trust(scope, opencode::AskAction::Why(origin));
            return Ok(None);
        }
        let snapshot = evidence(&self.state_dir, &m, item.as_ref());
        let body = PromptCatalog::load_from_owner(&self.state_dir)?.render(
            "tui.task.why",
            None,
            &PromptValues::new().with("source_prompt", snapshot),
        )?;
        let prompt = format!("Why did {:.8} fail?\n\n{}", m.id.to_string(), body);
        let input = WorkflowInput {
            user_prompt: prompt.clone(),
            target,
            input: None,
            image_attachments: Vec::new(),
        };
        let outcome = TaskRunner::new(built_in_registry()?, HarnessAdapterMap::real())
            .prepare_start_with_storage_base(
                "ask",
                input.clone(),
                1,
                options.clone(),
                Some(&self.state_dir),
            )?;
        let id = outcome.task_id;
        if outcome.status == TaskStatus::Blocked {
            self.refresh_tasks();
            bail!("Diagnostic Ask {id} blocked during preparation");
        }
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
        Ok(Some((id, false)))
    }
}
