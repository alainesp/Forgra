use super::*;
use crate::diagnostic::{Origin, evidence, owner};
use crate::prompt_catalog::{PromptCatalog, PromptValues};

// Only edit the generated instructions in the display copy. Evidence and
// provider output may quote the very same shortcuts.
pub(super) fn hide_legacy_workflow_retry(report: &mut String) {
    const LEGACY_ACTIONS: &str = "Shift+F Try Again | Ask follow-up (read-only) | Esc Close";
    const ACTIONS: &str = "Shift+F Try Again | Ask follow-up | Esc Close";
    const FALLBACK: &str = "Explain was unavailable. The root cause is uncertain. Review the recorded evidence before trying again.";
    const INTERRUPTED: &str = "Fix was interrupted during repair or verification. The result is uncertain. No request was resent. Review the saved task and any pending approval before choosing Resume or Try Again.";
    const BLOCKED: &str = "No repair or verification ran. Review the blocker and try again.";

    if matches!(report.lines().next(), Some(LEGACY_ACTIONS | ACTIONS)) {
        report.replace_range(.."Shift+F Try Again | ".len(), "");
        let mut end = report.lines().rev();
        if end.next() == Some(FALLBACK)
            && end.next() == Some("")
            && end.next() == Some("## Likely cause and remaining blockers")
        {
            let end = report.trim_end().len();
            report.replace_range(end - " before trying again.".len()..end, ".");
        }
        return;
    }
    if !report.starts_with("# Fix investigation for ") {
        return;
    }
    let Some((intro, _)) = report.split_once("\n## Failure and supporting evidence") else {
        return;
    };
    let intro = intro.trim_end();
    let suffix = match intro.lines().nth(2) {
        Some(INTERRUPTED) if intro.ends_with(INTERRUPTED) => " or Try Again.",
        Some(line)
            if line.starts_with("Explain was blocked during preparation. ")
                && intro.lines().last() == Some(BLOCKED) =>
        {
            " and try again."
        }
        _ => return,
    };
    report.replace_range(intro.len() - suffix.len()..intro.len(), ".");
}

impl TuiApp {
    // A report lives on the investigation and as fix-<attempt>.md on its source.
    pub(super) fn fix_report_origin(&self, path: &Utf8Path) -> Option<Origin> {
        let name = path.file_name()?;
        let original = name == crate::task_runner::fix::REPORT;
        let attempt = if original {
            path.parent()?.file_name()?
        } else {
            name.strip_prefix("fix-")?.strip_suffix(".md")?
        };
        let run = self.recent_task(attempt.parse().ok()?)?;
        let origin = crate::diagnostic::origin(&run.metadata)?;
        let owner = if original {
            run.metadata.id
        } else {
            origin.source
        };
        (path.parent()? == crate::artifacts::task_root(&self.state_dir, owner)).then_some(origin)
    }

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

    pub(super) fn launch_fix(
        &mut self,
        origin: Option<Origin>,
        tx: &mpsc::UnboundedSender<TuiMessage>,
    ) -> bool {
        if !self.ensure_workspace_owner("diagnose failures") {
            return false;
        }
        let Some(origin) = origin.filter(|origin| origin.item.is_some()) else {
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
