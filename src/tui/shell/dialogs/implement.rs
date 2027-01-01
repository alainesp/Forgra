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

    fn build_implement_return(
        &self,
        owner: Option<TaskCardDialogOwner>,
        reading_target: Option<&DialogBodySelectionTarget>,
        dialog: ImplementDialog,
    ) -> Option<ImplementReturn> {
        let tab = self.active_tab_id()?;
        let owner_task = owner.as_ref().and_then(|owner| match owner.selection {
            TaskCardSelection::Active(key) => self.active_tasks.get(&key)?.task_id,
            TaskCardSelection::Recent(id) => Some(id),
            TaskCardSelection::Session(_) => None,
        });
        let reading = reading_target
            .and_then(|target| self.dialog_reading.clone().filter(|(key, _)| key == target));
        Some(ImplementReturn {
            opened: Instant::now(),
            pane: self.active_pane_id,
            tab,
            owner,
            owner_task,
            reading,
            dialog,
        })
    }

    pub(super) fn open_implement_file(
        &mut self,
        file: SavedDiff,
        target: DialogBodySelectionTarget,
    ) {
        let owner = self.visible_task_card_dialog_owner();
        let dialog = if matches!(target, DialogBodySelectionTarget::Approval { .. }) {
            let Some(q) = self.pending_user_question_dialog() else {
                return;
            };
            let draft = self.ensure_user_question_state(&q).draft.clone();
            let Some(dest) = self.build_implement_return(
                owner,
                Some(&target),
                ImplementDialog::Approval(Box::new(q.clone()), file.sequence, Box::new(draft)),
            ) else {
                return;
            };
            self.dismiss_user_question_dialog(&q);
            dest
        } else {
            let Some(d) = self.pending_completion_result_dialog().cloned() else {
                return;
            };
            let Some(dest) = self.build_implement_return(
                owner,
                Some(&target),
                ImplementDialog::Preview(Box::new(d)),
            ) else {
                return;
            };
            self.dismiss_completion_result_dialog();
            dest
        };
        let id = self.open_implement_diff(GitDiffTarget::Saved(Box::new(file)));
        if let Some(diff) = self.git_diff_tab_mut(id) {
            diff.destination = Some(Box::new(dialog));
            diff.retry_unavailable_approval();
        }
        self.refresh_git_diff_tab_titles();
        self.activate_tab_by_id(id);
        self.focus_pane = FocusPane::Main;
    }

    pub(in crate::tui) fn capture_completion_preview_return(
        &mut self,
        dialog: &CompletionResultDialog,
    ) -> Option<ImplementReturn> {
        let owner = self.visible_task_card_dialog_owner().or(dialog.origin);
        let target = DialogBodySelectionTarget::CompletionResult {
            task_id: dialog.task_id,
            step_id: dialog.step_id.clone(),
        };
        self.build_implement_return(
            owner,
            Some(&target),
            ImplementDialog::Preview(Box::new(dialog.clone())),
        )
    }

    pub(in crate::tui) fn capture_approval_preview_return(
        &mut self,
        question: &UserQuestionDialog,
    ) -> Option<ImplementReturn> {
        let draft = self.ensure_user_question_state(question).draft.clone();
        let seq = match &question.presentation {
            UserQuestionPresentation::Checkpoint { step } => self
                .recent_task(question.task_id)
                .and_then(|run| run.metadata.latest_step_execution(step))
                .map_or(0, |execution| execution.sequence),
            _ => 0,
        };
        let owner = self.visible_task_card_dialog_owner();
        let target = DialogBodySelectionTarget::Approval {
            task_id: question.task_id,
            step_id: question.step_id.clone(),
        };
        self.build_implement_return(
            owner,
            Some(&target),
            ImplementDialog::Approval(Box::new(question.clone()), seq, Box::new(draft)),
        )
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
                let persisted_matches = self
                    .persisted_user_question_dialog(run, &q.step_id)
                    .is_some_and(|current| {
                        current.key == q.key
                            && current.presentation == q.presentation
                            && current.options == q.options
                            && current.question == q.question
                            && current.checkpoint_body == q.checkpoint_body
                            && current.question_path == q.question_path
                    });
                let valid = match &q.presentation {
                    UserQuestionPresentation::Checkpoint { step } => {
                        !((q.question_path.is_none() && run.metadata.status != TaskStatus::Blocked)
                            || run.metadata.latest_step_execution(step).map(|e| e.sequence)
                                != Some(*seq)
                            || !persisted_matches)
                    }
                    UserQuestionPresentation::ReviewApproval { .. } => persisted_matches,
                    _ => false,
                };
                if !valid {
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
