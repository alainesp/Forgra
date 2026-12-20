use std::sync::{Condvar, Mutex};

use super::*;
use crate::runtime_config::projects::normalize_absolute_path;
use crate::tui::project_launcher::*;
use crate::tui::project_picker::*;

#[derive(Default)]
struct RecordingLauncher {
    calls: Mutex<Vec<PathBuf>>,
    failure: Option<String>,
}

impl RecordingLauncher {
    fn failing(message: &str) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            failure: Some(message.to_owned()),
        }
    }

    fn calls(&self) -> Vec<PathBuf> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProjectLauncher for RecordingLauncher {
    fn launch(&self, project_dir: &Utf8Path) -> anyhow::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(project_dir.as_std_path().to_path_buf());
        if let Some(failure) = &self.failure {
            anyhow::bail!("{failure}");
        }
        Ok(())
    }
}

struct BlockingLauncher {
    calls: Mutex<usize>,
    started: (Mutex<usize>, Condvar),
    release: (Mutex<bool>, Condvar),
}

impl BlockingLauncher {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(0),
            started: (Mutex::new(0), Condvar::new()),
            release: (Mutex::new(false), Condvar::new()),
        })
    }

    fn wait_started(&self) -> bool {
        let (lock, condvar) = &self.started;
        let mut started = lock.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while *started == 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (guard, _) = condvar.wait_timeout(started, remaining).unwrap();
            started = guard;
        }
        true
    }

    fn release(&self) {
        let (lock, condvar) = &self.release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
}

impl ProjectLauncher for BlockingLauncher {
    fn launch(&self, _project_dir: &Utf8Path) -> anyhow::Result<()> {
        *self.calls.lock().unwrap() += 1;
        let (started_lock, started_condvar) = &self.started;
        *started_lock.lock().unwrap() += 1;
        started_condvar.notify_all();
        let (release_lock, release_condvar) = &self.release;
        let mut released = release_lock.lock().unwrap();
        while !*released {
            released = release_condvar.wait(released).unwrap();
        }
        Ok(())
    }
}

fn row(path: &Utf8Path, omitted: bool, disabled: Option<&str>) -> ProjectRow {
    ProjectRow {
        path: path.to_path_buf(),
        name: project_folder_name(path),
        identity: path.to_path_buf(),
        exists: disabled != Some("missing") && disabled != Some("not a folder"),
        is_directory: disabled != Some("missing") && disabled != Some("not a folder"),
        workspace_owner: None,
        omitted,
        disabled_reason: disabled.map(str::to_owned),
    }
}

fn configure_project_app(
    root: &Utf8Path,
    rows: Vec<ProjectRow>,
    launcher: Arc<dyn ProjectLauncher>,
) -> TuiApp {
    let mut app = test_app(root.to_path_buf());
    app.project_snapshot = rows;
    app.project_loaded = true;
    app.project_registry_refresh_pending = false;
    app.project_registry_refresh_queued = false;
    app.project_registry_warning = None;
    app.project_launcher = launcher;
    app
}

fn receive_message(rx: &mut mpsc::UnboundedReceiver<TuiMessage>) -> TuiMessage {
    let start = Instant::now();
    loop {
        if let Ok(message) = rx.try_recv() {
            return message;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out waiting for project worker message"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn press_key(app: &mut TuiApp, tx: &mpsc::UnboundedSender<TuiMessage>, code: KeyCode) {
    let (log_tx, _) = mpsc::unbounded_channel();
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), tx, &log_tx)
        .unwrap();
}

fn type_query(app: &mut TuiApp, tx: &mpsc::UnboundedSender<TuiMessage>, query: &str) {
    for ch in query.chars() {
        press_key(app, tx, KeyCode::Char(ch));
    }
}

fn planet_walker_row(path: &Utf8Path) -> ProjectRow {
    row(path, false, None)
}

#[test]
fn workspace_footer_hit_works_in_left_right_zones_and_respects_truncation() {
    let (_temp, root) = temp_root();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut app = configure_project_app(&root, Vec::new(), Arc::new(RecordingLauncher::default()));
    app.footer_config.fields = vec![FooterField::Workspace];
    app.footer_config.right_fields.clear();

    render_to_buffer(&mut app, 80, 12);
    let left_hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Workspace)
        .copied()
        .expect("left workspace footer hit");
    assert_eq!(left_hit.area.x, 0);
    assert_eq!(
        left_hit.area.width as usize,
        UnicodeWidthStr::width(workspace_name(&app.base_dir).as_str())
    );
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            left_hit.area.x,
            left_hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(
        app.project_picker.as_ref().map(|picker| picker.anchor),
        Some(left_hit.area)
    );

    app.clear_transient_overlays();
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::Workspace];
    render_to_buffer(&mut app, 80, 12);
    let right_hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Workspace)
        .copied()
        .expect("right workspace footer hit");
    assert_eq!(right_hit.area.x + right_hit.area.width, 80);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            right_hit.area.x,
            right_hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(
        app.project_picker.as_ref().map(|picker| picker.anchor),
        Some(right_hit.area)
    );

    // A long workspace name is clipped to the narrow footer and its hit rectangle
    // matches the visible portion only.
    app.clear_transient_overlays();
    app.base_dir = root.join("this-workspace-name-is-too-long-for-the-footer");
    app.footer_config.fields = vec![FooterField::Workspace];
    app.footer_config.right_fields.clear();
    render_to_buffer(&mut app, 12, 10);
    let truncated = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Workspace)
        .copied()
        .expect("truncated workspace hit");
    assert_eq!(truncated.area.x, 0);
    assert_eq!(truncated.area.width, 12);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            truncated.area.x + truncated.area.width - 1,
            truncated.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(
        app.project_picker.as_ref().map(|picker| picker.anchor),
        Some(truncated.area)
    );
}

#[test]
fn project_picker_anchors_above_clicked_section_and_clamps_on_narrow_terminals() {
    let (_temp, root) = temp_root();
    let rows = (0..14)
        .map(|index| {
            let dir = root.join(format!("registered-project-{index:02}-with-long-name"));
            planet_walker_row(&dir)
        })
        .collect::<Vec<_>>();
    let mut app = configure_project_app(&root, rows, Arc::new(RecordingLauncher::default()));
    app.footer_config.fields.clear();
    app.footer_config.right_fields = vec![FooterField::Workspace];
    let (tx, _rx) = mpsc::unbounded_channel();
    render_to_buffer(&mut app, 32, 14);
    let hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Workspace)
        .copied()
        .expect("workspace hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    render_to_buffer(&mut app, 32, 14);
    let area = app.layout.project_picker_area.expect("project picker area");
    assert_eq!(area.height, 12);
    assert_eq!(app.layout.project_picker_row_hits.len(), 10);
    assert!(area.y + area.height <= hit.area.y);
    assert_eq!(area.x + area.width, 32);
    assert!(area.x <= hit.area.x);
    assert!(hit.area.x < area.x + area.width);

    app.clear_transient_overlays();
    render_to_buffer(&mut app, 18, 10);
    let narrow_hit = app
        .layout
        .footer_field_hits
        .iter()
        .find(|hit| hit.field == FooterField::Workspace)
        .copied()
        .expect("narrow workspace hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            narrow_hit.area.x,
            narrow_hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    render_to_buffer(&mut app, 18, 10);
    let narrow = app.layout.project_picker_area.expect("project picker area");
    assert!(narrow.x + narrow.width <= 18);
    assert!(narrow.y + narrow.height <= 10);
    assert!(narrow.y + narrow.height <= narrow_hit.area.y);
    let narrow_rows = app
        .layout
        .project_picker_row_hits
        .iter()
        .map(|hit| hit.area)
        .collect::<Vec<_>>();
    assert_eq!(narrow_rows.len(), usize::from(narrow.height - 2));
    assert_eq!(narrow_rows[0].y, narrow.y + 1);
    assert!(
        narrow_rows
            .iter()
            .all(|row| row.x >= narrow.x && row.x + row.width <= narrow.x + narrow.width)
    );
}

#[test]
fn project_picker_filters_navigates_scrolls_and_dismisses() {
    let (_temp, root) = temp_root();
    let rows = ["Alpha", "Beta", "Gamma", "Delta"]
        .into_iter()
        .map(|name| planet_walker_row(&root.join(name)))
        .collect::<Vec<_>>();
    let mut app = configure_project_app(&root, rows, Arc::new(RecordingLauncher::default()));
    let (tx, _rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    app.project_snapshot.insert(
        1,
        row(&root.join("UnavailableBeta"), false, Some("missing")),
    );
    app.project_registry_refresh_pending = true;
    let buffer = render_to_buffer(&mut app, 100, 16);
    let popup = app.layout.project_picker_area.unwrap();
    let text = buffer_area_text(&buffer, popup);
    assert_eq!(popup.height, 6);
    assert!(text.lines().nth(1).unwrap().contains("Alpha"));
    for hidden in ["Unavailable", "Refreshing", "Filter:", "Enter opens"] {
        assert!(!text.contains(hidden));
    }
    assert_eq!(app.layout.project_picker_row_hits.len(), 4);
    press_key(&mut app, &tx, KeyCode::Down);
    let picker = app.project_picker.as_ref().unwrap();
    assert_eq!(
        picker.matching_indices(&app.project_snapshot)[picker.selected],
        2
    );
    type_query(&mut app, &tx, "BeTa");
    assert!(render_to_text(&mut app, 100, 16).contains("Projects (BeTa)"));
    {
        let picker = app.project_picker.as_ref().unwrap();
        let matches = picker.matching_indices(&app.project_snapshot);
        assert_eq!(matches.len(), 1);
        assert_eq!(app.project_snapshot[matches[0]].name, "Beta");
    }
    press_key(&mut app, &tx, KeyCode::Backspace);
    assert_eq!(app.project_picker.as_ref().unwrap().query, "BeT");
    for _ in 0..4 {
        press_key(&mut app, &tx, KeyCode::Backspace);
    }
    assert!(app.project_picker.as_ref().unwrap().query.is_empty());
    assert_eq!(
        app.project_picker
            .as_ref()
            .unwrap()
            .matching_indices(&app.project_snapshot)
            .len(),
        4
    );

    press_key(&mut app, &tx, KeyCode::Down);
    assert_eq!(app.project_picker.as_ref().unwrap().selected, 1);
    press_key(&mut app, &tx, KeyCode::Up);
    assert_eq!(app.project_picker.as_ref().unwrap().selected, 0);
    press_key(&mut app, &tx, KeyCode::Up);
    assert_eq!(app.project_picker.as_ref().unwrap().selected, 0);

    let buffer = render_to_buffer(&mut app, 80, 14);
    let popup = app.layout.project_picker_area.unwrap();
    assert!(
        buffer_area_text(&buffer, popup)
            .lines()
            .next()
            .unwrap()
            .contains("Projects─")
    );
    let inside_non_row = (popup.x + 2, popup.y);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            inside_non_row.0,
            inside_non_row.1,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert!(app.project_picker.is_some());
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert!(app.project_picker.is_none());

    // Esc closes.
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Esc);
    assert!(app.project_picker.is_none());

    // Scrolling follows the selection and clamps the visible selection.
    let many = (0..15)
        .map(|index| planet_walker_row(&root.join(format!("Project {index:02}"))))
        .collect::<Vec<_>>();
    let mut app = configure_project_app(&root, many, Arc::new(RecordingLauncher::default()));
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    for _ in 0..10 {
        press_key(&mut app, &tx, KeyCode::Down);
    }
    render_to_buffer(&mut app, 70, 10);
    let picker = app.project_picker.as_ref().unwrap();
    assert!(picker.scroll > 0);
    let selected = picker.selected;
    assert!(
        app.layout
            .project_picker_row_hits
            .iter()
            .any(|hit| hit.index == selected),
        "selected row must stay visible while scrolling"
    );
    let before = picker.selected;
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollUp, 2, 2),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(app.project_picker.as_ref().unwrap().selected, before - 1);
    app.handle_mouse_event_with_channels(
        mouse(MouseEventKind::ScrollDown, 2, 2),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(app.project_picker.as_ref().unwrap().selected, before);
}

#[test]
fn project_picker_distinguishes_loading_empty_warning_and_no_match_states() {
    let (_temp, root) = temp_root();
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut app = configure_project_app(&root, Vec::new(), Arc::new(RecordingLauncher::default()));
    app.project_loaded = false;
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    let text = render_to_text(&mut app, 80, 16);
    assert!(text.contains("Loading projects..."));
    assert_eq!(app.layout.project_picker_area.unwrap().height, 3);
    assert!(app.layout.project_picker_row_hits.is_empty());

    app.project_loaded = true;
    app.project_snapshot = vec![row(&root, true, None)];
    let buffer = render_to_buffer(&mut app, 80, 16);
    let area = app.layout.project_picker_area.unwrap();
    let popup_text = buffer_area_text(&buffer, area);
    assert!(popup_text.contains("No available projects"));
    assert!(!popup_text.contains(&workspace_name(&root)));

    // Keep the full path visible at 80 columns even with a long macOS TMPDIR.
    let other = Utf8Path::new("/Users/test/Project Files/Other");
    app.project_snapshot = vec![planet_walker_row(other)];
    app.project_picker.as_mut().unwrap().query = "does-not-match".to_owned();
    let text = render_to_text(&mut app, 80, 16);
    assert!(text.contains("No matching projects"));
    assert!(app.layout.project_picker_row_hits.is_empty());

    app.project_picker.as_mut().unwrap().query.clear();
    app.project_registry_warning = Some("Project registry refresh failed: invalid json".to_owned());
    let buffer = render_to_buffer(&mut app, 80, 16);
    let text = buffer_area_text(&buffer, app.layout.project_picker_area.unwrap());
    assert!(
        text.lines()
            .last()
            .unwrap()
            .contains("Project registry refresh failed: invalid json")
    );
    assert!(text.contains("Other"));
    assert!(text.contains(other.as_str()));
}

#[test]
fn annotation_omits_current_workspace_and_disables_stale_or_failed_rows() {
    let (_current_temp, repo) = temp_root();
    init_git_repo(&repo);
    fs::write(repo.join("README.md"), "base\n").unwrap();
    commit_all(&repo, "initial");
    let nested = repo.join("crates/app");
    fs::create_dir_all(&nested).unwrap();
    let worktree = GitRepo::require(&repo)
        .unwrap()
        .acquire_pooled_worktree(uuid::Uuid::new_v4(), "implement")
        .unwrap();
    let file = repo.join("not-a-folder.txt");
    fs::write(&file, "file").unwrap();
    let missing = repo.join("missing-folder");
    let (_other_temp, other_parent) = temp_root();
    let other = other_parent.join("Other Project");
    fs::create_dir_all(&other).unwrap();
    let (_failed_temp, failed_root) = temp_root();
    let failed = failed_root
        .join(".forgra")
        .join("worktrees")
        .join("pool")
        .join("wrong-owner");
    fs::create_dir_all(&failed).unwrap();
    crate::git::run_git_status_at(&failed, ["init"]).unwrap();

    let rows = annotate_projects(
        vec![
            repo.clone(),
            nested.clone(),
            worktree.clone(),
            missing.clone(),
            file.clone(),
            failed.clone(),
            other.clone(),
        ],
        &repo,
        &repo,
    );
    let row_for = |path: &Utf8Path| rows.iter().find(|row| row.path == path).unwrap();

    assert!(row_for(&repo).omitted);
    assert!(row_for(&nested).omitted);
    assert!(row_for(&worktree).omitted);
    assert_eq!(
        row_for(&missing).disabled_reason.as_deref(),
        Some("missing")
    );
    assert_eq!(
        row_for(&file).disabled_reason.as_deref(),
        Some("not a folder")
    );
    assert!(
        row_for(&failed)
            .disabled_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("workspace discovery failed"))
    );
    let other_row = row_for(&other);
    assert!(!other_row.omitted);
    assert!(other_row.enabled());
    assert_eq!(other_row.name, "Other Project");

    let listed = rows
        .iter()
        .filter(|row| !row.omitted)
        .map(|row| row.path.as_path())
        .collect::<Vec<_>>();
    assert!(!listed.contains(&repo.as_path()));
    assert!(!listed.contains(&nested.as_path()));
    assert!(!listed.contains(&worktree.as_path()));

    // Non-Git fallback uses the folder itself as its workspace owner.
    let (_plain_temp, plain) = temp_root();
    let (_different_temp, different) = temp_root();
    fs::create_dir_all(different.join("plain")).unwrap();
    let plain_rows = annotate_projects(
        vec![plain.clone(), different.join("plain"), missing.clone()],
        &plain,
        &plain,
    );
    assert!(plain_rows[0].omitted);
    assert!(!plain_rows[1].omitted);
    assert!(plain_rows[1].enabled());
    assert_eq!(plain_rows[2].disabled_reason.as_deref(), Some("missing"));
}

#[test]
fn startup_registration_registers_every_start_and_refresh_clears_warning() {
    let (_home_temp, home) = temp_root();
    let registry = home.join(".forgra/projects.json");
    let (_current_temp, current) = temp_root();
    let (_other_temp, other_parent) = temp_root();
    let other = other_parent.join("Other");
    fs::create_dir_all(&other).unwrap();
    crate::runtime_config::projects::register(registry.as_std_path(), &other).unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app =
        configure_project_app(&current, Vec::new(), Arc::new(RecordingLauncher::default()));
    app.project_registry_path = Some(registry.clone().into_std_path_buf());
    app.project_loaded = false;
    assert!(app.start_project_registration(&tx));
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_loaded);
    assert!(!app.project_registry_refresh_pending);
    assert!(app.project_registry_warning.is_none());
    assert_eq!(
        app.project_snapshot[0].path,
        normalize_absolute_path(&current).unwrap()
    );
    assert!(app.project_snapshot[0].omitted);
    assert_eq!(
        app.project_snapshot[1].path,
        normalize_absolute_path(&other).unwrap()
    );
    assert!(!app.project_snapshot[1].omitted);
    let stored = crate::runtime_config::projects::load(registry.as_std_path()).unwrap();
    assert_eq!(
        stored,
        vec![
            normalize_absolute_path(&current).unwrap(),
            normalize_absolute_path(&other).unwrap(),
        ]
    );

    // Registration/read failures are nonfatal warnings and do not rewrite invalid
    // files. A subsequent valid file clears the warning on refresh.
    let (_broken_temp, broken_current) = temp_root();
    let broken_registry = home.join(".forgra/broken-projects.json");
    fs::create_dir_all(broken_registry.parent().unwrap()).unwrap();
    let invalid = r#"{"version": 99, "projects": []}"#;
    fs::write(&broken_registry, invalid).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = configure_project_app(
        &broken_current,
        Vec::new(),
        Arc::new(RecordingLauncher::default()),
    );
    app.project_registry_path = Some(broken_registry.clone().into_std_path_buf());
    app.project_loaded = false;
    app.start_project_registration(&tx);
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_loaded);
    assert!(
        app.project_registry_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("Project registry"))
    );
    assert_eq!(fs::read_to_string(&broken_registry).unwrap(), invalid);

    fs::write(
        &broken_registry,
        serde_json::json!({
            "version": 1,
            "projects": [{"path": normalize_absolute_path(&other).unwrap().as_str()}]
        })
        .to_string(),
    )
    .unwrap();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_registry_warning.is_none());
    assert!(app.project_snapshot.iter().any(|row| row.path == other));
}

#[test]
fn passive_non_git_startup_registers_its_folder() {
    let (_home_temp, home) = temp_root();
    let registry = home.join(".forgra/projects.json");
    let (_root_temp, root) = temp_root();
    let owner = TuiApp::new(root.clone()).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut passive = test_app(root.clone());
    assert!(!passive.owns_workspace());
    passive.project_registry_path = Some(registry.clone().into_std_path_buf());
    passive.project_loaded = false;
    assert!(passive.start_project_registration(&tx));
    let message = receive_message(&mut rx);
    passive.handle_tui_message_with_sender(message, &tx);
    assert!(passive.project_registry_warning.is_none());
    assert_eq!(
        crate::runtime_config::projects::load(registry.as_std_path()).unwrap(),
        vec![normalize_absolute_path(&root).unwrap()]
    );
    drop(owner);
}

#[test]
fn enter_and_row_click_launch_exact_stored_directory_with_fake_launcher() {
    let (_temp, root) = temp_root();
    let first = root.join("First Project");
    let second = root.join("Second Project");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let rows = vec![planet_walker_row(&first), planet_walker_row(&second)];
    let launcher = Arc::new(RecordingLauncher::default());
    let mut app = configure_project_app(&root, rows, launcher.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Enter);
    assert!(app.project_launch_pending.is_some());
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_picker.is_none());
    assert!(app.project_launch_pending.is_none());
    assert_eq!(launcher.calls(), vec![first.as_std_path().to_path_buf()]);
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("First Project"))
    );
    assert!(matches!(
        app.project_launch_outcome,
        Some(ProjectLaunchOutcome::Opened(_))
    ));

    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    type_query(&mut app, &tx, "Second");
    render_to_buffer(&mut app, 90, 16);
    let hit = app
        .layout
        .project_picker_row_hits
        .first()
        .copied()
        .expect("project row hit");
    assert_eq!(hit.area.y, app.layout.project_picker_area.unwrap().y + 1);
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert_eq!(
        launcher.calls(),
        vec![
            first.as_std_path().to_path_buf(),
            second.as_std_path().to_path_buf()
        ]
    );
    assert!(app.project_picker.is_none());
    assert!(
        app.status_message
            .as_deref()
            .is_some_and(|message| message.contains("Second Project"))
    );
}

#[test]
fn duplicate_activations_are_blocked_while_pending_and_pending_target_is_shown() {
    let (_temp, root) = temp_root();
    let other = root.join("Other");
    fs::create_dir_all(&other).unwrap();
    let launcher = BlockingLauncher::new();
    let mut app = configure_project_app(&root, vec![planet_walker_row(&other)], launcher.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Enter);
    assert!(launcher.wait_started());
    let pending = app.project_launch_pending.clone().expect("pending launch");
    assert_eq!(pending.path, other);
    press_key(&mut app, &tx, KeyCode::Enter);
    render_to_buffer(&mut app, 100, 16);
    let hit = app
        .layout
        .project_picker_row_hits
        .first()
        .copied()
        .expect("pending row hit");
    app.handle_mouse_event_with_channels(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hit.area.x,
            hit.area.y,
        ),
        &tx,
        &mpsc::unbounded_channel().0,
    )
    .unwrap();
    assert_eq!(*launcher.calls.lock().unwrap(), 1);
    let buffer = render_to_buffer(&mut app, 100, 16);
    let text = buffer_area_text(&buffer, app.layout.project_picker_area.unwrap());
    assert!(text.lines().last().unwrap().contains("opening Other"));
    assert!(text.contains(other.as_str()));
    launcher.release();
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_picker.is_none());
    assert!(!app.status_message.as_deref().unwrap_or_default().is_empty());
}

#[test]
fn mac_launch_permissions_are_visible_in_80_columns() {
    let denial = |launch| {
        #[cfg(windows)]
        let mut command = std::process::Command::new("cmd");
        #[cfg(windows)]
        command.args(["/d", "/c", "exit 7"]);
        #[cfg(unix)]
        let mut command = std::process::Command::new("/bin/sh");
        #[cfg(unix)]
        command.args(["-c", "exit 7"]);
        run_mac_launch(command, launch, Duration::from_secs(5))
            .unwrap_err()
            .to_string()
    };
    let terminal = denial(MacLaunch::Terminal);
    let finder = denial(MacLaunch::Finder);
    let (_temp, root) = temp_root();
    let mut app = test_app(root.clone());
    let (tx, _) = mpsc::unbounded_channel();
    let failed = || {
        TuiMessage::Project(TuiProjectMessage::LaunchFinished {
            target: ProjectLaunchTarget {
                name: "long project name ".repeat(5),
                path: root.clone(),
            },
            result: Err(terminal.clone()),
        })
    };

    let _guard = crate::tui::guarded_fs::forbid_io();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    app.handle_tui_message(failed());
    for _ in 0..2 {
        let buffer = render_to_buffer(&mut app, 80, 16);
        let text = buffer_area_text(&buffer, app.layout.project_picker_area.unwrap());
        let line = text.lines().last().unwrap();
        assert!(line.contains("Check Automation for Terminal"), "{line}");
    }
    press_key(&mut app, &tx, KeyCode::Esc);
    app.handle_tui_message(failed());
    let text = render_to_text(&mut app, 80, 16);
    assert!(text.lines().last().unwrap().contains("Check Automation"));

    app.handle_tui_message(TuiMessage::FolderOpened(Err(finder)));
    for _ in 0..2 {
        let text = render_to_text(&mut app, 80, 16);
        let line = text.lines().last().unwrap();
        assert!(line.contains("Check Files and Folders"), "{line}");
        assert!(line.contains("Finder") && line.contains('7'), "{line}");
    }
}

#[test]
fn launch_failure_keeps_picker_open_or_reports_error_when_closed() {
    let (_temp, root) = temp_root();
    let other = root.join("Other");
    fs::create_dir_all(&other).unwrap();
    let launcher = Arc::new(RecordingLauncher::failing("spawn failed"));
    let mut app = configure_project_app(&root, vec![planet_walker_row(&other)], launcher.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Enter);
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_picker.is_some());
    assert!(app.error_message.is_none());
    let buffer = render_to_buffer(&mut app, 100, 16);
    let text = buffer_area_text(&buffer, app.layout.project_picker_area.unwrap());
    assert!(
        text.lines()
            .last()
            .unwrap()
            .contains("Could not open Other")
    );
    assert!(text.contains("spawn failed"));

    // Closing the picker during the spawn still reports failure via error_message.
    let (_temp2, root2) = temp_root();
    let other2 = root2.join("Other2");
    fs::create_dir_all(&other2).unwrap();
    let mut app = configure_project_app(
        &root2,
        vec![planet_walker_row(&other2)],
        Arc::new(RecordingLauncher::failing("spawn failed again")),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Enter);
    press_key(&mut app, &tx, KeyCode::Esc);
    assert!(app.project_picker.is_none());
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(
        app.error_message
            .as_deref()
            .is_some_and(|error| error.contains("spawn failed again"))
    );
}

#[test]
fn launch_worker_revalidates_target_and_disabled_rows_do_not_spawn() {
    let (_temp, root) = temp_root();
    let missing = root.join("Gone");
    fs::create_dir_all(&missing).unwrap();
    let launcher = Arc::new(RecordingLauncher::default());
    let mut app = configure_project_app(&root, vec![planet_walker_row(&missing)], launcher.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    fs::remove_dir_all(&missing).unwrap();
    press_key(&mut app, &tx, KeyCode::Enter);
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_picker.is_some());
    assert!(launcher.calls().is_empty());
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("unavailable"));
    assert!(text.contains("not a folder") || text.contains("unavailable"));

    // A stale snapshot row that now belongs to the current workspace is rejected.
    let (_temp2, root2) = temp_root();
    init_git_repo(&root2);
    fs::write(root2.join("README.md"), "base\n").unwrap();
    commit_all(&root2, "initial");
    let current_child = root2.join("nested");
    fs::create_dir_all(&current_child).unwrap();
    let mut app = configure_project_app(
        &root2,
        vec![planet_walker_row(&current_child)],
        launcher.clone(),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    press_key(&mut app, &tx, KeyCode::Enter);
    let message = receive_message(&mut rx);
    app.handle_tui_message_with_sender(message, &tx);
    assert!(app.project_picker.is_some());
    assert!(launcher.calls().is_empty());
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("Could not open nested"));

    app.project_snapshot = vec![row(&root2.join("Missing"), false, Some("missing"))];
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("No available projects"));
    assert!(app.layout.project_picker_row_hits.is_empty());
    press_key(&mut app, &tx, KeyCode::Enter);
    assert!(app.project_launch_pending.is_none());
    assert!(app.project_picker.as_ref().unwrap().feedback.is_none());
}

#[test]
fn refresh_preserves_query_and_path_selection_and_clears_or_keeps_warning() {
    let (_temp, root) = temp_root();
    let alpha = root.join("Alpha");
    let beta = root.join("Beta");
    let gamma = root.join("Gamma");
    let new = root.join("New");
    let mut app = configure_project_app(
        &root,
        vec![
            planet_walker_row(&alpha),
            planet_walker_row(&beta),
            planet_walker_row(&gamma),
        ],
        Arc::new(RecordingLauncher::default()),
    );
    let (tx, _rx) = mpsc::unbounded_channel();
    app.open_project_picker(branch_picker_test_anchor(), &tx);
    type_query(&mut app, &tx, "a");
    assert_eq!(app.project_picker.as_ref().unwrap().query, "a");
    press_key(&mut app, &tx, KeyCode::Down);
    let selected_before = {
        let picker = app.project_picker.as_ref().unwrap();
        let matches = picker.matching_indices(&app.project_snapshot);
        app.project_snapshot[matches[picker.selected]].path.clone()
    };
    assert_eq!(selected_before, beta);

    app.project_generation = 5;
    let refreshed = vec![
        planet_walker_row(&new),
        planet_walker_row(&alpha),
        planet_walker_row(&beta),
        planet_walker_row(&gamma),
    ];
    app.handle_tui_message_with_sender(
        TuiMessage::Project(TuiProjectMessage::Refreshed {
            generation: 5,
            result: Ok(refreshed.clone()),
        }),
        &tx,
    );
    let picker = app.project_picker.as_ref().unwrap();
    assert_eq!(picker.query, "a");
    let matches = picker.matching_indices(&app.project_snapshot);
    assert_eq!(app.project_snapshot[matches[picker.selected]].path, beta);

    // Stale generations do not publish.
    app.project_generation = 6;
    app.handle_tui_message_with_sender(
        TuiMessage::Project(TuiProjectMessage::Refreshed {
            generation: 5,
            result: Ok(vec![planet_walker_row(&alpha)]),
        }),
        &tx,
    );
    assert_eq!(app.project_snapshot, refreshed);

    // Failed refresh keeps the last good rows and exposes a prominent warning.
    app.handle_tui_message_with_sender(
        TuiMessage::Project(TuiProjectMessage::Refreshed {
            generation: 6,
            result: Err("invalid projects.json".to_owned()),
        }),
        &tx,
    );
    assert_eq!(app.project_snapshot, refreshed);
    assert!(
        app.project_registry_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("invalid projects.json"))
    );
    let text = render_to_text(&mut app, 100, 16);
    assert!(text.contains("invalid projects.json"));
    assert!(text.contains("Beta"));

    // Successful refresh clears the warning, preserves the filter and selection,
    // and clamps when the selected path disappears.
    app.handle_tui_message_with_sender(
        TuiMessage::Project(TuiProjectMessage::Refreshed {
            generation: 6,
            result: Ok(vec![planet_walker_row(&alpha), planet_walker_row(&gamma)]),
        }),
        &tx,
    );
    assert!(app.project_registry_warning.is_none());
    let picker = app.project_picker.as_ref().unwrap();
    assert_eq!(picker.query, "a");
    let matches = picker.matching_indices(&app.project_snapshot);
    assert!(!matches.is_empty());
    assert!(picker.selected < matches.len());
}

#[test]
fn no_ui_thread_io_while_opening_filtering_navigating_rendering_and_clicking_launch() {
    let (_home_temp, home) = temp_root();
    let registry = home.join(".forgra/projects.json");
    let (_temp, root) = temp_root();
    let other = root.join("Other");
    fs::create_dir_all(&other).unwrap();
    let launcher = Arc::new(RecordingLauncher::default());
    let mut app = configure_project_app(&root, vec![planet_walker_row(&other)], launcher.clone());
    app.project_registry_path = Some(registry.clone().into_std_path_buf());
    app.project_loaded = true;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let anchor = branch_picker_test_anchor();
    let snapshot = std::mem::take(&mut app.project_snapshot);
    app.project_loaded = false;
    {
        let _guard = crate::tui::guarded_fs::forbid_io();
        app.open_project_picker(anchor, &tx);
        render_to_buffer(&mut app, 90, 16);
        type_query(&mut app, &tx, "x");
        render_to_buffer(&mut app, 90, 16);
        press_key(&mut app, &tx, KeyCode::Backspace);
        app.project_snapshot = snapshot;
        app.project_loaded = true;
        type_query(&mut app, &tx, "oth");
        press_key(&mut app, &tx, KeyCode::Backspace);
        press_key(&mut app, &tx, KeyCode::Down);
        press_key(&mut app, &tx, KeyCode::Up);
        render_to_buffer(&mut app, 90, 16);
        let hit = app
            .layout
            .project_picker_row_hits
            .first()
            .copied()
            .expect("project row hit");
        app.handle_mouse_event_with_channels(
            mouse(
                MouseEventKind::Down(MouseButton::Left),
                hit.area.x,
                hit.area.y,
            ),
            &tx,
            &mpsc::unbounded_channel().0,
        )
        .unwrap();
    }
    // Drain background work after the guard. The launch result must use the exact
    // stored directory.
    let mut saw_launch = false;
    let start = Instant::now();
    while Instant::now() - start < Duration::from_secs(5) {
        if let Ok(message) = rx.try_recv() {
            if matches!(
                message,
                TuiMessage::Project(TuiProjectMessage::LaunchFinished { .. })
            ) {
                saw_launch = true;
            }
            app.handle_tui_message_with_sender(message, &tx);
            if saw_launch && app.project_launch_pending.is_none() {
                break;
            }
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_launch);
    assert_eq!(launcher.calls(), vec![other.as_std_path().to_path_buf()]);
}
