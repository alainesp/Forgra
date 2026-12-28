use std::sync::Mutex;

use super::*;
use crate::tui::project_launcher::*;
use crate::tui::project_picker::*;

#[derive(Default)]
struct RecordingLauncher {
    calls: Mutex<Vec<PathBuf>>,
    failure: Option<String>,
}

impl RecordingLauncher {}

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
