//! The inline editor owns a separate draft. It never enters prompt history,
//! slash completion, session persistence or the interactive queue.
use super::*;
use crate::acp::Delivery;
use crate::workflow_steering::{Endpoint, Original, Receipt, Target};

const STEERING_COMPOSER_HINT: &str = "Type a steering prompt to guide this step";

#[derive(Default)]
pub(in crate::tui) struct State {
    editors: BTreeMap<u64, Editor>,
    receipts: Vec<Receipt>,
}

struct Editor {
    id: Uuid,
    target: Target,
    input: ComposerState,
    area: Rect,
    warning: bool,
    error: Option<String>,
    pasting: bool,
    picker: Option<Picker>,
}

struct Picker {
    choices: Vec<(Target, Arc<Original>, Delivery)>,
    selected: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum Action {
    Open(Uuid),
    Recover,
    Cancel,
    Send,
    Prompt,
    Restore,
    Copy,
    Image(usize),
}

pub(in crate::tui) enum Paste {
    Text(String),
    Image(ComposerImageAttachment),
}

impl State {
    pub(in crate::tui) fn dismiss(&mut self, tab: u64) {
        self.editors.remove(&tab);
    }

    pub(in crate::tui) fn finish_drag(&mut self) {
        for editor in self.editors.values_mut() {
            editor.input.finish_selection_drag();
        }
    }

    #[cfg(test)]
    pub(in crate::tui) fn push_receipt_for_test(&mut self, receipt: Receipt) {
        self.receipts.push(receipt);
    }

    #[cfg(test)]
    pub(in crate::tui) fn attach_image_for_test(
        &mut self,
        tab: u64,
        image: ComposerImageAttachment,
    ) {
        if let Some(editor) = self.editors.get_mut(&tab) {
            editor.input.image_attachments.push(image);
        }
    }
}

impl TuiApp {
    // Before the artifact projection arrives the tree only has a synthetic
    // "task" row. Bind it to the execution announced by StepStarted, even
    // after the provider has withdrawn its steering endpoint.
    fn live_transcript_matches(&self, key: TaskKey, target: &Target) -> bool {
        let Some(active) = self.active_tasks.get(&key) else {
            return false;
        };
        let live = &active.semantic_transcript;
        active.task_id == Some(target.task)
            && live.accepts_step(&target.step)
            && live
                .transcript_path()
                .is_none_or(|path| path.ends_with(&target.path))
    }

    fn steering_recovery(
        &self,
        task: Option<Uuid>,
        key: Option<TaskKey>,
        entry: Option<&TaskOutputEntry>,
    ) -> impl Iterator<Item = &Receipt> {
        self.workflow_steering
            .receipts
            .iter()
            .rev()
            .filter(move |r| {
                let matches = match entry {
                    Some(
                        TaskOutputEntry::LiveTranscript {
                            path: Some(path), ..
                        }
                        | TaskOutputEntry::File { path, .. },
                    ) => task == Some(r.target.task) && *path == r.target.path,
                    Some(TaskOutputEntry::LiveTranscript { path: None, .. }) => {
                        key.is_some_and(|key| self.live_transcript_matches(key, &r.target))
                    }
                    _ => false,
                };
                matches
                    && matches!(
                        *r.status.borrow(),
                        Delivery::NotSent | Delivery::Unconfirmed
                    )
            })
    }
}

impl Editor {
    fn new(target: Target) -> Self {
        let config = ComposerConfig {
            mode: ComposerMode::Interactive,
            ..Default::default()
        };
        let mut input = ComposerState::from_config_with_history(config, vec![]);
        input.empty_hint = Some(STEERING_COMPOSER_HINT);
        Self {
            id: Uuid::new_v4(),
            target,
            input,
            area: Rect::default(),
            warning: false,
            error: None,
            pasting: false,
            picker: None,
        }
    }

    // Reuse the chat prompt's rendering, selection and cursor calculations.
    // Restore the global composer's state and hit rectangle before returning.
    fn with_prompt<R>(
        &mut self,
        app: &mut TuiApp,
        focused: bool,
        f: impl FnOnce(&mut TuiApp) -> R,
    ) -> R {
        let focus = app.focus_pane;
        let area = app.layout.composer_prompt.replace(self.area);
        app.focus_pane = if focused {
            FocusPane::Composer
        } else {
            FocusPane::Main
        };
        std::mem::swap(&mut app.composer, &mut self.input);
        let result = f(app);
        std::mem::swap(&mut app.composer, &mut self.input);
        app.focus_pane = focus;
        app.layout.composer_prompt = area;
        result
    }

    fn edit(&mut self, app: &mut TuiApp, key: KeyEvent, writable: bool) {
        let shift = key.modifiers == KeyModifiers::SHIFT;
        self.error = None;
        let input = &mut self.input;
        input.reset_caret_blink();
        match key.code {
            _ if is_ctrl_char(key, 'a') => {
                input.select_all();
            }
            KeyCode::Left if shift => input.extend_selection_left(),
            KeyCode::Right if shift => input.extend_selection_right(),
            KeyCode::Home if shift => input.extend_selection_home(),
            KeyCode::End if shift => input.extend_selection_end(),
            KeyCode::Left => input.move_cursor_left(),
            KeyCode::Right => input.move_cursor_right(),
            KeyCode::Home => input.move_cursor_home(),
            KeyCode::End => input.move_cursor_end(),
            KeyCode::Up if !shift && input.collapse_selection_to_start() => {}
            KeyCode::Down if !shift && input.collapse_selection_to_end() => {}
            KeyCode::Up | KeyCode::Down => {
                self.with_prompt(app, true, |app| {
                    app.extend_composer_selection_vertical(if key.code == KeyCode::Up {
                        -1
                    } else {
                        1
                    });
                    if !shift {
                        app.composer.clear_selection();
                    }
                });
            }
            _ if !writable => {}
            KeyCode::Enter if composer_newline_shortcut(key) => input.insert_newline_at_cursor(),
            KeyCode::Backspace => {
                if !input.backspace_at_cursor() && input.prompt.is_empty() {
                    input.remove_last_image_attachment();
                }
            }
            KeyCode::Delete => {
                input.delete_at_cursor();
            }
            KeyCode::Char(c) if composer_text_char(key).is_some() => input.insert_char_at_cursor(c),
            _ => {}
        }
    }
}

impl TuiApp {
    fn steering_endpoint(&self, key: Option<TaskKey>) -> Option<Endpoint> {
        let active = self.active_tasks.get(&key?)?;
        if !self.owns_workspace()
            || active.stop_requested
            || active.cancellation_token.is_cancelled()
        {
            return None;
        }
        let mut endpoint = active.steering.as_ref()?.borrow().clone()?;
        if active.task_id != Some(endpoint.target.task) {
            return None;
        }
        endpoint.paused |=
            active.pending_live_question.is_some() || !active.queued_live_questions.is_empty();
        Some(endpoint)
    }

    fn current_steering(&self, target: &Target) -> Option<Endpoint> {
        self.steering_endpoint(self.active_task_key_for_task_id(target.task))
            .filter(|endpoint| endpoint.target == *target)
    }

    fn selected_steering(
        &self,
        key: Option<TaskKey>,
        entry: Option<&TaskOutputEntry>,
    ) -> Option<Endpoint> {
        let TaskOutputEntry::LiveTranscript { step_id, path } = entry? else {
            return None;
        };
        let endpoint = self.steering_endpoint(key)?;
        (self.live_transcript_matches(key?, &endpoint.target)
            && path.as_ref().is_none_or(|path| {
                endpoint.target.step == *step_id && endpoint.target.path == *path
            }))
        .then_some(endpoint)
    }

    fn steering_images_supported(&self, endpoint: &Endpoint) -> Result<()> {
        anyhow::ensure!(
            endpoint.images && endpoint.target.harness != HarnessKind::Muse,
            "This turn accepts text only"
        );
        self.model_catalog
            .validate_image_input(endpoint.target.harness, endpoint.model.as_deref())
    }

    fn open_steering(&mut self, tab: u64, action: Action) {
        if !self.owns_workspace() || self.workflow_steering.editors.contains_key(&tab) {
            return;
        }
        let Some(state) = self.task_output_state_for_tab(tab) else {
            return;
        };
        let entry = state.entries.get(state.selected_output);
        let editor = if action == Action::Recover {
            let choices = self
                .steering_recovery(state.task_id, state.steering_task_key, entry)
                .map(|r| (r.target.clone(), r.original.clone(), *r.status.borrow()))
                .collect::<Vec<_>>();
            let Some((target, ..)) = choices.first() else {
                return;
            };
            let mut editor = Editor::new(target.clone());
            editor.picker = Some(Picker {
                choices,
                selected: 0,
            });
            editor
        } else {
            let Some(endpoint) = self.selected_steering(state.steering_task_key, entry) else {
                return;
            };
            if endpoint.paused || action != Action::Open(endpoint.target.generation) {
                return;
            }
            Editor::new(endpoint.target)
        };
        self.workflow_steering.editors.insert(tab, editor);
        self.focus_pane = FocusPane::Main;
        self.set_task_output_focus(tab, TaskOutputFocus::Content);
    }

    fn send_steering(&mut self, editor: &mut Editor, endpoint: &Endpoint) -> Result<()> {
        let input = &mut editor.input;
        anyhow::ensure!(
            !input.prompt.trim().is_empty() || !input.image_attachments.is_empty(),
            "Enter a correction or paste an image"
        );
        if !input.image_attachments.is_empty() {
            self.steering_images_supported(endpoint)?;
        }
        let original = Arc::new(Original {
            text: std::mem::take(&mut input.prompt),
            images: std::mem::take(&mut input.image_attachments),
        });
        let Some(receipt) = endpoint.submit(original.clone()) else {
            input.prompt.clone_from(&original.text);
            input.image_attachments.clone_from(&original.images);
            bail!("Turn ended");
        };
        self.workflow_steering.receipts.push(receipt);
        Ok(())
    }

    pub(in crate::tui) fn steering_action(
        &mut self,
        tab: u64,
        action: Action,
        column: u16,
        row: u16,
    ) {
        if matches!(action, Action::Open(_) | Action::Recover) {
            self.open_steering(tab, action);
            return;
        }
        let Some(mut editor) = self.workflow_steering.editors.remove(&tab) else {
            return;
        };
        self.focus_pane = FocusPane::Main;
        self.set_task_output_focus(tab, TaskOutputFocus::Content);
        match action {
            Action::Cancel => return,
            Action::Send if editor.picker.is_none() && !editor.pasting => {
                if let Some(endpoint) = self.current_steering(&editor.target)
                    && !endpoint.paused
                {
                    match self.send_steering(&mut editor, &endpoint) {
                        Ok(()) => {
                            self.clear_error_message();
                            return;
                        }
                        Err(e) => editor.error = Some(e.to_string()),
                    }
                }
            }
            Action::Restore => {
                if let Some(picker) = editor.picker.take() {
                    let (target, original, status) = &picker.choices[picker.selected];
                    editor.target = target.clone();
                    editor.warning = *status == Delivery::Unconfirmed;
                    editor.input.set_prompt(original.text.clone());
                    editor.input.image_attachments.clone_from(&original.images);
                }
            }
            Action::Prompt => editor.with_prompt(self, true, |app| {
                if let Some(hit) = app.composer_prompt_mouse_position(column, row) {
                    app.composer.cursor = hit.raw_cursor;
                    app.composer.begin_selection_drag(hit.raw_cursor);
                    app.composer.reset_caret_blink();
                }
            }),
            Action::Copy => {
                let text = editor.input.selected_text().unwrap_or(&editor.input.prompt);
                match set_clipboard_text(text) {
                    Ok(()) => self.status_message = Some("Copied correction".into()),
                    Err(e) => self.error_message = Some(e.to_string()),
                }
            }
            Action::Image(index) => {
                if let Some(image) = editor.input.image_attachments.get(index)
                    && let Some(tx) = self.runtime_tx.clone()
                {
                    let bytes = image.png_bytes.clone();
                    thread::spawn(move || {
                        let message = match clipboard::copy_png(&bytes) {
                            Ok(()) => TuiMessage::LinkStatus("Copied image".into()),
                            Err(e) => TuiMessage::LinkError(e.to_string()),
                        };
                        let _ = tx.send(message);
                    });
                }
            }
            _ => {}
        }
        self.workflow_steering.editors.insert(tab, editor);
    }

    pub(in crate::tui) fn steering_drag(&mut self, column: u16, row: u16) -> bool {
        let Some(tab) = self.active_pane_tab_id() else {
            return false;
        };
        let Some(mut editor) = self.workflow_steering.editors.remove(&tab) else {
            return false;
        };
        let handled = editor.with_prompt(self, true, |app| {
            app.handle_composer_mouse_drag(column, row)
        });
        self.workflow_steering.editors.insert(tab, editor);
        handled
    }

    pub(in crate::tui) fn steering_right_click(&mut self, tab: u64) {
        let Some(editor) = self.workflow_steering.editors.get(&tab) else {
            return;
        };
        let copy = editor.input.selection_range().is_some();
        self.activate_tab_by_id(tab);
        self.focus_pane = FocusPane::Main;
        if copy {
            self.steering_action(tab, Action::Copy, 0, 0);
        } else {
            self.workflow_steering_paste(None);
        }
    }

    pub(in crate::tui) fn steering_caret(&self) -> Option<Instant> {
        let editor = self
            .workflow_steering
            .editors
            .get(&self.active_pane_tab_id()?)?;
        (self.focus_pane == FocusPane::Main && editor.picker.is_none())
            .then_some(editor.input.caret_epoch)
    }

    pub(in crate::tui) fn steering_editor_focused(&self) -> bool {
        self.steering_caret().is_some()
    }

    pub(in crate::tui) fn workflow_steering_key(&mut self, key: KeyEvent) -> bool {
        if self.focus_pane != FocusPane::Main {
            return false;
        }
        let Some(tab) = self.active_pane_tab_id() else {
            return false;
        };
        let Some(mut editor) = self.workflow_steering.editors.remove(&tab) else {
            if key.kind != KeyEventKind::Press {
                return false;
            }
            if is_ctrl_char(key, 'r') {
                self.open_steering(tab, Action::Recover);
            } else if (matches!(key.code, KeyCode::Char('S'))
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
                || key.code == KeyCode::Char('s') && key.modifiers == KeyModifiers::SHIFT)
                && let Some(state) = self.task_output_state_for_tab(tab)
                && let Some(active) = self.selected_steering(
                    state.steering_task_key,
                    state.entries.get(state.selected_output),
                )
            {
                self.open_steering(tab, Action::Open(active.target.generation));
            }
            return self.workflow_steering.editors.contains_key(&tab);
        };
        if key.kind != KeyEventKind::Press {
            self.workflow_steering.editors.insert(tab, editor);
            return true;
        }
        let mut action = None;
        let mut paste = false;
        if key.code == KeyCode::Esc {
            action = Some(Action::Cancel);
        } else if let Some(picker) = editor.picker.as_mut() {
            match key.code {
                KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
                KeyCode::Down => {
                    picker.selected = (picker.selected + 1).min(picker.choices.len() - 1)
                }
                KeyCode::Enter => action = Some(Action::Restore),
                _ => {}
            }
        } else if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            action = Some(Action::Send);
        } else if is_ctrl_char(key, 'c') {
            action = Some(Action::Copy);
        } else if let KeyCode::Char(c @ '1'..='5') = key.code
            && key.modifiers == KeyModifiers::CONTROL
        {
            action = Some(Action::Image(c as usize - '1' as usize));
        } else if composer_paste_shortcut(key) {
            paste = true;
        } else if matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            self.handle_task_output_key(tab, key);
        } else {
            let writable = self.current_steering(&editor.target).is_some();
            editor.edit(self, key, writable);
        }
        self.workflow_steering.editors.insert(tab, editor);
        if let Some(action) = action {
            self.steering_action(tab, action, 0, 0);
        }
        if paste {
            self.workflow_steering_paste(None);
        }
        true
    }

    pub(in crate::tui) fn workflow_steering_paste(&mut self, text: Option<&str>) -> bool {
        let Some(tab) = self
            .active_pane_tab_id()
            .filter(|_| self.focus_pane == FocusPane::Main)
        else {
            return false;
        };
        let Some(editor) = self.workflow_steering.editors.get(&tab) else {
            return false;
        };
        if editor.picker.is_some() || self.current_steering(&editor.target).is_none() {
            return true;
        }
        let editor = self.workflow_steering.editors.get_mut(&tab).unwrap();
        editor.error = None;
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            // A terminal paste can arrive while a clipboard image is encoding.
            // Only the worker's own reply may clear the send interlock.
            if editor.input.paste_text(text) {
                editor.input.reset_caret_blink();
            }
        } else if !editor.pasting
            && let Some(tx) = self.runtime_tx.clone()
        {
            // An empty bracketed paste is an image hint. Never substitute
            // unrelated system clipboard text for an empty terminal event.
            let image_only = text.is_some();
            if image_only && !cfg!(any(windows, test)) {
                return true;
            }
            let read = move || {
                if image_only {
                    clipboard::read_clipboard_image_content()
                } else {
                    read_clipboard_content()
                }
            };
            editor.pasting = true;
            let id = editor.id;
            // The deterministic test clipboard is thread-local.
            #[cfg(test)]
            let content = read();
            thread::spawn(move || {
                #[cfg(not(test))]
                let content = read();
                let result = match content {
                    Ok(Some(ClipboardContent::Text(text))) => Ok(Paste::Text(text)),
                    Ok(Some(ClipboardContent::Image(image))) => {
                        encode_clipboard_image_as_png(image)
                            .map(Paste::Image)
                            .map_err(|e| e.to_string())
                    }
                    Ok(Some(ClipboardContent::UnsupportedImage(message))) => Err(message),
                    Ok(None) if image_only => Err(COMPOSER_CLIPBOARD_NO_IMAGE_MESSAGE.into()),
                    Ok(None) => Err("Clipboard is empty".into()),
                    Err(e) => Err(e.to_string()),
                };
                let _ = tx.send(TuiMessage::SteeringPaste(id, result));
            });
        }
        true
    }

    pub(in crate::tui) fn apply_steering_paste(&mut self, id: Uuid, result: Result<Paste, String>) {
        let Some((&tab, editor)) = self
            .workflow_steering
            .editors
            .iter()
            .find(|(_, e)| e.id == id)
        else {
            return;
        };
        let endpoint = self.current_steering(&editor.target);
        let supported = endpoint
            .as_ref()
            .map_or(Ok(()), |e| self.steering_images_supported(e));
        let editor = self.workflow_steering.editors.get_mut(&tab).unwrap();
        editor.pasting = false;
        let input = &mut editor.input;
        editor.error = match result {
            Ok(Paste::Text(text)) => {
                input.paste_text(&text);
                None
            }
            Ok(Paste::Image(image)) => supported
                .map_err(|e| e.to_string())
                .and_then(|()| input.attach_png(image))
                .err(),
            Err(e) => Some(e),
        };
        if let Some(message) = &editor.error {
            self.error_message = Some(message.clone());
        }
        input.reset_caret_blink();
    }
}

impl TuiApp {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::tui) fn render_workflow_steering(
        &mut self,
        frame: &mut Frame<'_>,
        tab: u64,
        border: Rect,
        inner: &mut Rect,
        key: Option<TaskKey>,
        entry: Option<&TaskOutputEntry>,
        task: Option<Uuid>,
    ) {
        if !self.owns_workspace() || border.width < 3 || border.height < 2 {
            return;
        }
        self.workflow_steering
            .receipts
            .retain(|r| *r.status.borrow() != Delivery::Accepted);
        let mut right = border.right() - 1;
        let mut button = |app: &mut Self,
                          frame: &mut Frame<'_>,
                          label: &'static str,
                          action: Action,
                          enabled: bool| {
            let width = label.len() as u16;
            if right.saturating_sub(border.x + 1) < width + 2 {
                return;
            }
            right -= width + 2;
            let rect = Rect::new(right + 1, border.bottom() - 1, width, 1);
            let style = if enabled {
                app.palette.text_style()
            } else {
                app.palette.muted_style()
            };
            let first = if matches!(action, Action::Open(_)) {
                style.add_modifier(Modifier::UNDERLINED)
            } else {
                style
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(&label[..1], first),
                    Span::styled(&label[1..], style),
                    Span::raw(" "),
                ])),
                Rect::new(right, rect.y, width + 2, 1),
            );
            app.layout
                .task_output_action_hits
                .push(TaskOutputActionHit {
                    tab_id: tab,
                    action: TaskOutputAction::Steering(action),
                    area: rect,
                    enabled,
                });
        };
        let Some(mut editor) = self.workflow_steering.editors.remove(&tab) else {
            if let Some(endpoint) = self.selected_steering(key, entry)
                && !endpoint.paused
            {
                button(
                    self,
                    frame,
                    "Steer",
                    Action::Open(endpoint.target.generation),
                    true,
                );
            }
            if self.steering_recovery(task, key, entry).next().is_some() {
                button(self, frame, "Recover", Action::Recover, true);
            }
            return;
        };
        let active = self.current_steering(&editor.target);
        let available = active.as_ref().is_some_and(|e| !e.paused) && !editor.pasting;
        if editor.picker.is_some() {
            button(self, frame, "Restore", Action::Restore, true);
        } else if active.is_none() {
            button(self, frame, "Copy", Action::Copy, true);
        } else {
            button(self, frame, "Send", Action::Send, available);
        }
        button(self, frame, "Cancel", Action::Cancel, true);
        let h = dynamic_composer_height_for_area(
            &editor.input,
            ComposerMode::Interactive,
            inner.width,
            inner.height,
            COMPOSER_CONTEXT_RESERVE_ROWS,
            1,
        );
        let mut area = Rect::new(inner.x, inner.bottom() - h, inner.width, h);
        inner.height -= h;
        if let Some(picker) = &editor.picker {
            let (_, original, status) = &picker.choices[picker.selected];
            let state = if *status == Delivery::Unconfirmed {
                "Unconfirmed - may already have arrived"
            } else {
                "Not sent"
            };
            let preview =
                crate::log_redaction::redact_secrets(&original.text).replace(['\n', '\r'], " ");
            let text = format!(
                "Recover {}/{}  Up/Down  Enter restore\n{state} [{} images]\n{preview}",
                picker.selected + 1,
                picker.choices.len(),
                original.images.len()
            );
            frame.render_widget(
                Paragraph::new(text).style(self.palette.composer_style()),
                area,
            );
        } else {
            let notice = if active.is_none() {
                if editor.input.image_attachments.is_empty() {
                    "Turn ended · Ctrl+C copy"
                } else {
                    "Turn ended · Ctrl+C copy · Ctrl+1–5 copy image"
                }
            } else if editor.pasting {
                "Preparing paste"
            } else if !available {
                "Waiting for a question or approval"
            } else if let Some(message) = editor.error.as_deref() {
                message
            } else if editor.warning {
                "Unconfirmed · May already have arrived"
            } else {
                ""
            };
            if area.height > 1 || !notice.is_empty() && area.height > 0 {
                let text = if notice.is_empty() {
                    (if self.icon_mode == IconMode::Ascii {
                        "-"
                    } else {
                        "─"
                    })
                    .repeat(area.width.into())
                } else {
                    notice.to_owned()
                };
                frame.render_widget(
                    Paragraph::new(text).style(self.palette.muted_style()),
                    Rect::new(area.x, area.y, area.width, 1),
                );
                area.y += 1;
                area.height -= 1;
            }
            let images = editor.input.image_attachments.len();
            let chips = if images > 0 && area.height > 1 {
                area.height -= 1;
                Some(Rect::new(area.x, area.bottom(), area.width, 1))
            } else {
                None
            };
            editor.area = area;
            editor.input.empty_hint = active.is_some().then_some(STEERING_COMPOSER_HINT);
            let focused =
                self.active_pane_tab_id() == Some(tab) && self.focus_pane == FocusPane::Main;
            editor.with_prompt(self, focused, |app| {
                app.render_composer_prompt(frame, area);
                if let Some(row) = chips {
                    if active.is_none() {
                        frame.render_widget(
                            Paragraph::new("").style(Style::default().bg(app.palette.composer_bg)),
                            row,
                        );
                        let mut x = row.x;
                        for index in 0..images {
                            let label = format!(" [Copy {}]", index + 1);
                            if row.right().saturating_sub(x) < label.len() as u16 {
                                break;
                            }
                            let rect = Rect::new(x, row.y, label.len() as u16, 1);
                            frame.render_widget(
                                Paragraph::new(label).style(app.palette.composer_accent_style()),
                                rect,
                            );
                            app.layout
                                .task_output_action_hits
                                .push(TaskOutputActionHit {
                                    tab_id: tab,
                                    area: rect,
                                    action: TaskOutputAction::Steering(Action::Image(index)),
                                    enabled: true,
                                });
                            x = rect.right();
                        }
                    } else {
                        frame.render_widget(
                            Paragraph::new(app.composer_image_chips(row.width))
                                .style(app.palette.composer_accent_style()),
                            row,
                        );
                    }
                }
            });
            self.layout
                .task_output_action_hits
                .push(TaskOutputActionHit {
                    tab_id: tab,
                    area,
                    action: TaskOutputAction::Steering(Action::Prompt),
                    enabled: true,
                });
        }
        self.workflow_steering.editors.insert(tab, editor);
    }
}
