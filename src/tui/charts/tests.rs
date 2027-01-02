use super::*;
use crate::artifacts::{HarnessInvocationStatus, StepHarnessInvocationSummary, StepStatus};
use crate::github::{GitHubRepo, GitHubTaskSource};
use crate::test_support::{commit_all, init_git_repo, temp_utf8_dir};
use crate::workflows::types::{HarnessRole, StepMode};

fn recent_task(
    root: &Utf8Path,
    workflow_id: &str,
    status: TaskStatus,
    created_at: OffsetDateTime,
    steps: Vec<crate::artifacts::StepTaskMetadata>,
) -> RecentTask {
    let mut metadata =
        TaskMetadata::new(workflow_id, root.to_path_buf(), None, TaskKind::Workflow, 1);
    metadata.status = status;
    metadata.created_at = created_at;
    metadata.updated_at = created_at;
    metadata.steps = steps;
    let task_dir = task_root(root, metadata.id);
    fs::create_dir_all(&task_dir).unwrap();
    RecentTask { metadata, task_dir }
}

fn step(
    id: &str,
    harness: HarnessKind,
    model: &str,
    usage: StepUsageMetrics,
    elapsed_ms: u64,
) -> crate::artifacts::StepTaskMetadata {
    step_with_role(
        id,
        harness,
        model,
        usage,
        elapsed_ms,
        Some(HarnessRole::WorkflowImplement),
    )
}

fn step_with_role(
    id: &str,
    harness: HarnessKind,
    model: &str,
    usage: StepUsageMetrics,
    elapsed_ms: u64,
    role: Option<HarnessRole>,
) -> crate::artifacts::StepTaskMetadata {
    crate::artifacts::StepTaskMetadata {
        id: id.to_owned(),
        harness: Some(harness),
        mode: StepMode::ReadOnly,
        status: StepStatus::Completed,
        attempts: 1,
        worktree: None,
        artifact: None,
        patch: None,
        pending_question: None,
        auxiliary_artifacts: Vec::new(),
        warnings: Vec::new(),
        latest_harness_invocation: Some(StepHarnessInvocationSummary {
            step_id: id.to_owned(),
            invocation_index: 1,
            attempt: 1,
            harness,
            role,
            mode: StepMode::ReadOnly,
            status: HarnessInvocationStatus::Completed,
            requested_model: Some(model.to_owned()),
            requested_effort: None,
            requested_service_tier: None,
            actual_model: Some(model.to_owned()),
            actual_effort: None,
            actual_service_tier: None,
            actual_provider: None,
            actual_thread_id: None,
            actual_turn_id: None,
            actual_codex_process_key: None,
            actual_codex_process_cwd: None,
            actual_codex_process_pid: None,
            actual_codex_pool_instance_id: None,
            started_at: OffsetDateTime::UNIX_EPOCH,
            completed_at: Some(OffsetDateTime::UNIX_EPOCH),
            usage,
            request_usage: Vec::new(),
        }),
        usage,
        request_usage: Vec::new(),
        eta_threshold_reached: false,
        explanation_usage: Vec::new(),
        retry_state: Default::default(),
        error: None,
        accumulated_elapsed_ms: elapsed_ms,
        started_at: None,
        completed_at: None,
    }
}

fn github_source(labels: &[&str], original_labels: &[&str]) -> GitHubTaskSource {
    GitHubTaskSource {
        repo: GitHubRepo {
            owner: "owner".to_owned(),
            name: "repo".to_owned(),
        },
        issue_id: 1,
        issue_number: 1,
        issue_url: "https://github.com/owner/repo/issues/1".to_owned(),
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        original_labels: original_labels
            .iter()
            .map(|label| (*label).to_owned())
            .collect(),
        label_colors: Default::default(),
    }
}

#[test]
fn displayed_token_total_does_not_double_count_cached_input() {
    let usage = StepUsageMetrics {
        tokens_read: 1_000,
        tokens_written: 250,
        tokens_cached: 400,
        ..StepUsageMetrics::default()
    };

    assert_eq!(uncached_read_tokens(usage), 600);
    assert_eq!(display_token_total(usage), 1_250);
}

#[test]
fn token_mix_values_use_uncached_read_written_and_cached() {
    let usage = StepUsageMetrics {
        tokens_read: 1_000,
        tokens_written: 250,
        tokens_cached: 400,
        ..StepUsageMetrics::default()
    };

    assert_eq!(
        presentation::token_mix(&ChartsTotals {
            usage,
            ..Default::default()
        }),
        "Uncached input 600   Cached input 400   Cache writes 0   Output 250"
    );
}

#[test]
fn quality_rate_formatters_show_na_without_source_loc() {
    assert_eq!(
        format_defect_density(2, SourceLocStatus::Unavailable),
        "n/a  defects 2"
    );
    assert_eq!(
        format_defect_density(2, SourceLocStatus::Available(0)),
        "n/a  defects 2"
    );
    assert_eq!(
        format_code_churn_rate(
            ChartLocStats {
                added: 1,
                modified: 1,
                deleted: 1,
            },
            SourceLocStatus::Unavailable,
        ),
        "n/a"
    );
    assert_eq!(
        format_code_churn_rate(ChartLocStats::default(), SourceLocStatus::Available(0)),
        "n/a"
    );
}

#[test]
fn quality_rate_formatters_compute_density_and_churn_rate() {
    assert_eq!(
        format_defect_density(3, SourceLocStatus::Available(1_500)),
        "2.00 / 1K LOC  defects 3"
    );
    assert_eq!(
        format_code_churn_rate(
            ChartLocStats {
                added: 10,
                modified: 5,
                deleted: 1,
            },
            SourceLocStatus::Available(200),
        ),
        "8.00%"
    );
    assert_eq!(
        format_code_churn_rate(ChartLocStats::default(), SourceLocStatus::Available(200)),
        "0.00%"
    );
}

#[test]
fn cost_histogram_uses_nice_linear_buckets_and_sums_totals() {
    let histogram = build_task_cost_histogram(&[
        task_row_with_cost(0.25),
        task_row_with_cost(2.50),
        task_row_with_cost(2.75),
        task_row_with_cost(15.00),
    ]);

    assert_eq!(histogram.no_known_cost_count, 0);
    assert_eq!(histogram.max_count, 2);
    assert_eq!(histogram.buckets.len(), RUN_COST_HISTOGRAM_BUCKETS);
    assert_bucket_bounds(&histogram.buckets[0], 0.0, 2.5);
    assert_bucket_bounds(&histogram.buckets[5], 12.5, 15.0);
    assert_eq!(bucket_counts(&histogram), [1, 2, 0, 0, 0, 1]);
    assert_cost_close(histogram.buckets[1].total_cost_usd, 5.25);
    assert_cost_close(histogram.buckets[5].total_cost_usd, 15.00);
}

#[test]
fn cost_histogram_counts_zero_and_unknown_cost_tasks_separately() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let known = recent_task(
        &root,
        "known",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "known",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 100_000,
                ..StepUsageMetrics::default()
            },
            0,
        )],
    );
    let known_high = recent_task(
        &root,
        "known-high",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "known-high",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            0,
        )],
    );
    let zero = recent_task(
        &root,
        "zero",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "zero",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    let unknown = recent_task(
        &root,
        "unknown",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "unknown",
            HarnessKind::Codex,
            "future-model",
            StepUsageMetrics {
                tokens_read: 2_000,
                ..StepUsageMetrics::default()
            },
            0,
        )],
    );
    let aggregate = aggregate_charts_for_test(
        &[known, known_high, zero, unknown],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::UNIX_EPOCH,
    );

    assert_eq!(aggregate.tasks.len(), 4);
    assert_eq!(aggregate.cost_histogram.no_known_cost_count, 2);
    assert_eq!(
        aggregate
            .cost_histogram
            .buckets
            .iter()
            .map(|bucket| bucket.count)
            .sum::<usize>(),
        2
    );
    assert_eq!(aggregate.cost_histogram.buckets[0].count, 1);
}

#[test]
fn source_loc_counts_tracked_and_git_visible_untracked_source() {
    let (_temp, root) = temp_utf8_dir();
    init_git_repo(&root);
    write_test_file(
        &root,
        "src/lib.rs",
        "fn tracked() {}\nfn tracked_two() {}\n",
    );
    commit_all(&root, "tracked source");
    write_test_file(
        &root,
        "examples/demo.ts",
        "export const a = 1;\nexport const b = 2;\nexport const c = 3;\n",
    );

    assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(5));
}

#[test]
fn source_loc_excludes_ignored_runtime_build_lock_and_non_source_files() {
    let (_temp, root) = temp_utf8_dir();
    init_git_repo(&root);
    write_test_file(&root, "src/lib.rs", "fn included() {}\n");
    write_test_file(&root, ".gitignore", "ignored.rs\n");
    commit_all(&root, "tracked source");
    write_test_file(&root, "ignored.rs", "fn ignored() {}\n");
    write_test_file(&root, ".forgra/runtime.rs", "fn runtime() {}\n");
    write_test_file(&root, "target/generated.rs", "fn target() {}\n");
    write_test_file(&root, "node_modules/pkg/index.js", "console.log('skip');\n");
    write_test_file(&root, "build/output.rs", "fn build_output() {}\n");
    write_test_file(&root, "Cargo.lock", "[[package]]\nname = \"skip\"\n");
    write_test_file(&root, "package-lock.json", "{}\n");
    write_test_file(&root, "pnpm-lock.yaml", "lockfileVersion: 9\n");
    write_test_file(&root, "yarn.lock", "# yarn lockfile\n");
    write_test_file(&root, "bun.lock", "skip\n");
    write_test_file(&root, "notes.txt", "plain text should not count\n");

    assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(1));
}

#[test]
fn source_loc_skips_nul_containing_candidate_files() {
    let (_temp, root) = temp_utf8_dir();
    init_git_repo(&root);
    write_test_file(&root, "src/lib.rs", "fn included() {}\n");
    commit_all(&root, "tracked source");
    write_test_file(&root, "src/generated.rs", b"fn skipped() {}\0\n");

    assert_eq!(count_source_loc(&root, &CancellationToken::new()), Some(1));
}

#[test]
fn source_loc_is_unavailable_when_git_listing_fails() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();

    assert_eq!(count_source_loc(&root, &CancellationToken::new()), None);
}

#[test]
fn charts_state_caches_source_loc_for_session() {
    let (_temp, root) = temp_utf8_dir();
    init_git_repo(&root);
    write_test_file(&root, "src/lib.rs", "fn included() {}\n");
    commit_all(&root, "tracked source");
    let mut state = ChartsState::default();

    assert_eq!(
        state.cached_source_loc(&root),
        SourceLocStatus::Available(1)
    );
    state.filters.time = ChartsTimeFilter::All;
    write_test_file(&root, "src/other.rs", "fn later() {}\nfn later_two() {}\n");

    assert_eq!(
        state.cached_source_loc(&root),
        SourceLocStatus::Available(1)
    );
}

#[test]
fn unchanged_task_is_repriced_at_the_ultrafast_boundary() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
    let boundary = time::macros::datetime!(2027-03-01 08:00 UTC);
    let usage = StepUsageMetrics {
        tokens_read: 100_000,
        ..Default::default()
    };
    let mut step = step("plan", HarnessKind::Codex, "gpt-6.2-sol", usage, 0);
    step.latest_harness_invocation
        .as_mut()
        .unwrap()
        .actual_service_tier = Some("ultrafast".to_owned());
    let tasks = [recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        boundary - time::Duration::DAY,
        vec![step],
    )];
    write_json(task_metadata_path(&tasks[0].task_dir), &tasks[0].metadata).unwrap();
    let mut snapshot = TaskDashboardSnapshot::default();
    let mut charts = ChartsState::default();
    for (time, expected) in [(boundary - time::Duration::SECOND, 0.6), (boundary, 1.2)] {
        snapshot = load_task_dashboard_snapshot(
            &root,
            snapshot.recent_cache,
            snapshot.audit_cache,
            vec![],
            PricingPeriod::at(time),
        )
        .unwrap();
        assert_eq!(
            snapshot.dashboard[&tasks[0].metadata.id].cost.known_usd,
            expected
        );
        charts.refresh_task_data(&snapshot.tasks, time);
        assert_eq!(
            charts.cached_aggregation().unwrap().totals.known_cost_usd,
            expected
        );
    }
}

#[test]
fn chart_loc_cache_invalidates_on_patch_signature_change() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "implement",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    let mut charts = ChartsState::from_filters(ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    });

    write_chart_patch(&run, &added_lines_patch(3));
    reset_chart_loc_load_count();
    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);
    assert_eq!(
        charts.cached_aggregation().unwrap().totals.loc,
        ChartLocStats {
            added: 3,
            modified: 0,
            deleted: 0,
        }
    );

    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);

    write_chart_patch(&run, &added_lines_patch(8));
    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 2);
    assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 8);
}

#[test]
fn chart_loc_cache_invalidates_on_artifact_fallback_signature_change() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let mut run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "implement",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    run.metadata.steps[0].artifact = Some("artifacts/implement.json".to_owned());
    let mut charts = ChartsState::from_filters(ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    });

    write_implementation_artifact(&run, 2, 0, 0);
    reset_chart_loc_load_count();
    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);
    assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 2);

    write_implementation_artifact(&run, 123, 0, 0);
    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 2);
    assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 123);
}

#[test]
fn chart_filter_changes_recompute_aggregate_without_reloading_loc() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf-a",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "implement",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    write_chart_patch(&run, &added_lines_patch(5));
    let mut charts = ChartsState::from_filters(ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    });

    reset_chart_loc_load_count();
    charts.refresh_task_data(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);
    assert_eq!(charts.cached_aggregation().unwrap().tasks.len(), 1);

    charts.filters.workflows.insert("wf-b".to_owned());
    charts.refresh_filters(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);
    assert!(charts.cached_aggregation().unwrap().tasks.is_empty());

    charts.filters.workflows.clear();
    charts.refresh_filters(std::slice::from_ref(&run), OffsetDateTime::UNIX_EPOCH);
    assert_eq!(chart_loc_load_count(), 1);
    assert_eq!(charts.cached_aggregation().unwrap().totals.loc.total(), 5);
}

#[test]
fn step_cost_time_sort_orders_by_cost_time_then_step_id() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let priced_usage = |tokens_read| StepUsageMetrics {
        tokens_read,
        ..StepUsageMetrics::default()
    };
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![
            step_with_role(
                "omega",
                HarnessKind::Codex,
                "gpt-5.5",
                priced_usage(4_000_000),
                100_000,
                None,
            ),
            step_with_role(
                "review",
                HarnessKind::Codex,
                "gpt-5.5",
                priced_usage(1_000),
                1_000,
                None,
            ),
            step_with_role(
                "alpha",
                HarnessKind::Codex,
                "gpt-5.5",
                priced_usage(5_000_000),
                1_000,
                None,
            ),
            step_with_role(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                priced_usage(1_000),
                1_000,
                Some(HarnessRole::WorkflowImplement),
            ),
            step_with_role(
                "plan",
                HarnessKind::Codex,
                "gpt-5.5",
                priced_usage(1_000),
                1_000,
                None,
            ),
        ],
    );

    let aggregate = aggregate_charts_for_test(
        &[run],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::UNIX_EPOCH,
    );
    let visible_ids = aggregate
        .step_cost_time
        .iter()
        .map(|step| step.step_id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        visible_ids,
        ["alpha", "omega", "implement", "plan", "review"]
    );
}

#[test]
fn step_cost_time_elapsed_uses_completed_step_timestamps() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let mut plan = step_with_role(
        "plan",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics::default(),
        0,
        Some(HarnessRole::WorkflowPlan),
    );
    plan.started_at = Some(OffsetDateTime::UNIX_EPOCH);
    plan.completed_at = Some(OffsetDateTime::UNIX_EPOCH + time::Duration::milliseconds(1_500));
    let mut review = step_with_role(
        "review",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics::default(),
        0,
        Some(HarnessRole::WorkflowReview),
    );
    review.started_at = Some(OffsetDateTime::UNIX_EPOCH);
    review.completed_at = Some(OffsetDateTime::UNIX_EPOCH + time::Duration::milliseconds(2_500));
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![plan, review],
    );

    let aggregate = aggregate_charts_for_test(
        &[run],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(4),
    );

    assert_eq!(aggregate.totals.elapsed_ms, 4_000);
    assert_eq!(aggregate.step_cost_time[0].step_id, "review");
    assert_eq!(aggregate.step_cost_time[0].metrics.elapsed_ms, 2_500);
    assert_eq!(aggregate.step_cost_time[1].step_id, "plan");
    assert_eq!(aggregate.step_cost_time[1].metrics.elapsed_ms, 1_500);
}

#[test]
fn unified_diff_loc_pairs_added_and_deleted_lines_as_modified() {
    let patch = "\
diff --git a/a.txt b/a.txt
@@ -1,4 +1,5 @@
 context
-old one
-old two
+new one
+new two
+new three
 context
@@ -9,2 +10,1 @@
-removed
 context
";
    let stats = parse_unified_diff_loc(patch.as_bytes()).unwrap();

    assert_eq!(
        stats,
        ChartLocStats {
            added: 1,
            modified: 2,
            deleted: 1,
        }
    );
}

#[test]
fn non_utf8_final_patch_loc_stats_use_raw_bytes() {
    let patch = b"diff --git a/legacy.txt b/legacy.txt\r\n\
        --- a/legacy.txt\r\n\
        +++ b/legacy.txt\r\n\
        @@ -1,2 +1,3 @@\r\n\
        -old \xa9\r\n\
        +new \xab\r\n\
        +more \xbb\r\n\
         context\r\n";
    assert_eq!(
        parse_unified_diff_loc(patch),
        Some(ChartLocStats {
            added: 1,
            modified: 1,
            deleted: 0,
        })
    );
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        Vec::new(),
    );
    fs::write(run.task_dir.join("final.patch"), patch).unwrap();
    assert_eq!(
        task_loc_stats(&run, &CancellationToken::new()),
        Some(ChartLocStats {
            added: 1,
            modified: 1,
            deleted: 0,
        })
    );
}

#[test]
fn binary_or_unavailable_patch_has_no_loc_stats() {
    assert_eq!(
        parse_unified_diff_loc(b"diff --git a/a.bin b/a.bin\nBinary files differ\n"),
        None
    );
}

#[test]
fn implementation_artifact_stats_are_fallback_loc_source() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let mut run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "implement",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    run.metadata.steps[0].artifact = Some("artifacts/implement.json".to_owned());
    fs::create_dir_all(run.task_dir.join("artifacts")).unwrap();
    write_json(
        run.task_dir.join("artifacts/implement.json"),
        &ImplementationResult {
            summary: "implemented change".to_owned(),
            validation_summary: "not run".to_owned(),
            changed_files: vec!["src/lib.rs".to_owned()],
            file_line_stats: Some(vec![crate::workflows::types::ImplementationFileLineStats {
                path: "src/lib.rs".to_owned(),
                deleted: 2,
                added: 5,
                modified: 3,
            }]),
            patch_artifact: None,
        },
    )
    .unwrap();

    assert_eq!(
        task_loc_stats(&run, &CancellationToken::new()),
        Some(ChartLocStats {
            added: 5,
            modified: 3,
            deleted: 2,
        })
    );
}

#[test]
fn charts_exclude_refactor_and_use_active_implementation_fallback() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let mut run = recent_task(
        &root,
        "plan_implement_review",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![
            step(
                "implement",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            ),
            step(
                "rework-1",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            ),
            step(
                "refactor",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics::default(),
                0,
            ),
        ],
    );
    let write_artifact =
        |run: &mut RecentTask, step_index: usize, artifact: &str, added, modified, deleted| {
            run.metadata.steps[step_index].artifact = Some(artifact.to_owned());
            let path = run.task_dir.join(artifact);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            write_json(
                path,
                &ImplementationResult {
                    summary: "changed".to_owned(),
                    validation_summary: "checked".to_owned(),
                    changed_files: vec!["src/lib.rs".to_owned()],
                    file_line_stats: Some(vec![
                        crate::workflows::types::ImplementationFileLineStats {
                            path: "src/lib.rs".to_owned(),
                            deleted,
                            added,
                            modified,
                        },
                    ]),
                    patch_artifact: None,
                },
            )
            .unwrap();
        };
    write_artifact(&mut run, 0, "artifacts/implement.json", 100, 5, 10);
    run.metadata.steps[1].retry_state.rework = Some(crate::artifacts::ReworkOrigin {
        trigger: crate::artifacts::ReworkTrigger::Review,
        execution: 1,
    });
    write_artifact(&mut run, 1, "artifacts/rework-1.json", 40, 2, 4);
    write_artifact(&mut run, 2, "artifacts/refactor.json", 7, 1, 3);

    assert_eq!(
        fallback_implementation_loc_stats(&run, &CancellationToken::new()),
        Some(ChartLocStats {
            added: 40,
            modified: 2,
            deleted: 4,
        }),
        "active numbered Rework supplies fallback LOC; Refactor is excluded"
    );
    write_chart_patch(&run, &added_lines_patch(3));
    assert_eq!(
        task_loc_stats(&run, &CancellationToken::new()),
        Some(ChartLocStats {
            added: 3,
            modified: 0,
            deleted: 0,
        }),
        "usable root final.patch takes precedence"
    );
    fs::remove_file(run.task_dir.join("final.patch")).unwrap();
    assert_eq!(
        task_loc_stats(&run, &CancellationToken::new()),
        Some(ChartLocStats {
            added: 40,
            modified: 2,
            deleted: 4,
        })
    );
    assert_eq!(
        fallback_implementation_loc_stats(&run, &CancellationToken::new().child_token()),
        Some(ChartLocStats {
            added: 40,
            modified: 2,
            deleted: 4,
        })
    );
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(fallback_implementation_loc_stats(&run, &cancelled), None);

    let mut refactor_only = recent_task(
        &root,
        "plan_implement_review",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "refactor",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics::default(),
            0,
        )],
    );
    write_artifact(
        &mut refactor_only,
        0,
        "artifacts/refactor-only.json",
        9,
        0,
        0,
    );
    assert_eq!(
        fallback_implementation_loc_stats(&refactor_only, &CancellationToken::new()),
        None,
        "Refactor alone supplies no fallback LOC"
    );
}

#[test]
fn aggregation_reports_cost_per_1k_changed_loc() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "implement",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            0,
        )],
    );
    write_chart_patch(&run, &added_lines_patch(500));
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    };

    let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

    assert!(aggregate.totals.known_cost_usd > 0.0);
    assert_eq!(aggregate.totals.loc.total(), 500);
    assert!(
        (aggregate.totals.cost_per_1k_loc_usd - (aggregate.totals.known_cost_usd * 2.0)).abs()
            < 0.000_000_1
    );
}

#[test]
fn aggregation_respects_rolling_window_and_run_filters() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
    let recent = recent_task(
        &root,
        "wf-a",
        TaskStatus::Completed,
        now - time::Duration::days(2),
        vec![step(
            "plan",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            1_000,
        )],
    );
    let old = recent_task(
        &root,
        "wf-b",
        TaskStatus::Failed,
        now - time::Duration::days(10),
        vec![step(
            "plan",
            HarnessKind::Codex,
            "gpt-5.5",
            StepUsageMetrics {
                tokens_read: 1_000_000,
                ..StepUsageMetrics::default()
            },
            1_000,
        )],
    );

    let aggregate = aggregate_charts_for_test(&[recent, old], &ChartsFilterState::default(), now);

    assert_eq!(aggregate.tasks.len(), 1);
    assert_eq!(aggregate.tasks[0].workflow_id, "wf-a");
    assert_eq!(aggregate.totals.usage.tokens_read, 1_000_000);
}

#[test]
fn defect_labels_match_exact_case_insensitive_across_run_and_github_sources() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let mut task_labels = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            Default::default(),
            1,
        )],
    );
    task_labels.metadata.labels = vec!["Bug".to_owned(), "defect".to_owned()];
    let mut github_labels = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            Default::default(),
            1,
        )],
    );
    github_labels.metadata.github_source = Some(github_source(&["DEFECT"], &[]));
    let mut github_original_labels = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            Default::default(),
            1,
        )],
    );
    github_original_labels.metadata.github_source = Some(github_source(&[], &["bug"]));
    let mut non_exact = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            Default::default(),
            1,
        )],
    );
    non_exact.metadata.labels = vec!["bugfix".to_owned(), "defects".to_owned(), "#bug".to_owned()];
    let mut non_workflow = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![step(
            "review",
            HarnessKind::Codex,
            "gpt-5.5",
            Default::default(),
            1,
        )],
    );
    non_workflow.metadata.kind = TaskKind::SubtaskGroup {
        title: "group".to_owned(),
    };
    non_workflow.metadata.labels = vec!["bug".to_owned()];

    let aggregate = aggregate_charts_for_test(
        &[
            task_labels,
            github_labels,
            github_original_labels,
            non_exact,
            non_workflow,
        ],
        &ChartsFilterState {
            time: ChartsTimeFilter::All,
            ..ChartsFilterState::default()
        },
        OffsetDateTime::UNIX_EPOCH,
    );

    assert_eq!(aggregate.defect_count, 3);
    assert_eq!(aggregate.tasks.len(), 4);
}

#[test]
fn defects_require_matching_activity() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100);
    let mut matching = recent_task(
        &root,
        "wf-a",
        TaskStatus::Completed,
        now - time::Duration::days(2),
        vec![step(
            "implement",
            HarnessKind::Antigravity,
            "claude-sonnet-5-5",
            StepUsageMetrics {
                tokens_read: 1_000,
                ..StepUsageMetrics::default()
            },
            1_000,
        )],
    );
    matching.metadata.labels = vec!["bug".to_owned()];
    let mut old = recent_task(
        &root,
        "wf-a",
        TaskStatus::Completed,
        now - time::Duration::days(10),
        Vec::new(),
    );
    old.metadata.labels = vec!["bug".to_owned()];
    let mut other_workflow = recent_task(
        &root,
        "wf-b",
        TaskStatus::Completed,
        now - time::Duration::days(2),
        Vec::new(),
    );
    other_workflow.metadata.labels = vec!["bug".to_owned()];
    let mut other_status = recent_task(
        &root,
        "wf-a",
        TaskStatus::Failed,
        now - time::Duration::days(2),
        Vec::new(),
    );
    other_status.metadata.labels = vec!["bug".to_owned()];
    let mut filters = ChartsFilterState::default();
    filters.workflows.insert("wf-a".to_owned());
    filters.statuses.insert("completed".to_owned());
    filters.harnesses.insert("codex".to_owned());
    filters.models.insert("gpt-5.5".to_owned());

    let aggregate = aggregate_charts_for_test(
        &[matching, old, other_workflow, other_status],
        &filters,
        now,
    );

    assert_eq!(aggregate.defect_count, 0);
    assert!(aggregate.tasks.is_empty());
    assert!(aggregate.step_cost_time.is_empty());
    assert_eq!(aggregate.totals.elapsed_ms, 0);
}

#[test]
fn harness_and_model_filters_apply_to_step_contributions_not_tasks() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![
            step(
                "plan",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                1_000,
            ),
            step(
                "review",
                HarnessKind::Antigravity,
                "claude-sonnet-5-5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    ..StepUsageMetrics::default()
                },
                2_000,
            ),
        ],
    );
    let mut filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    };
    filters.harnesses.insert("antigravity".to_owned());
    filters.models.insert("claude-sonnet-5-5".to_owned());

    let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

    assert_eq!(aggregate.tasks.len(), 1);
    assert_eq!(aggregate.step_cost_time.len(), 1);
    assert_eq!(aggregate.step_cost_time[0].step_id, "review");
    assert_eq!(aggregate.totals.elapsed_ms, 2_000);
    assert_eq!(aggregate.cost_histogram.no_known_cost_count, 0);
    assert_cost_close(aggregate.cost_histogram.buckets[4].total_cost_usd, 2.0);
}

#[test]
fn time_filter_is_not_a_picker_set_filter() {
    assert_eq!(ChartsFilterKind::Time.as_set_filter(), None);
    assert_eq!(
        ChartsFilterKind::Workflow.as_set_filter(),
        Some(ChartsSetFilterKind::Workflow)
    );
    assert_eq!(
        ChartsFilterKind::Status.as_set_filter(),
        Some(ChartsSetFilterKind::Status)
    );
    assert_eq!(
        ChartsFilterKind::Harness.as_set_filter(),
        Some(ChartsSetFilterKind::Harness)
    );
    assert_eq!(
        ChartsFilterKind::Model.as_set_filter(),
        Some(ChartsSetFilterKind::Model)
    );
}

#[test]
fn explain_charts_keep_parent_model_and_add_independent_cost() {
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = time::macros::datetime!(2026-12-15 12:00 UTC);
    let mut plan = step(
        "plan",
        HarnessKind::Codex,
        "gpt-5.3-codex",
        StepUsageMetrics {
            tokens_written: 1000,
            ..Default::default()
        },
        100,
    );
    let base = estimate_step_cost_result_at(&plan, PricingPeriod::at(now))
        .unwrap()
        .amount()
        .unwrap();
    let model = step_model_filter_value(&plan);
    let record = crate::tui::explain::sample_usage(1, now);
    record.publish(&mut plan.explanation_usage);
    record.publish(&mut plan.explanation_usage);
    let task = recent_task(&root, "plan", TaskStatus::Completed, now, vec![plan]);
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        models: [model].into(),
        ..Default::default()
    };
    let totals = aggregate_charts_for_test(&[task], &filters, now).totals;
    assert_cost_close(totals.known_cost_usd, base + 1.0);
    assert_eq!(totals.usage.tokens_written, 26_000);
}

#[test]
fn opencode_catalog_estimates_mark_chart_costs_and_mixed_totals() {
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = time::macros::datetime!(2026-12-15 12:00 UTC);
    let mut opencode = step(
        "implement",
        HarnessKind::OpenCode,
        "opencode-go/gpt-6-luna",
        StepUsageMetrics {
            tokens_read: 1_000_000,
            ..Default::default()
        },
        1_000,
    );
    opencode.request_usage = vec![RequestUsageRecord {
        provider: Some("opencode".into()),
        reported_turn_usd: Some(0.into()),
        thread_id: Some("thread".into()),
        turn_id: Some("turn".into()),
        model: Some("GPT-6 Luna".into()),
        model_id: Some("opencode-go/gpt-6-luna".into()),
        input_tokens: 1_000_000,
        output_tokens: 0,
        cache_write_input_tokens: Some(0),
        ..Default::default()
    }];
    let mut exact = step(
        "review",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 100_000,
            ..Default::default()
        },
        2_000,
    );
    exact.request_usage = vec![RequestUsageRecord {
        provider: Some("openai".into()),
        thread_id: Some("thread".into()),
        turn_id: Some("turn".into()),
        model: Some("gpt-5.5".into()),
        service_tier: Some("standard".into()),
        input_tokens: 100_000,
        output_tokens: 0,
        cache_write_input_tokens: Some(0),
        ..Default::default()
    }];
    let task = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        now,
        vec![opencode, exact],
    );
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..Default::default()
    };
    let aggregate = aggregate_charts_for_test(&[task], &filters, now);

    assert!(aggregate.totals.cost_incomplete);
    assert_eq!(
        format_chart_cost(
            aggregate.totals.known_cost_usd,
            aggregate.totals.cost_incomplete,
            aggregate.totals.cost_partial,
        ),
        "~$0.70"
    );
    assert_eq!(aggregate.totals.loc.total(), 0);
    assert_eq!(aggregate.unattributed.cost(false), "~$0.70");
    assert_eq!(
        format_chart_cost(
            aggregate.totals.unattributed_cost_usd,
            aggregate.totals.cost_incomplete,
            false,
        ),
        "~$0.70"
    );
    let opencode_row = aggregate
        .step_cost_time
        .iter()
        .find(|row| row.step_id == "implement")
        .unwrap();
    assert!(opencode_row.metrics.cost_incomplete);
    assert_eq!(
        format_chart_cost(
            opencode_row.metrics.known_cost_usd,
            opencode_row.metrics.cost_incomplete,
            false
        ),
        "~$0.20"
    );
    let exact_row = aggregate
        .step_cost_time
        .iter()
        .find(|row| row.step_id == "review")
        .unwrap();
    assert!(!exact_row.metrics.cost_incomplete);
    assert_eq!(
        format_chart_cost(
            exact_row.metrics.known_cost_usd,
            exact_row.metrics.cost_incomplete,
            false
        ),
        "$0.50"
    );
    let bucket = aggregate
        .cost_histogram
        .buckets
        .iter()
        .find(|bucket| bucket.total_cost_usd > 0.0)
        .unwrap();
    assert!(bucket.cost_incomplete);
    assert_eq!(
        format_chart_cost(bucket.total_cost_usd, bucket.cost_incomplete, false),
        "~$0.70"
    );
}

#[test]
fn live_text_chart_contributions_keep_the_approximate_marker() {
    use crate::acp::live_usage::LiveSegment;
    use crate::acp::provider::Provider as AcpProvider;
    let snapshot = LiveUsage {
        provider: AcpProvider::OpenCode,
        prompts: [(
            1,
            vec![LiveSegment {
                model_id: Some("opencode-go/gpt-6-luna".into()),
                input_chars: 4_000_000,
                ..Default::default()
            }],
        )]
        .into(),
        ..Default::default()
    };
    let result = estimate_live_acp_cost(&snapshot, PricingPeriod::Verified);
    let contribution = usage_contribution(live_chart_usage(&snapshot), Some(result), 1_000);
    assert!(contribution.text_estimated);
    assert!(contribution.cost_incomplete);
    assert_eq!(
        format_chart_cost_flags(
            contribution.known_cost_usd.unwrap(),
            contribution.text_estimated,
            contribution.cost_incomplete,
            contribution.cost_partial,
        ),
        "≈$0.10"
    );
}

#[test]
fn acp_charts_preserve_partial_and_reported_turn_costs() {
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let mut step = step(
        "ask",
        HarnessKind::Antigravity,
        "Gemini 4 Neon",
        Default::default(),
        100,
    );
    step.request_usage.push(RequestUsageRecord {
        input_tokens: 40_000,
        incomplete_reasons: vec![
            "output_tokens_missing".into(),
            "request_boundaries_unknown".into(),
        ],
        ..Default::default()
    });
    let now = OffsetDateTime::UNIX_EPOCH;
    let mut task = recent_task(&root, "ask", TaskStatus::Completed, now, vec![step]);
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..Default::default()
    };
    for (reported, expected) in [
        (None, "~$0.12+"),
        (serde_json::Number::from_f64(0.2), "$0.20"),
    ] {
        task.metadata.steps[0].request_usage[0].reported_turn_usd = reported;
        let chart = aggregate_charts_for_test(std::slice::from_ref(&task), &filters, now);
        let totals = chart.totals;
        assert_eq!(
            format_chart_cost(
                totals.known_cost_usd,
                totals.cost_incomplete,
                totals.cost_partial
            ),
            expected
        );
    }
}

#[test]
fn local_tests_add_time_without_making_priced_work_partial() {
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = OffsetDateTime::UNIX_EPOCH;
    let plan = step(
        "plan",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 100_000,
            ..Default::default()
        },
        500,
    );
    let mut tests = step("tests", HarnessKind::Codex, "", Default::default(), 800);
    tests.harness = None;
    tests.latest_harness_invocation = None;
    let mut run = recent_task(&root, "wf", TaskStatus::Completed, now, vec![plan, tests]);
    let filters = ChartsFilterState::default();
    let data = aggregate_charts_for_test(std::slice::from_ref(&run), &filters, now);
    let period = data.periods.last().unwrap();
    for m in [
        &data.totals,
        &data.tasks[0].metrics,
        &period.metrics,
        &period.tasks[0].metrics,
    ] {
        assert_eq!(m.elapsed_ms, 1300);
        assert!(m.priced && !m.cost_partial, "{}", m.cost(false));
    }
    assert!(data.cost_histogram.buckets.iter().all(|b| !b.partial));

    // A harness invocation without usage still has an unknown cost.
    run.metadata.steps.push(step(
        "review",
        HarnessKind::Codex,
        "gpt-5.5",
        Default::default(),
        100,
    ));
    let data = aggregate_charts_for_test(&[run], &filters, now);
    assert!(data.totals.cost(false).ends_with('+'));
    assert!(data.cost_histogram.buckets.iter().any(|b| b.partial));
}

#[test]
fn unknown_price_usage_is_separated_and_no_loc_cost_is_unattributed() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8PathBuf::from_path_buf(temp.path().to_path_buf()).unwrap();
    let run = recent_task(
        &root,
        "wf",
        TaskStatus::Completed,
        OffsetDateTime::UNIX_EPOCH,
        vec![
            step(
                "known",
                HarnessKind::Codex,
                "gpt-5.5",
                StepUsageMetrics {
                    tokens_read: 1_000_000,
                    tokens_written: 1_000,
                    tokens_cached: 100_000,
                    ..StepUsageMetrics::default()
                },
                0,
            ),
            step(
                "unknown",
                HarnessKind::Codex,
                "future-model",
                StepUsageMetrics {
                    tokens_read: 2_000,
                    ..StepUsageMetrics::default()
                },
                0,
            ),
        ],
    );
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..ChartsFilterState::default()
    };

    let aggregate = aggregate_charts_for_test(&[run], &filters, OffsetDateTime::UNIX_EPOCH);

    assert!(aggregate.totals.known_cost_usd > 0.0);
    assert_eq!(aggregate.totals.unknown_price_usage.tokens_read, 2_000);
    assert_eq!(
        aggregate.totals.unattributed_cost_usd,
        aggregate.totals.known_cost_usd
    );
    assert_eq!(aggregate.totals.cost_per_1k_loc_usd, 0.0);
}

fn write_test_file(root: &Utf8Path, relative_path: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(relative_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn write_chart_patch(run: &RecentTask, patch: &str) {
    fs::create_dir_all(&run.task_dir).unwrap();
    fs::write(run.task_dir.join("final.patch"), patch).unwrap();
}

fn write_implementation_artifact(run: &RecentTask, added: u32, modified: u32, deleted: u32) {
    let artifact = run.metadata.steps[0].artifact.as_deref().unwrap();
    let artifact_path = run.task_dir.join(artifact);
    fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    write_json(
        artifact_path,
        &ImplementationResult {
            summary: "implemented change".to_owned(),
            validation_summary: "not run".to_owned(),
            changed_files: vec!["src/lib.rs".to_owned()],
            file_line_stats: Some(vec![crate::workflows::types::ImplementationFileLineStats {
                path: "src/lib.rs".to_owned(),
                deleted,
                added,
                modified,
            }]),
            patch_artifact: None,
        },
    )
    .unwrap();
}

fn added_lines_patch(lines: usize) -> String {
    let mut patch = format!(
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -0,0 +1,{lines} @@\n"
    );
    for line in 0..lines {
        patch.push_str(&format!("+line {line}\n"));
    }
    patch
}

fn task_row_with_cost(known_cost_usd: f64) -> ChartsTaskRow {
    ChartsTaskRow {
        task_id: Uuid::nil(),
        workflow_id: "wf".to_owned(),
        status: TaskStatus::Completed,
        created_at: OffsetDateTime::UNIX_EPOCH,
        metrics: ChartsTotals {
            known_cost_usd,
            priced: true,
            ..Default::default()
        },
        loc: None,
    }
}

fn bucket_counts(histogram: &ChartsCostHistogram) -> [usize; RUN_COST_HISTOGRAM_BUCKETS] {
    let mut counts = [0; RUN_COST_HISTOGRAM_BUCKETS];
    for (index, bucket) in histogram.buckets.iter().enumerate() {
        counts[index] = bucket.count;
    }
    counts
}

fn assert_bucket_bounds(bucket: &ChartsCostBucket, lower: f64, upper: f64) {
    assert_cost_close(bucket.lower_usd, lower);
    assert_cost_close(bucket.upper_usd, upper);
}

fn assert_cost_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 0.000_000_1,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn local_calendar_fills_days_weeks_months_and_repeated_hours() {
    use time::{
        Duration,
        macros::{datetime, offset},
    };
    let spring = datetime!(2026-03-29 01:00 UTC);
    let fall = datetime!(2026-10-25 01:00 UTC);
    let offset = |at| {
        if (spring..fall).contains(&at) {
            offset!(+02:00)
        } else {
            offset!(+01:00)
        }
    };
    for (change, length) in [(spring, 23), (fall, 25)] {
        let now = change + Duration::hours(26) + Duration::minutes(20);
        let calendar = Calendar::resolve(now, datetime!(2025-12-31 10:00 UTC), offset);
        let days = calendar.periods(ChartsTimeFilter::Last7d, now);
        assert_eq!(days.len(), 7);
        assert_eq!(days[6].start - days[5].start, Duration::hours(length));
        assert!(days[6].partial && !days[5].partial);
        assert_eq!(calendar.periods(ChartsTimeFilter::Last30d, now).len(), 30);
        let hours = Calendar::resolve(change + Duration::minutes(30), change, offset)
            .periods(ChartsTimeFilter::Last24h, change + Duration::minutes(30));
        assert_eq!(hours.len(), 25);
        assert!(hours[0].partial && hours[24].partial);
        assert_eq!(hours[24].start - hours[23].start, Duration::HOUR);
        assert_eq!(
            hours[24].start.hour() == hours[23].start.hour(),
            length == 25
        );
        let weeks = calendar.periods(ChartsTimeFilter::Last90d, now);
        assert_eq!(
            weeks[0].start.date(),
            days[6].start.date() - Duration::days(89)
        );
        assert!(
            weeks[1..]
                .iter()
                .all(|p| p.start.weekday() == time::Weekday::Monday)
        );
        assert!(weeks[0].partial);
        let months = calendar.periods(ChartsTimeFilter::All, now);
        assert_eq!(months.len(), usize::from(u8::from(now.month())) + 1);
        assert!(
            months
                .iter()
                .all(|p| p.start.day() == 1 && p.tasks.is_empty())
        );
    }
}

#[test]
fn numbered_rework_filters_before_aggregation() {
    use time::{Duration, macros::datetime};
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = datetime!(2026-12-20 12:00 UTC);
    let old = now - Duration::days(3);
    let round = |n, model, at| {
        let mut s = step(
            &format!("rework-{n}"),
            HarnessKind::Codex,
            model,
            StepUsageMetrics::default(),
            100,
        );
        s.started_at = Some(at);
        s.completed_at = Some(at);
        s.attempts = 2;
        s.usage.tokens_read = 100;
        s.explanation_usage
            .push(crate::tui::explain::sample_usage(1, at));
        s.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
            execution: n,
            trigger: crate::artifacts::ReworkTrigger::Review,
        });
        s
    };
    let mut run = recent_task(
        &root,
        "plan_implement_review",
        TaskStatus::Completed,
        old,
        vec![round(1, "gpt-5.5", old), round(2, "gpt-5.3-codex", now)],
    );
    run.metadata.steps[0].artifact = Some("01-rework-1/output.json".into());
    write_implementation_artifact(&run, 5, 0, 0);
    run.metadata.steps.swap(0, 1);
    run.metadata.steps[0].artifact = Some("02-rework-2/output.json".into());
    write_implementation_artifact(&run, 10, 0, 0);
    run.metadata.steps.swap(0, 1);
    assert_eq!(
        fallback_implementation_loc_stats(&run, &CancellationToken::new())
            .unwrap()
            .total(),
        10
    );
    let loc = BTreeMap::from([(
        run.metadata.id,
        Some(ChartLocStats {
            added: 10,
            ..Default::default()
        }),
    )]);
    let calendar = Calendar::resolve(now, old, |_| time::UtcOffset::UTC);
    let aggregate = |filters: &ChartsFilterState| {
        aggregate_charts(
            std::slice::from_ref(&run),
            filters,
            &loc,
            now,
            &BTreeMap::new(),
            &calendar,
        )
    };
    let mut filters = ChartsFilterState {
        time: ChartsTimeFilter::Last7d,
        ..Default::default()
    };
    let data = aggregate(&filters);
    assert_eq!(data.tasks.len(), 1);
    assert_eq!(data.totals.loc.total(), 10);
    assert_eq!(data.step_cost_time.len(), 1);
    assert_eq!(data.step_cost_time[0].step_id, "rework");
    assert_eq!(data.step_cost_time[0].metrics.usage, data.totals.usage);
    assert_eq!(
        data.step_cost_time[0].metrics.known_cost_usd,
        data.totals.known_cost_usd
    );
    assert_eq!(data.totals.usage.tokens_read, 200);
    assert_eq!(data.totals.usage.tokens_written, 50_000);
    assert_eq!(
        data.periods.iter().filter(|p| !p.tasks.is_empty()).count(),
        2
    );
    filters.models.insert("gpt-5.5".into());
    assert_eq!(aggregate(&filters).tasks.len(), 1);
    filters.time = ChartsTimeFilter::Last24h;
    assert!(aggregate(&filters).tasks.is_empty());
    filters.models.clear();
    assert_eq!(aggregate(&filters).tasks.len(), 1);
}

#[test]
fn charts_cross_day_task_reconciles_with_filtered_periods_and_ask() {
    use time::{Duration, macros::datetime};
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = datetime!(2026-12-20 12:00 UTC);
    let yesterday = now - Duration::DAY;
    let usage = StepUsageMetrics {
        tokens_read: 2000,
        tokens_cached: 1000,
        tokens_written: 100,
        ..Default::default()
    };
    let mut plan = step("plan", HarnessKind::Codex, "gpt-5.3-codex", usage, 300);
    plan.started_at = Some(now - Duration::days(10));
    plan.completed_at = Some(yesterday);
    plan.attempts = 2;
    let mut review = step("review", HarnessKind::Codex, "unpriced", usage, 900);
    review.started_at = Some(now);
    let mut run = recent_task(
        &root,
        "wf",
        TaskStatus::Running,
        now - Duration::days(10),
        vec![plan, review],
    );
    run.metadata.labels.push("bug".into());
    let id = run.metadata.id;
    let loc = BTreeMap::from([(
        id,
        Some(ChartLocStats {
            added: 50,
            ..Default::default()
        }),
    )]);
    let replies = BTreeMap::from([(
        id,
        vec![AskContribution {
            harness: "codex".into(),
            model: "gpt-5.3-codex".into(),
            at: now,
            contribution: usage_contribution(usage, None, 600),
        }],
    )]);
    let calendar = Calendar::resolve(now, run.metadata.created_at, |_| time::UtcOffset::UTC);
    let aggregate = |filters: &ChartsFilterState| {
        aggregate_charts(
            std::slice::from_ref(&run),
            filters,
            &loc,
            now,
            &replies,
            &calendar,
        )
    };
    let mut filters = ChartsFilterState::default();
    let data = aggregate(&filters);
    assert_eq!(data.tasks.len(), 1);
    assert_eq!(data.defect_count, 1);
    assert_eq!(data.totals.loc.total(), 50);
    assert_eq!(display_token_total(data.totals.usage), 6300);
    // The whole latest attempt belongs to its completion day, along with prior retry time.
    let latest = Duration::days(9).whole_milliseconds() as u64;
    assert_eq!(data.periods[5].metrics.elapsed_ms, latest + 300);
    assert_eq!(data.totals.elapsed_ms, latest + 1800);
    assert!(data.totals.cost_partial && data.totals.priced);
    assert_eq!(data.periods.iter().map(|p| p.tasks.len()).sum::<usize>(), 2);
    for (i, count) in [(5, 2100), (6, 4200)] {
        let period = &data.periods[i];
        assert_eq!(display_token_total(period.metrics.usage), count);
        assert_eq!(period.tasks[0].task_id, id);
        assert_eq!(period.tasks[0].metrics.usage, period.metrics.usage);
        assert_cost_close(
            period.tasks[0].metrics.known_cost_usd,
            period.metrics.known_cost_usd,
        );
    }
    assert_cost_close(
        data.periods[5].metrics.known_cost_usd,
        data.totals.known_cost_usd,
    );
    filters.models.insert("gpt-5.3-codex".into());
    let data = aggregate(&filters);
    assert_eq!(data.periods[6].metrics.elapsed_ms, 600);
    assert_eq!(display_token_total(data.totals.usage), 4200);
    filters.time = ChartsTimeFilter::Last24h;
    assert_eq!(aggregate(&filters).expires, Some(now));
}

#[test]
fn clock_refresh_advances_midnight_without_task_changes() {
    use time::macros::datetime;
    let before = datetime!(2026-12-20 23:59:59 UTC);
    let after = before + time::Duration::SECOND;
    let mut state = ChartsState::default();
    for now in [before, after] {
        assert!(state.clock_due(now));
        state.calendar = Calendar::resolve(now, now, |_| time::UtcOffset::UTC);
        state.refresh_filters(&[], now);
        assert!(!state.clock_due(now));
        assert_eq!(
            state
                .cached_aggregation()
                .unwrap()
                .periods
                .last()
                .unwrap()
                .start
                .date(),
            now.date()
        );
    }
}

#[test]
fn confirmed_zero_and_unknown_have_distinct_histogram_entries() {
    let zero = task_row_with_cost(0.);
    let mut unknown = zero.clone();
    unknown.metrics = ChartsTotals {
        cost_partial: true,
        ..Default::default()
    };
    assert_eq!(zero.metrics.cost(false), "$0.00");
    assert_eq!(unknown.metrics.cost(false), "?");
    let histogram = build_task_cost_histogram(&[zero, unknown]);
    assert_eq!(histogram.no_known_cost_count, 1);
    assert_eq!(histogram.buckets[0].count, 1);
}

#[test]
fn live_and_saved_antigravity_charts_normalize_exclusive_input_without_double_counting() {
    use crate::acp::live_usage::{LiveSegment, LiveUsage};
    use crate::acp::provider::Provider as AcpProvider;
    for provider in [AcpProvider::Antigravity, AcpProvider::OpenCode] {
        let snapshot = LiveUsage {
            provider,
            prompts: [(
                1,
                vec![LiveSegment {
                    model: Some("gemini-4-neon".into()),
                    model_id: Some("opencode-go/gpt-6-luna".into()),
                    input_tokens: Some(80_000),
                    cached_input_tokens: 20_000,
                    cache_write_input_tokens: Some(5_000),
                    output_tokens: Some(10_000),
                    ..Default::default()
                }],
            )]
            .into(),
            ..Default::default()
        };
        let usage = live_chart_usage(&snapshot);
        assert_eq!(usage.tokens_read, 105_000);
        assert_eq!(uncached_read_tokens(usage), 80_000);
        assert_eq!(display_token_total(usage), 115_000);
    }

    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = OffsetDateTime::UNIX_EPOCH;
    let legacy_usage = StepUsageMetrics {
        tokens_read: 80_000,
        tokens_cached: 20_000,
        tokens_written: 10_000,
        ..Default::default()
    };
    let legacy_agg_only = step(
        "plan",
        HarnessKind::Antigravity,
        "gemini-4-neon",
        legacy_usage,
        100,
    );
    let mut legacy_with_req = legacy_agg_only.clone();
    legacy_with_req.request_usage = vec![RequestUsageRecord {
        provider: Some("antigravity".into()),
        model: Some("gemini-4-neon".into()),
        input_tokens: 80_000,
        cached_input_tokens: 20_000,
        cache_write_input_tokens: Some(0),
        output_tokens: 10_000,
        ..Default::default()
    }];
    let filters = ChartsFilterState {
        time: ChartsTimeFilter::All,
        ..Default::default()
    };
    for s in [legacy_agg_only, legacy_with_req] {
        let task = recent_task(&root, "plan", TaskStatus::Completed, now, vec![s]);
        let data = aggregate_charts_for_test(&[task], &filters, now);
        assert_eq!(data.totals.usage.tokens_read, 100_000);
        assert_eq!(uncached_read_tokens(data.totals.usage), 80_000);
        assert_eq!(display_token_total(data.totals.usage), 110_000);
    }
}

#[test]
fn opencode_ask_background_turns_reconcile_in_charts() {
    let (_work, root) = crate::test_support::temp_utf8_dir();
    let now = OffsetDateTime::UNIX_EPOCH;
    let mut app = TuiApp::new_with_defaults(root.clone(), None).unwrap();
    let task_id = Uuid::new_v4();
    let mut session = InteractiveSessionRecord::new(
        InteractiveHarness::OpenCode,
        "Ask".into(),
        root,
        None,
        Vec::new(),
        Vec::new(),
        1,
    );
    session.updated_at = now;
    session.ask = Some(AskSession {
        key: AskKey {
            task: task_id,
            sequence: 1,
        },
        settings: HarnessOptions::default(),
        thread_id: None,
        first_turn: 0,
        launches: BTreeMap::new(),
        notices: BTreeMap::new(),
    });
    session.background_usage = vec![
        RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("bg".into()),
            turn_id: Some("paid".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: serde_json::Number::from_f64(2.0),
            ..Default::default()
        },
        RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("bg".into()),
            turn_id: Some("paid".into()),
            model: Some("irrelevant-empty".into()),
            ..Default::default()
        },
        RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("bg".into()),
            turn_id: Some("go-zero".into()),
            model_id: Some("opencode-go/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: Some(0.into()),
            ..Default::default()
        },
        RequestUsageRecord {
            provider: Some("opencode".into()),
            thread_id: Some("bg".into()),
            turn_id: Some("console-zero".into()),
            model_id: Some("opencode/gpt-6-luna".into()),
            input_tokens: 1_000_000,
            cache_write_input_tokens: Some(0),
            reported_turn_usd: Some(0.into()),
            ..Default::default()
        },
    ];
    app.interactive_sessions.push(session);
    assert!(app.update_ask_contributions(now));
    let replies = &app.charts.ask_replies[&task_id];
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0].model, "opencode-go/gpt-6-luna");
    assert_eq!(replies[0].contribution.known_cost_usd, Some(2.0));
    assert_eq!(replies[1].contribution.known_cost_usd, Some(0.2));
    assert_eq!(replies[2].contribution.known_cost_usd, Some(0.0));
}
