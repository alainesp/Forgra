use super::*;

// Changed files are the final source lines. History and wrapping can add
// arbitrary display rows, but they preserve these exact source coordinates.
fn path_at(
    body: &SelectableDialogBody,
    row: usize,
    result: &ImplementationResult,
) -> Option<String> {
    let line = |row: &crate::tui::selectable_text::SelectableTextRow| match row.source {
        SelectableTextRowSource::Exact { line, .. } => Some(line),
        _ => None,
    };
    let last = body.rows.iter().rev().find_map(line)?;
    let offset = last.checked_sub(line(body.rows.get(row)?)?)?;
    result.changed_files.iter().rev().nth(offset).cloned()
}

impl TuiApp {
    pub(super) fn implement_file_at(
        &self,
        body: &SelectableDialogBody,
        row: usize,
    ) -> Option<SavedDiff> {
        match self.current_visible_modal_dialog()? {
            VisibleModalDialog::CompletionResult => {
                let d = self.pending_completion_result_dialog()?;
                let CompletionResult::Implementation(result, _) = &d.result else {
                    return None;
                };
                Some(SavedDiff {
                    task: d.task_id,
                    step: d.step_id.clone(),
                    sequence: d.execution?,
                    path: path_at(body, row, result)?,
                    live: None,
                })
            }
            VisibleModalDialog::ProtectedUserQuestion | VisibleModalDialog::UserQuestion => {
                let q = self.pending_user_question_dialog()?;
                let UserQuestionPresentation::Checkpoint { step } = q.presentation else {
                    return None;
                };
                let CheckpointBody::Implementation(result, _) = q.checkpoint_body? else {
                    return None;
                };
                let path = path_at(body, row, &result)?;
                let metadata = &self.recent_task(q.task_id)?.metadata;
                let implementation = metadata.step(&step)?;
                let sequence = metadata.latest_step_execution(&step)?.sequence;
                let live = q
                    .question_path
                    .filter(|_| !uses_saved_checkpoint_diff(implementation))
                    .map(|pending_question| AgentWorktreeDiffTarget {
                        task_id: q.task_id,
                        step_id: step.clone(),
                        execution: implementation.attempts,
                        question_step: q.step_id.clone(),
                        pending_question,
                        worktree_path: implementation
                            .worktree
                            .clone()
                            .or_else(|| metadata.step(&q.step_id)?.worktree.clone())
                            .unwrap_or_default(),
                        sequence: Some(sequence),
                        path: path.clone(),
                        old_path: None,
                    });
                Some(SavedDiff {
                    task: q.task_id,
                    step,
                    sequence,
                    path,
                    live,
                })
            }
            _ => None,
        }
    }

    pub(in crate::tui) fn release_implement_file(&mut self, column: u16, row: u16) {
        let Some(file) = self.mouse.file_press.take() else {
            return;
        };
        let Some((target, body, area, scroll, _)) = self.active_dialog_body_model() else {
            return;
        };
        if !self
            .dialog_body_selection
            .as_ref()
            .is_some_and(|s| s.dragging && s.target == target && !s.has_selection())
            || body
                .position_at(area, scroll, column, row)
                .and_then(|p| self.implement_file_at(&body, p.row))
                .as_ref()
                != Some(&file)
        {
            return;
        }
        let Some(tab) = self.active_tab_id() else {
            return;
        };
        let owner = self.visible_task_card_dialog_owner();
        let owner_task = owner.and_then(|owner| match owner.selection {
            TaskCardSelection::Active(key) => self.active_tasks.get(&key)?.task_id,
            TaskCardSelection::Recent(id) => Some(id),
            TaskCardSelection::Session(_) => None,
        });
        let reading = self
            .dialog_reading
            .clone()
            .filter(|(key, _)| *key == target);
        let dialog = if matches!(target, DialogBodySelectionTarget::Approval { .. }) {
            let Some(q) = self.pending_user_question_dialog() else {
                return;
            };
            let draft = self.ensure_user_question_state(&q).draft.clone();
            self.dismiss_user_question_dialog(&q);
            ImplementDialog::Approval(Box::new(q), file.sequence, Box::new(draft))
        } else {
            let Some(d) = self.pending_completion_result_dialog().cloned() else {
                return;
            };
            self.dismiss_completion_result_dialog();
            ImplementDialog::Preview(Box::new(d))
        };
        let dest = ImplementReturn {
            opened: Instant::now(),
            pane: self.active_pane_id,
            tab,
            owner,
            owner_task,
            reading,
            dialog,
        };
        let id = self.open_implement_diff(GitDiffTarget::Saved(Box::new(file)));
        if let Some(diff) = self.git_diff_tab_mut(id) {
            diff.destination = Some(Box::new(dest));
            diff.retry_unavailable_approval();
        }
        self.refresh_git_diff_tab_titles();
        self.activate_tab_by_id(id);
        self.focus_pane = FocusPane::Main;
    }

    pub(in crate::tui) fn restore_implement(&mut self, mut dest: ImplementReturn) {
        if self.pane_tree.pane_for_tab(dest.tab) != Some(dest.pane)
            || self.protected_user_question_dialog().is_some()
            || self.current_visible_modal_dialog() == Some(VisibleModalDialog::Confirmation)
        {
            return;
        }
        if let Some(owner) = &mut dest.owner {
            if let Some(id) = dest.owner_task {
                let Some(selection) = self.task_card_selection_for_task_id(id) else {
                    return;
                };
                owner.selection = selection;
            }
            if !self.task_card_selection_present_in_frame_scope(owner.scope, owner.selection) {
                return;
            }
        }
        match &dest.dialog {
            ImplementDialog::Approval(q, seq, _) => {
                let Some(run) = self.recent_task(q.task_id) else {
                    return;
                };
                let UserQuestionPresentation::Checkpoint { step } = &q.presentation else {
                    return;
                };
                if (q.question_path.is_none() && run.metadata.status != TaskStatus::Blocked)
                    || run.metadata.latest_step_execution(step).map(|e| e.sequence) != Some(*seq)
                    || !self
                        .persisted_user_question_dialog(run, &q.step_id)
                        .is_some_and(|current| {
                            current.key == q.key
                                && current.presentation == q.presentation
                                && current.options == q.options
                                && current.question == q.question
                                && current.checkpoint_body == q.checkpoint_body
                                && current.question_path == q.question_path
                        })
                {
                    return;
                }
            }
            ImplementDialog::Preview(d) => {
                if self
                    .recent_task(d.task_id)
                    .and_then(|r| r.metadata.execution(d.execution?))
                    .is_none_or(|e| e.step_id != d.step_id)
                {
                    return;
                }
            }
        }
        self.activate_tab_by_id(dest.tab);
        if let Some(owner) = dest.owner {
            match owner.scope {
                TaskDetailHitScope::Dashboard => self.selected_task_card = Some(owner.selection),
                TaskDetailHitScope::ArchivedTasks => {
                    self.archived_task_card = Some(owner.selection)
                }
                TaskDetailHitScope::Tab => {}
            }
        }
        self.dialog_reading = dest.reading;
        match dest.dialog {
            ImplementDialog::Preview(mut d) => {
                if d.origin.is_some() {
                    d.origin = dest.owner;
                }
                self.show_step_preview(*d);
            }
            ImplementDialog::Approval(q, _, draft) => {
                self.restore_dismissed_user_question(&q.key);
                self.protect_user_question_dialog(&q);
                let state = self.ensure_user_question_state(&q);
                state.approval_body_scroll = draft.approval_body_scroll;
                state.plan_reading = draft.plan_reading;
            }
        }
    }
}
