use super::*;

const CATALOG: &str = r"use crate::support::*;

pub fn catalog(catalog: &Catalog, harness: u8, role: u8) -> u8 {
    picker_entries_for_models(harness, catalog.selectable_models_for_harness(harness, role))
}
";
const WORKFLOWS: &str = r"use crate::support::*;

impl Workflow {
    pub fn run(&self, step: u8, profile: u8) -> u8 {
        effective_profile_from_base(&self.model_catalog, step_harness_profile_role(step), profile)
    }
}
";
const UNFORMATTED: &str = "pub fn edited(   ){ }\n";

fn write(root: &Utf8Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn package(root: &Utf8Path, name: &str, lib: &str) {
    write(
        root,
        "Cargo.toml",
        &format!("[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2024'\n"),
    );
    write(root, "src/lib.rs", lib);
}

fn edit(files: &[(&str, &str)]) -> FakeAction {
    FakeAction::json_with_effects(
        json!({
            "summary": "Edited Rust source",
            "validation_summary": "Scheduled Checks",
            "changed_files": [],
            "file_line_stats": null,
            "patch_artifact": null
        }),
        files
            .iter()
            .map(|(path, contents)| FakeEffect::write_file((*path).into(), (*contents).into())),
    )
}

fn runner(actions: Vec<FakeAction>) -> TaskRunner {
    fake_builtin_runner(Arc::new(FakeHarnessAdapter::with_actions([
        (
            "plan".into(),
            vec![FakeAction::text("## Plan\n- Edit Rust".into())],
        ),
        ("implement".into(), actions),
        (
            "review".into(),
            vec![FakeAction::json(json!({"blockers": []}))],
        ),
        (
            "git".into(),
            vec![FakeAction::json(commit_message_value("Edit Rust"))],
        ),
    ])))
    .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()))
}

fn options(commands: &[&[&str]]) -> TaskOptions {
    options_with_automation(commands, [])
}

fn options_with_automation(
    commands: &[&[&str]],
    extra_automation: impl IntoIterator<Item = (&'static str, StepAutomationMode)>,
) -> TaskOptions {
    let commands = commands
        .iter()
        .map(|args| args.iter().map(|arg| (*arg).to_owned()).collect())
        .collect();
    let mut automation = BTreeMap::from([
        ("plan".to_owned(), StepAutomationMode::Automatic),
        ("review".to_owned(), StepAutomationMode::Automatic),
    ]);
    for (step, mode) in extra_automation {
        automation.insert(step.to_owned(), mode);
    }
    TaskOptions::with_run_check_commands([("checks".into(), commands)])
        .with_step_automation_overrides(automation)
}

fn transcript(store: &ArtifactStore) -> String {
    decoded_transcript_text(&fs::read_to_string(store.step_transcript_path("implement")).unwrap())
}

async fn run_formatter(worktree: &Utf8Path, cwd: &Utf8Path, args: &[&str]) -> String {
    let command = args.iter().map(|arg| (*arg).to_owned()).collect();
    let mut notes = Vec::new();
    super::super::rust_format::format_edited_files(
        worktree,
        cwd,
        None,
        &[command],
        Duration::from_secs(30),
        &ProjectCommandEnvironment::default(),
        &CancellationToken::new(),
        |note| {
            notes.push(note);
            Ok(())
        },
    )
    .await
    .unwrap();
    notes.join("\n")
}

#[tokio::test]
async fn absolute_manifest_uses_the_copy_and_ignored_rustfmt_config() {
    let (_temp, root) = temp_git_repo();
    let member = root.join("nested crate");
    package(&member, "fixture", "pub fn initial() {}\n");
    write(&root, ".gitignore", "rustfmt.toml\n");
    commit_all(&root, "Seed nested crate");
    write(&member, "rustfmt.toml", "max_width = 40\n");
    write(
        &member,
        "src/lib.rs",
        "pub fn demo() {\n    demo_call(first_arg, second_arg, third_arg, fourth_arg);\n}\n",
    );
    write(&member, "src/unreferenced.rs", UNFORMATTED);
    let manifest_arg = format!("--manifest-path={}", member.join("Cargo.toml"));
    let note = run_formatter(
        &root,
        &root,
        &[
            "cargo",
            "fmt",
            &manifest_arg,
            "--package=fixture",
            "--check",
        ],
    )
    .await;
    assert!(note.contains("updated 1"), "{note}");
    assert!(
        fs::read_to_string(member.join("src/lib.rs"))
            .unwrap()
            .contains("demo_call(\n")
    );
    assert_eq!(
        fs::read(member.join("src/unreferenced.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
}

#[tokio::test]
async fn ignored_modules_and_ancestor_config_are_inputs_to_formatting() {
    let (_temp, parent) = temp_utf8_dir();
    write(&parent, ".rustfmt.toml", "max_width = 40\n");
    let root = parent.join("repo");
    package(&root, "fixture", "pub fn initial() {}\n");
    crate::test_support::init_git_repo(&root);
    write(&root, ".gitignore", "src/generated.rs\ncustom.inc\n");
    commit_all(&root, "Seed crate");
    write(&root, "src/generated.rs", UNFORMATTED);
    write(&root, "custom.inc", UNFORMATTED);
    write(
        &root,
        "src/lib.rs",
        "mod generated;\n#[path = \"../custom.inc\"]\nmod custom;\npub fn demo() {\n    demo_call(first_arg, second_arg, third_arg, fourth_arg);\n}\n",
    );
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(note.contains("updated 1"), "{note}");
    assert!(
        fs::read_to_string(root.join("src/lib.rs"))
            .unwrap()
            .contains("demo_call(\n")
    );
    for file in ["src/generated.rs", "custom.inc"] {
        assert_eq!(fs::read(root.join(file)).unwrap(), UNFORMATTED.as_bytes());
    }
}

#[tokio::test]
async fn newline_only_differences_preserve_configured_line_endings() {
    for (style, original, expected) in [("Unix", "\r\n", "\n"), ("Windows", "\n", "\r\n")] {
        let (_temp, root) = temp_git_repo();
        package(&root, "fixture", "pub fn initial() {}\n");
        write(
            &root,
            "rustfmt.toml",
            &format!("newline_style = '{style}'\n"),
        );
        commit_all(&root, "Seed crate");
        let lines = ["mod other;", "pub fn edited() {}", ""];
        write(&root, "src/lib.rs", &lines.join(original));
        write(&root, "src/other.rs", UNFORMATTED);
        let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
        assert!(note.contains("updated 2"), "{note}");
        assert_eq!(
            fs::read(root.join("src/lib.rs")).unwrap(),
            lines.join(expected).as_bytes()
        );
        assert_eq!(
            fs::read(root.join("src/other.rs")).unwrap(),
            format!("pub fn edited() {{}}{expected}").as_bytes()
        );
    }
}

#[tokio::test]
async fn edited_files_with_automatic_newlines_match_rustfmt_file_output() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", "pub fn initial() {}\n");
    commit_all(&root, "Seed crate");
    let bytes = "\u{feff}mod other;\r\npub fn edited() {}\r\n";
    write(&root, "src/lib.rs", bytes);
    write(&root, "src/other.rs", UNFORMATTED);
    let (_reference_temp, reference) = temp_utf8_dir();
    package(&reference, "reference", bytes);
    write(&reference, "src/other.rs", UNFORMATTED);
    assert!(
        std::process::Command::new("cargo")
            .arg("fmt")
            .current_dir(&reference)
            .status()
            .unwrap()
            .success()
    );
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(note.contains("updated"), "{note}");
    for file in ["src/lib.rs", "src/other.rs"] {
        assert_eq!(
            fs::read(root.join(file)).unwrap(),
            fs::read(reference.join(file)).unwrap()
        );
    }
}

#[tokio::test]
async fn symlinked_crate_root_formats_the_edited_regular_file() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", "pub fn initial() {}\n");
    write(&root, "shared/lib.rs", "pub fn initial() {}\n");
    fs::remove_file(root.join("src/lib.rs")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../shared/lib.rs", root.join("src/lib.rs")).unwrap();
    #[cfg(windows)]
    if let Err(error) =
        std::os::windows::fs::symlink_file("../shared/lib.rs", root.join("src/lib.rs"))
    {
        if error.raw_os_error() == Some(1314) {
            return; // Creating a file symlink requires Developer Mode or the symlink privilege.
        }
        panic!("{error}");
    }
    commit_all(&root, "Seed linked crate root");
    write(
        &root,
        "shared/lib.rs",
        "mod sibling;\npub fn edited(   ){ }\n",
    );
    write(&root, "shared/sibling.rs", UNFORMATTED);
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(note.contains("updated 2"), "{note}");
    assert!(
        fs::symlink_metadata(root.join("src/lib.rs"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(root.join("shared/lib.rs")).unwrap(),
        "mod sibling;\npub fn edited() {}\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("shared/sibling.rs")).unwrap(),
        "pub fn edited() {}\n"
    );
}

#[tokio::test]
async fn all_rejects_an_already_formatted_external_path_dependency() {
    let (_temp, root) = temp_git_repo();
    let (_outside_temp, outside) = temp_utf8_dir();
    let clean = "pub fn external() {}\n";
    package(&outside, "outside", clean);
    package(&root, "fixture", "pub fn initial() {}\n");
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(root.join("Cargo.toml"))
            .unwrap(),
        "[dependencies]\noutside = {{ path = {} }}",
        serde_json::to_string(outside.as_str()).unwrap()
    )
    .unwrap();
    commit_all(&root, "Seed path dependency");
    write(&root, "src/lib.rs", UNFORMATTED);
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--all", "--check"]).await;
    assert!(note.contains("outside the source copy"), "{note}");
    assert_eq!(
        fs::read(root.join("src/lib.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
    assert_eq!(
        fs::read(outside.join("src/lib.rs")).unwrap(),
        clean.as_bytes()
    );
}

#[tokio::test]
async fn escaping_manifests_and_modules_leave_both_worktree_and_external_file_intact() {
    let (_temp, root) = temp_git_repo();
    let (_outside_temp, outside) = temp_utf8_dir();
    package(&outside, "outside", UNFORMATTED);
    package(&root, "fixture", "pub fn initial() {}\n");
    commit_all(&root, "Seed crate");
    let external = outside.join("src/lib.rs");
    let source = format!(
        "#[path = {:?}]\nmod outside;\n{UNFORMATTED}",
        external.as_str()
    );
    write(&root, "src/lib.rs", &source);
    let manifest = outside.join("Cargo.toml");
    for (args, reason) in [
        (
            vec![
                "cargo",
                "fmt",
                "--check",
                "--manifest-path",
                manifest.as_str(),
            ],
            "outside the task worktree",
        ),
        (vec!["cargo", "fmt", "--check"], "outside the source copy"),
    ] {
        let note = run_formatter(&root, &root, &args).await;
        assert!(note.contains(reason), "{note}");
        assert_eq!(
            fs::read(root.join("src/lib.rs")).unwrap(),
            source.as_bytes()
        );
        assert_eq!(fs::read(&external).unwrap(), UNFORMATTED.as_bytes());
    }
}

#[tokio::test]
async fn skips_formatter_when_no_regular_rust_file_is_added_or_edited() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", "pub fn initial() {}\n");
    commit_all(&root, "Seed crate");
    fs::remove_file(root.join("src/lib.rs")).unwrap();
    write(&root, "README.md", "edit\n");
    // The deleted crate root would cause a formatter invocation to fail.
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(note.contains("updated 0"), "{note}");
}

#[tokio::test]
async fn first_checks_pass_with_both_wrapped_calls_in_patch_and_stats() {
    let (_temp, target) = temp_git_repo();
    package(&target, "fixture", "pub mod catalog;\npub mod support;\n");
    write(
        &target,
        "src/support.rs",
        r"pub struct Catalog;

impl Catalog {
    pub fn selectable_models_for_harness(&self, harness: u8, role: u8) -> u8 {
        harness | role
    }
}

pub fn picker_entries_for_models(harness: u8, models: u8) -> u8 {
    harness | models
}

pub struct Workflow {
    pub model_catalog: Catalog,
}

pub fn step_harness_profile_role(step: u8) -> u8 {
    step
}

pub fn effective_profile_from_base(_: &Catalog, role: u8, profile: u8) -> u8 {
    role | profile
}
",
    );
    write(&target, "src/catalog.rs", "fn catalog() {}\n");
    commit_all(&target, "Seed crate");
    let runner = runner(vec![edit(&[
        (
            "src/lib.rs",
            "pub mod catalog;\npub mod support;\npub mod workflows;\n",
        ),
        ("src/catalog.rs", CATALOG),
        ("src/workflows.rs", WORKFLOWS),
    ])]);
    let result = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit calls"),
            1,
            TaskControl::default(),
            options_with_automation(
                &[&["cargo", "fmt", "--check"]],
                [("implement", StepAutomationMode::Automatic)],
            ),
        )
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, result.task_id).unwrap();
    assert_eq!(
        result.status,
        TaskStatus::Completed,
        "{:?}",
        store.read_metadata().unwrap().steps
    );
    let metadata = store.read_metadata().unwrap();
    assert_eq!(
        metadata
            .step_executions
            .iter()
            .filter(|e| e.step_id == "checks")
            .count(),
        1
    );
    assert_eq!(store.read_artifact("checks").unwrap()["passed"], true);
    let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
    assert!(patch.contains("+    picker_entries_for_models(\n+        harness,"));
    assert!(
        patch.contains("+        effective_profile_from_base(\n+            &self.model_catalog,")
    );
    let output = store.read_artifact("implement").unwrap();
    assert_eq!(output["file_line_stats"][2]["path"], "src/workflows.rs");
    assert_eq!(output["file_line_stats"][2]["added"], 11);
    assert!(transcript(&store).contains("updated 2"));
}

#[tokio::test]
async fn nested_manifest_and_package_format_only_edited_files_in_scope() {
    let (_temp, root) = temp_git_repo();
    let workspace = root.join("nested workspace");
    let member = workspace.join("app");
    const SIBLING: &str = "pub fn sibling(   ){ }\n";
    package(&member, "app", "mod sibling;\n");
    write(&member, "src/sibling.rs", SIBLING);
    package(&workspace.join("other"), "other", "pub fn other() {}\n");
    write(
        &workspace,
        "Cargo.toml",
        "[workspace]\nmembers = ['app', 'other']\nresolver = '3'\n",
    );
    commit_all(&root, "Seed workspace");
    let runner = runner(vec![edit(&[
        ("src/lib.rs", "mod sibling;\npub fn edited(   ){ }\n"),
        ("../other/src/lib.rs", UNFORMATTED),
    ])]);
    let result = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&member, "edit both packages"),
            1,
            TaskControl::default(),
            options_with_automation(
                &[&[
                    "cargo",
                    "fmt",
                    "--manifest-path",
                    "../Cargo.toml",
                    "-p",
                    "app",
                    "--",
                    "--check",
                ]],
                [
                    ("implement", StepAutomationMode::Automatic),
                    ("checks", StepAutomationMode::Manual),
                ],
            ),
        )
        .await
        .unwrap();
    let store = ArtifactStore::open(&root, result.task_id).unwrap();
    let metadata = store.read_metadata().unwrap();
    let worktree = metadata
        .step("implement")
        .unwrap()
        .worktree
        .as_ref()
        .unwrap();
    let app = worktree.join("nested workspace/app");
    assert_eq!(
        fs::read(app.join("src/sibling.rs")).unwrap(),
        fs::read(member.join("src/sibling.rs")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(worktree.join("nested workspace/other/src/lib.rs")).unwrap(),
        UNFORMATTED
    );
    assert!(
        fs::read_to_string(app.join("src/lib.rs"))
            .unwrap()
            .contains("pub fn edited() {}")
    );
    let checks = store.read_artifact("checks").unwrap();
    assert_eq!(checks["passed"], false);
    assert!(
        checks["commands"][0]["stdout"]
            .as_str()
            .unwrap()
            .contains("sibling.rs")
    );
    let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
    assert!(!patch.contains("src/sibling.rs"));
    assert!(patch.contains(UNFORMATTED.trim_end()));
}

#[tokio::test]
async fn skipped_unrecognized_and_legacy_saved_checks_preserve_original_edits() {
    let (_temp, target) = temp_git_repo();
    package(&target, "fixture", "pub fn initial() {}\n");
    commit_all(&target, "Seed crate");
    let fmt = options(&[&["cargo", "fmt", "--check"]]);
    for (skip_checks, legacy, opts) in [
        (true, false, fmt.clone()),
        (false, false, options(&[])),
        (
            false,
            false,
            options(&[&["cargo", "fmt", "--", "--check", "--config", "max_width=50"]]),
        ),
        (false, true, fmt),
    ] {
        let runner = runner(vec![edit(&[("src/lib.rs", UNFORMATTED)])]);
        let task = runner
            .prepare_start_with_options(
                "plan_implement_review",
                workflow_input(&target, "edit"),
                1,
                opts,
            )
            .unwrap();
        let store = ArtifactStore::open(&target, task.task_id).unwrap();
        if skip_checks {
            let mut metadata = store.read_metadata().unwrap();
            metadata
                .update_step("checks", StepTaskMetadata::mark_skipped)
                .unwrap();
            store.replace_metadata(&metadata).unwrap();
        }
        if legacy {
            let mut metadata = store.read_metadata().unwrap();
            let mut graph = serde_json::to_value(metadata.graph.take().unwrap()).unwrap();
            for step in graph["steps"].as_array_mut().unwrap() {
                step.as_object_mut()
                    .unwrap()
                    .remove("format_edited_rust_files");
            }
            metadata.graph = Some(serde_json::from_value(graph).unwrap());
            store.replace_metadata(&metadata).unwrap();
        }
        assert_eq!(
            runner.resume(&target, task.task_id).await.unwrap().status,
            TaskStatus::WaitingForUser
        );
        assert!(
            fs::read_to_string(store.patch_path("implement"))
                .unwrap()
                .contains(UNFORMATTED.trim_end())
        );
        assert!(!transcript(&store).contains("Rust formatting"));
    }
}

#[tokio::test]
async fn partial_formatter_failure_preserves_patch_then_rework_formats_both_edits() {
    let (_temp, target) = temp_git_repo();
    package(&target.join("older"), "older", "pub fn initial() {}\n");
    write(
        &target,
        "older/Cargo.toml",
        "[package]\nname = 'older'\nversion = '0.1.0'\nedition = '2018'\n",
    );
    package(&target.join("newer"), "newer", "pub fn initial() {}\n");
    write(
        &target,
        "Cargo.toml",
        "[workspace]\nmembers = ['older', 'newer']\nresolver = '3'\n",
    );
    commit_all(&target, "Seed crates");
    // cargo fmt emits the older edition's result before the newer edition's syntax error.
    let runner = runner(vec![
        edit(&[
            ("older/src/lib.rs", UNFORMATTED),
            ("newer/src/lib.rs", "pub fn broken(\n"),
        ]),
        edit(&[("newer/src/lib.rs", UNFORMATTED)]),
    ]);
    let task = runner
        .start_controlled_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            TaskControl::default(),
            options_with_automation(
                &[&["cargo", "fmt", "--all", "--check"]],
                [
                    ("implement", StepAutomationMode::Automatic),
                    ("checks", StepAutomationMode::Manual),
                ],
            ),
        )
        .await
        .unwrap();
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    assert!(transcript(&store).contains("cargo fmt failed"));
    assert_eq!(store.read_artifact("checks").unwrap()["passed"], false);
    assert!(
        fs::read_to_string(store.patch_path("implement"))
            .unwrap()
            .contains(UNFORMATTED.trim_end())
    );
    reject_plan_approval(&target, task.task_id, "checks", "Repair the syntax error").unwrap();
    runner.resume(&target, task.task_id).await.unwrap();
    assert!(transcript(&store).contains("updated 2"));
    assert_eq!(store.read_artifact("checks").unwrap()["passed"], true);
    assert_eq!(
        fs::read_to_string(store.patch_path("implement"))
            .unwrap()
            .matches("+pub fn edited() {}")
            .count(),
        2
    );
}

#[tokio::test]
async fn formatter_errors_timeouts_and_cancellation_discard_partial_writes() {
    let (_temp, target) = temp_git_repo();
    package(&target, "fixture", "pub fn initial() {}\n");
    commit_all(&target, "Seed crate");
    write(&target, "src/lib.rs", UNFORMATTED);
    let (_shim_temp, shim_dir) = temp_utf8_dir();
    #[cfg(windows)]
    let (name, script) = (
        "formatter.cmd",
        r#"@echo off
echo partial> "%~1"
echo started> "%~dp0started"
if exist "%~dp0fail" exit /b 23
powershell -NoProfile -Command "Start-Sleep -Seconds 60"
exit /b 1
"#,
    );
    #[cfg(unix)]
    let (name, script) = (
        "formatter.sh",
        r#"#!/bin/sh
echo partial > "$1"
echo started > "$(dirname "$0")/started"
[ -f "$(dirname "$0")/fail" ] && exit 23
exec sleep 60
"#,
    );
    write(&shim_dir, name, script);
    let shim = shim_dir.join(name);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = ProjectCommandEnvironment::for_test_variable("RUSTFMT", shim.into_string().into());
    let marker = shim_dir.join("started");
    let commands = [["cargo", "fmt", "--check"].map(str::to_owned).to_vec()];
    enum Finish {
        Cancel,
        Timeout,
        Fail,
    }
    for finish in [Finish::Cancel, Finish::Timeout, Finish::Fail] {
        if matches!(finish, Finish::Fail) {
            write(&shim_dir, "fail", "");
        }
        let cancel = CancellationToken::new();
        let mut notes = Vec::new();
        let timeout = Duration::from_secs(60);
        let run = async {
            let result = super::super::rust_format::format_edited_files(
                &target,
                &target,
                None,
                &commands,
                timeout,
                &env,
                &cancel,
                |note| {
                    notes.push(note);
                    Ok(())
                },
            )
            .await;
            (result, notes)
        };
        tokio::pin!(run);
        if !matches!(finish, Finish::Fail) {
            tokio::select! {
                ended = &mut run => panic!("formatter exited before the partial write: {ended:?}"),
                () = async { while !marker.is_file() { tokio::time::sleep(Duration::from_millis(10)).await; } } => {}
            }
            if matches!(finish, Finish::Cancel) {
                cancel.cancel();
            } else {
                tokio::time::pause();
                tokio::time::advance(timeout).await;
                tokio::time::resume();
            }
        }
        let (result, notes) = run.await;
        let expected_note = match finish {
            Finish::Cancel => {
                assert_eq!(result.unwrap_err().to_string(), USER_ABORT_ERROR);
                "cancelled"
            }
            Finish::Timeout => {
                result.unwrap();
                "timed out"
            }
            Finish::Fail => {
                result.unwrap();
                "cargo fmt failed"
            }
        };
        assert!(notes.last().unwrap().contains(expected_note), "{notes:?}");
        assert_eq!(
            fs::read(target.join("src/lib.rs")).unwrap(),
            UNFORMATTED.as_bytes()
        );
        let patch = GitRepo::diff_binary(&target).unwrap();
        assert!(patch.contains(UNFORMATTED.trim_end()));
        assert!(!patch.contains("partial"));
        fs::remove_file(&marker).unwrap();
    }
}

#[tokio::test]
async fn cancelling_implement_formatting_stops_before_patch_capture() {
    let (_temp, target) = temp_git_repo();
    package(&target, "fixture", "pub fn initial() {}\n");
    commit_all(&target, "Seed crate");
    let runner = runner(vec![edit(&[("src/lib.rs", UNFORMATTED)])]);
    let task = runner
        .prepare_start_with_options(
            "plan_implement_review",
            workflow_input(&target, "edit"),
            1,
            options(&[&["cargo", "fmt", "--check"]]),
        )
        .unwrap();
    let store = ArtifactStore::open(&target, task.task_id).unwrap();
    let cancel = CancellationToken::new();
    let control = TaskControl {
        cancellation_token: cancel.clone(),
        ..Default::default()
    };
    let run = runner.resume_controlled(&target, task.task_id, control);
    let (outcome, ()) = tokio::join!(run, async {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(execution) = store.latest_execution("implement")
                    && let Ok(text) = fs::read_to_string(execution.transcript_path())
                    && decoded_transcript_text(&text).contains("Preparing to format")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Implement started formatting");
        cancel.cancel();
    });
    assert_eq!(outcome.unwrap().status, TaskStatus::Stopped);
    let metadata = store.read_metadata().unwrap();
    let implement = metadata.step("implement").unwrap();
    let tree = implement.worktree.as_ref().unwrap();
    assert_eq!(
        fs::read(tree.join("src/lib.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
    assert!(implement.patch.is_none());
    assert_eq!(metadata.step("checks").unwrap().attempts, 0);
    assert!(transcript(&store).contains("Rust formatting cancelled"));
}

#[tokio::test]
async fn all_rejects_external_path_dependency_before_invoking_rustfmt() {
    let (_temp, root) = temp_git_repo();
    let (_outside_temp, outside) = temp_utf8_dir();
    let clean = "pub fn external() {}\n";
    package(&outside, "outside", clean);
    package(&root, "fixture", "pub fn initial() {}\n");
    package(&root.join("middle"), "middle", "pub fn middle() {}\n");
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = 'fixture'\nversion = '0.1.0'\nedition = '2024'\n[workspace]\nexclude = ['middle']\n[dependencies]\nmiddle = { path = 'middle' }\n",
    );
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(root.join("middle/Cargo.toml"))
            .unwrap(),
        "[dependencies]\noutside = {{ path = {}, optional = true }}",
        serde_json::to_string(outside.as_str()).unwrap()
    )
    .unwrap();
    commit_all(&root, "Seed path dependency");
    write(&root, "src/lib.rs", UNFORMATTED);

    let (_shim_temp, shim_dir) = temp_utf8_dir();
    #[cfg(windows)]
    let (name, script) = (
        "record_fmt.cmd",
        r#"@echo off
echo invoked> "%~dp0invoked"
exit /b 1
"#,
    );
    #[cfg(unix)]
    let (name, script) = (
        "record_fmt.sh",
        r#"#!/bin/sh
echo invoked > "$(dirname "$0")/invoked"
exit 1
"#,
    );
    write(&shim_dir, name, script);
    let shim = shim_dir.join(name);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let env = ProjectCommandEnvironment::for_test_variable("RUSTFMT", shim.into_string().into());
    let commands = [["cargo", "fmt", "--all", "--check"]
        .map(str::to_owned)
        .to_vec()];
    let mut notes = Vec::new();
    super::super::rust_format::format_edited_files(
        &root,
        &root,
        None,
        &commands,
        Duration::from_secs(30),
        &env,
        &CancellationToken::new(),
        |note| {
            notes.push(note);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(
        notes.last().unwrap().contains("outside the source copy"),
        "{notes:?}"
    );
    assert!(
        !shim_dir.join("invoked").exists(),
        "RUSTFMT must not run when Cargo selects an external path dependency"
    );
    assert_eq!(
        fs::read(outside.join("src/lib.rs")).unwrap(),
        clean.as_bytes()
    );
}

#[tokio::test]
async fn subtask_formatting_excludes_unmodified_inherited_parent_rust_files() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", "mod inherited;\npub fn initial() {}\n");
    write(&root, "src/inherited.rs", "pub fn inherited() {}\n");
    commit_all(&root, "Seed crate");

    // Simulate an earlier sibling modifying src/inherited.rs and adding src/sibling.rs (unformatted).
    write(&root, "src/inherited.rs", UNFORMATTED);
    write(&root, "src/sibling.rs", UNFORMATTED);
    let parent_patch_text = GitRepo::diff_binary(&root).unwrap();
    let (_patch_temp, patch_dir) = temp_utf8_dir();
    let parent_patch = patch_dir.join("parent.patch");
    fs::write(&parent_patch, &parent_patch_text).unwrap();

    // Child edits only README.md -> inherited Rust files must remain untouched.
    write(&root, "README.md", "child doc edit\n");
    let commands = [["cargo", "fmt", "--check"].map(str::to_owned).to_vec()];
    let mut notes = Vec::new();
    super::super::rust_format::format_edited_files(
        &root,
        &root,
        Some(&parent_patch),
        &commands,
        Duration::from_secs(30),
        &ProjectCommandEnvironment::default(),
        &CancellationToken::new(),
        |note| {
            notes.push(note);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(notes.last().unwrap().contains("updated 0"), "{notes:?}");
    assert_eq!(
        fs::read(root.join("src/inherited.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
    assert_eq!(
        fs::read(root.join("src/sibling.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );

    // Child now edits src/lib.rs -> only src/lib.rs is formatted, inherited files stay untouched.
    write(
        &root,
        "src/lib.rs",
        "mod inherited;\npub fn child(   ){ }\n",
    );
    let mut notes = Vec::new();
    super::super::rust_format::format_edited_files(
        &root,
        &root,
        Some(&parent_patch),
        &commands,
        Duration::from_secs(30),
        &ProjectCommandEnvironment::default(),
        &CancellationToken::new(),
        |note| {
            notes.push(note);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert!(notes.last().unwrap().contains("updated 1"), "{notes:?}");
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "mod inherited;\npub fn child() {}\n"
    );
    assert_eq!(
        fs::read(root.join("src/inherited.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
    assert_eq!(
        fs::read(root.join("src/sibling.rs")).unwrap(),
        UNFORMATTED.as_bytes()
    );
}

#[tokio::test]
async fn unrelated_dangling_and_external_symlinks_do_not_abort_formatting() {
    let (_temp, root) = temp_git_repo();
    let (_outside_temp, outside) = temp_utf8_dir();
    write(&outside, "python", "#!/bin/sh\n");
    package(&root, "fixture", "pub fn initial() {}\n");
    write(&root, ".gitignore", ".venv/\n");
    commit_all(&root, "Seed crate");
    fs::create_dir_all(root.join(".venv/bin")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("missing_target", root.join("dangling.link")).unwrap();
        std::os::unix::fs::symlink(outside.join("python"), root.join(".venv/bin/python")).unwrap();
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file("missing_target", root.join("dangling.link")).is_err()
        {
            return; // Creating symlinks on Windows requires Developer Mode or SeCreateSymbolicLinkPrivilege.
        }
        std::os::windows::fs::symlink_file(outside.join("python"), root.join(".venv/bin/python"))
            .unwrap();
    }
    write(&root, "src/lib.rs", UNFORMATTED);
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(note.contains("updated 1"), "{note}");
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "pub fn edited() {}\n"
    );
}

#[tokio::test]
async fn workspace_root_validates_non_default_member_targets() {
    let (_temp, root) = temp_git_repo();
    let (_outside_temp, outside) = temp_utf8_dir();
    write(&outside, "external.rs", "pub fn example() {}\n");
    for virtual_workspace in [false, true] {
        let workspace = root.join(if virtual_workspace {
            "virtual"
        } else {
            "package"
        });
        package(&workspace.join("default"), "default", UNFORMATTED);
        package(&workspace.join("other"), "other", UNFORMATTED);
        let workspace_table = "[workspace]\nmembers = ['default', 'other']\ndefault-members = ['default']\nresolver = '3'\n";
        if virtual_workspace {
            write(&workspace, "Cargo.toml", workspace_table);
        } else {
            package(&workspace, "root", UNFORMATTED);
            writeln!(
                fs::OpenOptions::new()
                    .append(true)
                    .open(workspace.join("Cargo.toml"))
                    .unwrap(),
                "{workspace_table}"
            )
            .unwrap();
        }
        writeln!(
            fs::OpenOptions::new()
                .append(true)
                .open(workspace.join("other/Cargo.toml"))
                .unwrap(),
            "[[example]]\nname = 'extra'\npath = {}",
            serde_json::to_string(outside.join("external.rs").as_str()).unwrap()
        )
        .unwrap();
        let note = run_formatter(&root, &workspace, &["cargo", "fmt", "--check"]).await;
        assert!(note.contains("outside the source copy"), "{note}");
        assert_eq!(
            fs::read_to_string(workspace.join("default/src/lib.rs")).unwrap(),
            UNFORMATTED
        );
        let note = run_formatter(
            &root,
            &workspace,
            &["cargo", "fmt", "-p", "default", "--check"],
        )
        .await;
        assert!(note.contains("updated 1"), "{note}");
    }
}

#[tokio::test]
async fn external_rustfmt_config_skips_formatting() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", UNFORMATTED);
    let (_outside_temp, outside) = temp_utf8_dir();
    write(&outside, "shared.toml", "max_width = 60\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("shared.toml"), root.join("rustfmt.toml")).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(outside.join("shared.toml"), root.join("rustfmt.toml"))
        .is_err()
    {
        return;
    }
    let note = run_formatter(&root, &root, &["cargo", "fmt", "--check"]).await;
    assert!(
        note.contains("cannot safely mirror formatter configuration"),
        "{note}"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        UNFORMATTED
    );
}

#[tokio::test]
async fn cancellation_while_recording_installed_formatter_edits_stops_task() {
    let (_temp, root) = temp_git_repo();
    package(&root, "fixture", UNFORMATTED);
    let cancel = CancellationToken::new();
    let result = super::super::rust_format::format_edited_files(
        &root,
        &root,
        None,
        &[["cargo", "fmt", "--check"].map(str::to_owned).to_vec()],
        Duration::from_secs(30),
        &ProjectCommandEnvironment::default(),
        &cancel,
        |note| {
            if note.contains("updated 1") {
                cancel.cancel();
            }
            Ok(())
        },
    )
    .await;
    assert_eq!(result.unwrap_err().to_string(), USER_ABORT_ERROR);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "pub fn edited() {}\n"
    );
}

#[tokio::test]
async fn parallel_subtask_formats_against_its_replayed_parent_patch() {
    for inherited in [false, true] {
        let (_temp, target) = temp_git_repo();
        package(&target, "fixture", "mod untouched;\n");
        write(&target, "src/untouched.rs", UNFORMATTED);
        commit_all(&target, "Seed untouched Rust file");
        let fake = Arc::new(FakeHarnessAdapter::with_actions([
            (
                "plan".into(),
                vec![FakeAction::json(plan_value("Plan for child"))],
            ),
            (
                "implement".into(),
                vec![edit(&[(
                    "src/lib.rs",
                    "mod untouched;\npub fn child(   ){ }\n",
                )])],
            ),
        ]));
        let runner = fake_builtin_runner(fake)
            .with_rate_limit_reader(Arc::new(ScriptedRateLimitReader::default()));
        let child = SubtaskSpec::new(
            "child",
            "plan_implement_review",
            workflow_input(&target, "child edit"),
        )
        .with_options(TaskOptions::with_run_check_commands([(
            "checks".into(),
            vec![["cargo", "fmt", "--check"].map(str::to_owned).to_vec()],
        )]));
        let group = runner
            .prepare_parallel_subtask_group("parent", target.clone(), vec![child.clone(), child])
            .unwrap();
        let parent = ArtifactStore::open(&target, group.parent.task_id).unwrap();
        if inherited {
            write(&target, "src/untouched.rs", "pub fn inherited(  ) { }\n");
            parent
                .write_final_patch(&GitRepo::diff_binary(&target).unwrap())
                .unwrap();
        }
        write(&target, "src/untouched.rs", "pub fn later_sibling() {}\n");
        let sibling_patch = GitRepo::diff_binary(&target).unwrap();
        write(&target, "src/untouched.rs", UNFORMATTED);
        let id = group.children[0].task_id;
        let plan = runner.resume(&target, id).await.unwrap();
        assert_eq!(plan.status, TaskStatus::WaitingForUser);
        parent.write_final_patch(&sibling_patch).unwrap();
        accept_plan_approval(&target, id, "plan").unwrap();
        let implement = runner.resume(&target, id).await.unwrap();
        assert_eq!(implement.status, TaskStatus::WaitingForUser);
        let store = ArtifactStore::open(&target, id).unwrap();
        let patch = fs::read_to_string(store.patch_path("implement")).unwrap();
        assert!(patch.contains("+pub fn child() {}"), "{patch}");
        if inherited {
            assert!(patch.contains("+pub fn inherited(  ) { }"), "{patch}");
        } else {
            assert!(!patch.contains("untouched.rs"), "{patch}");
        }
    }
}
