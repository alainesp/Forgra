use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use camino::{Utf8Path, Utf8PathBuf};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::acp::live_usage::LiveUsage;
use crate::artifacts::{
    HarnessInvocationStatus, RequestUsageRecord, StepHarnessInvocationSummary, StepStatus,
    StepUsageMetrics, TaskKind, TaskMetadata, TaskStatus, task_metadata_path, task_root,
    write_json,
};
use crate::github::{GitHubRepo, GitHubTaskSource};
use crate::harness_adapters::HarnessOptions;
use crate::test_support::{commit_all, init_git_repo, temp_utf8_dir};
use crate::tui::app::TuiApp;
use crate::tui::ask_chat::{AskKey, AskSession};
use crate::tui::config::IconMode;
use crate::tui::interactive::InteractiveHarness;
use crate::tui::interactive_sessions::InteractiveSessionRecord;
use crate::tui::projections::{TaskDashboardSnapshot, load_task_dashboard_snapshot};
use crate::tui::shell::{MainContentHitKind, PopoverHitKind};
use crate::tui::state::RecentTask;
use crate::tui::task_cost::{PricingPeriod, estimate_live_acp_cost, estimate_step_cost_result_at};
use crate::ui_model::SemanticTone;
use crate::workflows::types::{HarnessKind, HarnessRole, ImplementationResult, StepMode};

use super::aggregation::{
    aggregate_charts, build_task_cost_histogram, step_model_filter_value, usage_contribution,
};
use super::calendar::Calendar;
use super::fs;
use super::interaction::key_event_to_charts_command;
use super::model::{
    ChartPickerAction, ChartView, ChartsEmptyKind, ChartsFilterCommand, ChartsFilterKind,
    ChartsFilterState, ChartsNavDirection, ChartsPageBody, ChartsPresentationInput,
    ChartsSetFilterKind, ChartsTimeFilter, build_charts_page_model, build_charts_picker_model,
    charts_footer_hint, task_status_semantic_tone, token_mix,
};
use super::{
    AskContribution, ChartFilterOptions, ChartLocStats, ChartsCostBucket, ChartsCostHistogram,
    ChartsState, ChartsTaskRow, ChartsTotals, RUN_COST_HISTOGRAM_BUCKETS, SourceLocStatus,
    aggregate_charts_for_test, chart_loc_load_count, count_source_loc, display_token_total,
    fallback_implementation_loc_stats, format_chart_cost, format_chart_cost_flags,
    format_code_churn_rate, format_defect_density, live_chart_usage, parse_unified_diff_loc,
    reset_chart_loc_load_count, task_loc_stats, uncached_read_tokens,
};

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
        token_mix(&ChartsTotals {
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

fn strip_rust_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;

    while i < bytes.len() {
        if let Some((prefix_len, hashes)) = raw_string_start(bytes, i) {
            let start = i;
            i += prefix_len;
            while i < bytes.len() {
                if bytes[i] == b'"'
                    && bytes.len().saturating_sub(i + 1) >= hashes
                    && bytes[i + 1..i + 1 + hashes].iter().all(|&b| b == b'#')
                {
                    i += 1 + hashes;
                    break;
                }
                i += 1;
            }
            out.push_str(&source[start..i]);
            continue;
        }

        if bytes[i] == b'"' || (matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'"'))
        {
            let start = i;
            if matches!(bytes[i], b'b' | b'c') {
                i += 1;
            }
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push_str(&source[start..i]);
            continue;
        }

        if bytes[i] == b'\''
            && let Some(end) = char_literal_end(source, i)
        {
            out.push_str(&source[i..end]);
            i = end;
            continue;
        }

        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            out.push(' ');
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }

        let ch = source[i..].chars().next().expect("valid UTF-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn raw_string_start(bytes: &[u8], idx: usize) -> Option<(usize, usize)> {
    if idx > 0 {
        let prev = bytes[idx - 1];
        if prev.is_ascii_alphanumeric() || prev == b'_' {
            return None;
        }
    }
    let mut cursor = idx;
    if matches!(bytes.get(cursor), Some(b'b' | b'c')) {
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'r') {
        return None;
    }
    cursor += 1;
    let mut hashes = 0usize;
    while bytes.get(cursor) == Some(&b'#') {
        hashes += 1;
        cursor += 1;
    }
    if bytes.get(cursor) == Some(&b'"') {
        Some((cursor - idx + 1, hashes))
    } else {
        None
    }
}

fn char_literal_end(source: &str, idx: usize) -> Option<usize> {
    let rest = &source[idx + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\\' {
        let (_, escaped) = chars.next()?;
        if escaped == '\n' {
            return None;
        }
        for (offset, ch) in chars {
            if ch == '\'' {
                return Some(idx + 1 + offset + 1);
            }
            if ch == '\n' {
                return None;
            }
        }
        None
    } else if first != '\'' && first != '\n' {
        let (next_offset, next_ch) = chars.next()?;
        (next_ch == '\'').then_some(idx + 1 + next_offset + 1)
    } else {
        None
    }
}

fn find_forbidden_tokens(source: &str, forbidden: &[String]) -> Vec<(usize, String)> {
    let stripped = strip_rust_comments(source);
    let mut violations = Vec::new();
    for (line_idx, line) in stripped.lines().enumerate() {
        for token in line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
            if forbidden.iter().any(|name| name == token) {
                violations.push((line_idx + 1, line.trim().to_owned()));
                break;
            }
        }
    }
    violations
}

fn find_glob_super_imports(source: &str) -> Vec<(usize, String)> {
    let needle = ["use ", "super::*;"].concat();
    let stripped = strip_rust_comments(source);
    stripped
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains(&needle))
        .map(|(line_idx, line)| (line_idx + 1, line.trim().to_owned()))
        .collect()
}

#[test]
fn charts_core_modules_have_zero_tui_crate_or_app_imports_and_no_glob_super_imports() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let forbidden = [
        ["rata", "tui"].concat(),
        ["cross", "term"].concat(),
        ["tui_", "term"].concat(),
        ["Tui", "App"].concat(),
    ];

    let frontend_agnostic_files = [
        "src/tui/charts.rs",
        "src/tui/charts/model.rs",
        "src/tui/charts/aggregation.rs",
        "src/tui/charts/calendar.rs",
    ];
    let mut token_violations = Vec::new();
    for rel in frontend_agnostic_files {
        let path = manifest_dir.join(rel);
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for (line_no, snippet) in find_forbidden_tokens(&contents, &forbidden) {
            token_violations.push(format!("{rel}:{line_no}: {snippet}"));
        }
    }
    assert!(
        token_violations.is_empty(),
        "forbidden TUI crate/app references found in frontend-agnostic charts modules:\n{}",
        token_violations.join("\n")
    );

    let all_charts_files = [
        "src/tui/charts.rs",
        "src/tui/charts/model.rs",
        "src/tui/charts/aggregation.rs",
        "src/tui/charts/calendar.rs",
        "src/tui/charts/interaction.rs",
        "src/tui/charts/presentation.rs",
        "src/tui/charts/tests.rs",
    ];
    let mut glob_violations = Vec::new();
    for rel in all_charts_files {
        let path = manifest_dir.join(rel);
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        for (line_no, snippet) in find_glob_super_imports(&contents) {
            glob_violations.push(format!("{rel}:{line_no}: {snippet}"));
        }
    }
    assert!(
        glob_violations.is_empty(),
        "glob super imports found in charts subsystem:\n{}",
        glob_violations.join("\n")
    );

    // Confirm scanner ignores comments while flagging real code references.
    let clean_sample = format!(
        "// {} {} {} {}\n/* nested /* {} */ */\nconst OK: &str = \"clean\";\n",
        forbidden[0], forbidden[1], forbidden[2], forbidden[3], forbidden[0]
    );
    assert!(find_forbidden_tokens(&clean_sample, &forbidden).is_empty());
    let bad_sample = format!("impl {} {{}}\n", forbidden[3]);
    assert_eq!(find_forbidden_tokens(&bad_sample, &forbidden).len(), 1);
}

#[test]
fn charts_filter_serde_schema_is_preserved_verbatim() {
    let cases = [
        (ChartsTimeFilter::Last24h, "\"last24h\""),
        (ChartsTimeFilter::Last7d, "\"last7d\""),
        (ChartsTimeFilter::Last30d, "\"last30d\""),
        (ChartsTimeFilter::Last90d, "\"last90d\""),
        (ChartsTimeFilter::All, "\"all\""),
    ];
    for (variant, expected_json) in cases {
        assert_eq!(serde_json::to_string(&variant).unwrap(), expected_json);
        let parsed: ChartsTimeFilter = serde_json::from_str(expected_json).unwrap();
        assert_eq!(parsed, variant);
    }

    let defaulted: ChartsFilterState = serde_json::from_str("{}").unwrap();
    assert_eq!(defaulted, ChartsFilterState::default());
    assert_eq!(defaulted.time, ChartsTimeFilter::Last7d);
    assert!(defaulted.workflows.is_empty());
    assert!(defaulted.statuses.is_empty());
    assert!(defaulted.harnesses.is_empty());
    assert!(defaulted.models.is_empty());

    let populated = ChartsFilterState {
        time: ChartsTimeFilter::Last30d,
        workflows: BTreeSet::from(["plan_implement_review".to_owned()]),
        statuses: BTreeSet::from(["completed".to_owned(), "failed".to_owned()]),
        harnesses: BTreeSet::from(["codex".to_owned()]),
        models: BTreeSet::from(["gpt-5.5".to_owned()]),
    };
    let encoded = serde_json::to_string(&populated).unwrap();
    let decoded: ChartsFilterState = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, populated);

    let unknown = serde_json::from_str::<ChartsFilterState>(r#"{"time":"last7d","unexpected":1}"#);
    assert!(
        unknown.is_err(),
        "ChartsFilterState must reject unknown fields"
    );
}

fn render_charts_text(app: &mut TuiApp, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    app.layout.main_content_hits.clear();
    app.layout.popover_hits.clear();
    terminal
        .draw(|frame| {
            let area = Rect::new(0, 0, width, height);
            app.render_charts(frame, area, 1, 1, true);
            if app.charts.picker.is_some() {
                app.render_charts_picker(frame, area);
            }
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sample_charts_tasks(root: &Utf8Path, now: OffsetDateTime) -> Vec<RecentTask> {
    let mut first_plan = step(
        "plan",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 200_000,
            tokens_cached: 50_000,
            tokens_written: 10_000,
            ..Default::default()
        },
        1_500,
    );
    first_plan.completed_at = Some(now);
    let mut first_rework = step(
        "rework-1",
        HarnessKind::Codex,
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 100_000,
            tokens_written: 5_000,
            ..Default::default()
        },
        2_000,
    );
    first_rework.completed_at = Some(now);
    first_rework.retry_state.rework = Some(crate::artifacts::ReworkOrigin {
        trigger: crate::artifacts::ReworkTrigger::Review,
        execution: 1,
    });
    let mut first = recent_task(
        root,
        "plan_implement_review",
        TaskStatus::Completed,
        now,
        vec![first_plan, first_rework],
    );
    first.metadata.title = "Fix charts boundary".to_owned();
    first.metadata.input = Some(crate::workflows::types::WorkflowInput {
        user_prompt: "Fix charts boundary".to_owned(),
        target: root.to_path_buf(),
        input: None,
        image_attachments: Vec::new(),
    });
    first.metadata.labels = vec!["bug".to_owned()];
    write_chart_patch(&first, &added_lines_patch(20));

    let mut second_step = step(
        "review",
        HarnessKind::Antigravity,
        "future-unpriced-model",
        StepUsageMetrics {
            tokens_read: 40_000,
            tokens_written: 2_000,
            ..Default::default()
        },
        3_500,
    );
    second_step.completed_at = Some(now - time::Duration::days(2));
    let second = recent_task(
        root,
        "ask",
        TaskStatus::Failed,
        now - time::Duration::days(2),
        vec![second_step],
    );

    vec![first, second]
}

#[test]
fn charts_page_model_covers_loading_error_empty_and_all_four_views() {
    let (_temp, root) = temp_utf8_dir();
    let now = time::macros::datetime!(2026-12-20 12:00 UTC);
    let no_title = |_: Uuid| None;
    let base_input = ChartsPresentationInput {
        ascii: false,
        task_title: &no_title,
        codex_allowances: None,
    };

    // Loading state before first aggregation.
    let mut state = ChartsState::default();
    let loading = build_charts_page_model(&state, &base_input);
    assert!(loading.loading);
    assert_eq!(loading.body, ChartsPageBody::Loading);
    assert!(loading.kpi_cards.is_empty());
    assert!(loading.empty_state.is_none());
    assert!(loading.error.is_none());

    // Refresh error without aggregation produces Error tone banner and Empty body.
    state.set_error(Some("disk read failed".to_owned()));
    let errored = build_charts_page_model(&state, &base_input);
    assert!(!errored.loading);
    assert_eq!(errored.body, ChartsPageBody::Empty);
    let banner = errored.error.as_ref().unwrap();
    assert_eq!(banner.raw_error, "disk read failed");
    assert_eq!(
        banner.display_text,
        "Refresh failed. R retry   disk read failed"
    );
    assert_eq!(banner.tone, SemanticTone::Error);

    // Empty workflow history: Trends/Tasks emit Empty body, Breakdown/Code still emit bodies.
    state.set_error(None);
    state.refresh_task_data(&[], now);
    let empty_history = build_charts_page_model(&state, &base_input);
    assert!(!empty_history.loading);
    assert!(!empty_history.has_tasks);
    assert_eq!(empty_history.body, ChartsPageBody::Empty);
    let empty = empty_history.empty_state.as_ref().unwrap();
    assert_eq!(empty.kind, ChartsEmptyKind::NoWorkflowHistory);
    assert_eq!(empty.tone, SemanticTone::Muted);

    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Breakdown));
    let empty_breakdown = build_charts_page_model(&state, &base_input);
    assert!(empty_breakdown.empty_state.is_some());
    assert!(matches!(empty_breakdown.body, ChartsPageBody::Breakdown(_)));

    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Code));
    let empty_code = build_charts_page_model(&state, &base_input);
    assert!(empty_code.empty_state.is_some());
    assert!(matches!(empty_code.body, ChartsPageBody::Code(_)));

    // Populated history with non-matching filter gives NoMatchingActivity.
    let tasks = sample_charts_tasks(&root, now);
    let first_id = tasks[0].metadata.id;
    let second_id = tasks[1].metadata.id;
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Trends));
    state.refresh_task_data(&tasks, now);
    state.apply_command(ChartsFilterCommand::ToggleWorkflow("missing-wf".to_owned()));
    state.refresh_filters(&tasks, now);
    let no_match = build_charts_page_model(&state, &base_input);
    assert_eq!(
        no_match.empty_state.as_ref().unwrap().kind,
        ChartsEmptyKind::NoMatchingActivity
    );
    assert_eq!(no_match.active_filters.len(), 1);
    assert_eq!(no_match.active_filters[0].label, "Workflow missing-wf");
    assert_eq!(no_match.body, ChartsPageBody::Empty);

    // Clear filters and inspect Trends model.
    state.apply_command(ChartsFilterCommand::ClearFilters);
    state.refresh_filters(&tasks, now);
    let trends_page = build_charts_page_model(&state, &base_input);
    assert!(trends_page.has_tasks);
    assert!(trends_page.empty_state.is_none());
    assert_eq!(trends_page.kpi_cards.len(), 4);
    assert_eq!(trends_page.kpi_cards[0].label, "Cost");
    assert_eq!(trends_page.kpi_cards[0].label_tone, SemanticTone::Muted);
    assert_eq!(trends_page.kpi_cards[0].value_tone, SemanticTone::Accent);
    assert!(trends_page.kpi_cards[0].emphasized);
    assert_eq!(trends_page.kpi_cards[2].value, "2");
    let ChartsPageBody::Trends(trends) = &trends_page.body else {
        panic!("expected Trends body");
    };
    assert_eq!(trends.points.len(), 7);
    assert_eq!(trends.selected_index, 6);
    assert!(trends.points[6].newest);
    assert!(trends.points[6].selected);
    assert!(trends.points[6].partial);
    assert_eq!(trends.points[6].task_count, 1);
    assert_cost_close(trends.points[6].cost_ratio, 1.0);
    assert_cost_close(trends.points[6].token_ratio, 1.0);
    assert_eq!(trends.points[6].cost_tone, SemanticTone::Accent);
    assert_eq!(trends.points[6].token_tone, SemanticTone::Accent);
    assert_eq!(trends.points[0].cost_tone, SemanticTone::Muted);
    assert!(trends.points[4].cost_unknown);
    assert!(trends.selected_readout.contains("1 task"));
    assert_eq!(trends.selected_readout_tone, SemanticTone::Accent);

    // Breakdown view with Codex allowances and Copilot charges.
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Breakdown));
    let mut copilot_step = step(
        "review",
        HarnessKind::Copilot,
        "gpt-5.5",
        StepUsageMetrics {
            tokens_read: 1_000,
            ..Default::default()
        },
        500,
    );
    copilot_step.completed_at = Some(now);
    copilot_step.request_usage = vec![RequestUsageRecord {
        provider: Some("copilot".into()),
        thread_id: Some("t".into()),
        turn_id: Some("1".into()),
        model: Some("gpt-5.5".into()),
        input_tokens: 1_000,
        copilot_premium_requests: Some(3.into()),
        ..Default::default()
    }];
    let copilot_task = recent_task(
        &root,
        "wf-copilot",
        TaskStatus::Completed,
        now,
        vec![copilot_step],
    );
    let mut copilot_tasks = tasks.clone();
    copilot_tasks.push(copilot_task);
    let mut state_with_copilot = ChartsState::default();
    state_with_copilot.refresh_task_data(&copilot_tasks, now);
    state_with_copilot.apply_command(ChartsFilterCommand::SwitchView(ChartView::Breakdown));
    let breakdown_input = ChartsPresentationInput {
        ascii: false,
        task_title: &no_title,
        codex_allowances: Some([Some(25.0), None]),
    };
    let breakdown_page = build_charts_page_model(&state_with_copilot, &breakdown_input);
    let ChartsPageBody::Breakdown(breakdown) = &breakdown_page.body else {
        panic!("expected Breakdown body");
    };
    assert_eq!(breakdown.step_rows.len(), 3);
    assert!(
        breakdown
            .step_rows
            .iter()
            .any(|row| row.step_id == "rework" && row.display_name == "Rework")
    );
    assert!(
        breakdown
            .copilot_charges
            .as_deref()
            .is_some_and(|text| text.contains("3 premium requests")),
        "expected Copilot charges in breakdown, got {:?}",
        breakdown.copilot_charges
    );

    let base_breakdown_page = build_charts_page_model(&state, &breakdown_input);
    let ChartsPageBody::Breakdown(base_breakdown) = &base_breakdown_page.body else {
        panic!("expected Breakdown body");
    };
    assert_eq!(base_breakdown.histogram.no_known_cost_count, 1);
    assert_eq!(base_breakdown.histogram.title_tone, SemanticTone::Accent);
    assert_eq!(base_breakdown.token_mix.uncached_input, 290_000);
    assert_eq!(base_breakdown.token_mix.cached_input, 50_000);
    assert_eq!(base_breakdown.token_mix.output, 17_000);
    assert_eq!(base_breakdown.token_mix.unpriced_tokens, 42_000);
    assert_eq!(base_breakdown.token_mix.unpriced_tone, SemanticTone::Muted);
    let allowances = base_breakdown.codex_allowances.as_ref().unwrap();
    assert_eq!(allowances.five_hour_text, "~$25.00");
    assert_eq!(allowances.weekly_text, "collecting data");
    assert_eq!(
        allowances.summary_line,
        "Limits  Codex 5h ~$25.00 wk collecting data"
    );

    // Tasks view with custom title lookup + short_task_id fallback.
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Tasks));
    let custom_title = |id: Uuid| (id == first_id).then(|| "Custom Task Name".to_owned());
    let tasks_input = ChartsPresentationInput {
        ascii: false,
        task_title: &custom_title,
        codex_allowances: None,
    };
    let tasks_page = build_charts_page_model(&state, &tasks_input);
    let ChartsPageBody::Tasks(tasks_model) = &tasks_page.body else {
        panic!("expected Tasks body");
    };
    assert_eq!(tasks_model.rows.len(), 2);
    assert_eq!(tasks_model.rows[0].task_id, first_id);
    assert_eq!(tasks_model.rows[0].title, "Custom Task Name");
    assert_eq!(tasks_model.rows[0].status_tone, SemanticTone::Success);
    assert_eq!(tasks_model.rows[1].task_id, second_id);
    assert_eq!(tasks_model.rows[1].title, tasks_model.rows[1].short_id);
    assert_eq!(tasks_model.rows[1].status_tone, SemanticTone::Error);
    assert!(tasks_model.empty_period_message.is_none());

    // Drilled empty period emits drilled_period_label, period KPIs, and empty_period_message.
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Trends));
    state.apply_command(ChartsFilterCommand::SelectRow(0));
    state.apply_command(ChartsFilterCommand::ActivateSelected);
    let drilled_empty = build_charts_page_model(&state, &tasks_input);
    assert!(drilled_empty.drilled);
    assert!(drilled_empty.drilled_period_label.is_some());
    assert_eq!(drilled_empty.kpi_cards[2].value, "0");
    let ChartsPageBody::Tasks(drilled_tasks) = &drilled_empty.body else {
        panic!("expected drilled Tasks body");
    };
    assert!(drilled_tasks.rows.is_empty());
    assert_eq!(
        drilled_tasks.empty_period_message,
        Some("No tasks in this period. Esc returns to Trends.")
    );

    // Code view sections and denominator metrics.
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Code));
    state.source_loc = Some(SourceLocStatus::Available(1_000));
    let code_page = build_charts_page_model(&state, &base_input);
    let ChartsPageBody::Code(code) = &code_page.body else {
        panic!("expected Code body");
    };
    assert_eq!(code.loc.total(), 20);
    assert_eq!(code.missing_loc_tasks, 1);
    assert!(!code.loc_unavailable);
    assert_eq!(code.source_loc, Some(1_000));
    assert_eq!(code.defect_count, 1);
    assert_eq!(code.sections.len(), 3);
    assert_eq!(code.sections[0].title, "Whole-task changes");
    assert_eq!(code.sections[0].rows[0].value, "20+");
    assert_eq!(code.sections[0].rows[4].tone, SemanticTone::Muted);
    assert_eq!(code.sections[1].title, "Filtered costs");
    assert_eq!(code.sections[2].title, "Project-wide denominator");
    assert_eq!(code.sections[2].rows[0].value, "1.0K");
    assert_eq!(code.sections[2].rows[1].value, "1.00 / 1K LOC  defects 1");
    assert_eq!(code.sections[2].rows[2].value, "2.00%");
}

#[test]
fn task_status_semantic_tone_maps_all_task_statuses() {
    let cases = [
        (TaskStatus::Backlog, SemanticTone::Warning),
        (TaskStatus::Queued, SemanticTone::Success),
        (TaskStatus::Running, SemanticTone::Accent),
        (TaskStatus::WaitingForDependencies, SemanticTone::Warning),
        (TaskStatus::WaitingForUser, SemanticTone::Warning),
        (TaskStatus::Blocked, SemanticTone::Error),
        (TaskStatus::Stopped, SemanticTone::Error),
        (TaskStatus::Failed, SemanticTone::Error),
        (TaskStatus::CompletedPendingDelivery, SemanticTone::Warning),
        (TaskStatus::Completed, SemanticTone::Success),
    ];
    for (status, expected) in cases {
        assert_eq!(task_status_semantic_tone(status), expected, "{status:?}");
    }
}

#[test]
fn charts_picker_model_builds_time_range_and_disambiguated_model_entries() {
    let mut state = ChartsState::default();
    state.set_filter_options(ChartFilterOptions {
        workflows: vec!["ask".to_owned(), "plan_implement_review".to_owned()],
        statuses: vec!["completed".to_owned()],
        harnesses: vec!["codex".to_owned()],
        models: vec!["openai/gpt-5.5".to_owned(), "opencode/gpt-5.5".to_owned()],
    });

    // Range picker.
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Time));
    let range_model = build_charts_picker_model(state.picker.as_ref().unwrap());
    assert!(range_model.range);
    assert!(range_model.groups.is_empty());
    assert!(!range_model.all_selected);
    assert_eq!(range_model.entries.len(), 5);
    assert_eq!(range_model.selected, 1);
    assert!(range_model.entries[1].checked && range_model.entries[1].selected);
    assert_eq!(range_model.entries[1].label, "7d    Daily");

    // Set-filter picker on Model group with collision disambiguation.
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Model));
    state.apply_command(ChartsFilterCommand::TogglePickerRow(0));
    let set_model = build_charts_picker_model(state.picker.as_ref().unwrap());
    assert!(!set_model.range);
    assert_eq!(set_model.active_group, ChartsSetFilterKind::Model);
    assert!(!set_model.all_selected);
    assert_eq!(set_model.groups.len(), 4);
    assert!(set_model.groups[3].selected);
    assert_eq!(set_model.entries.len(), 2);
    assert!(set_model.entries[0].checked);
    assert!(!set_model.entries[1].checked);
    assert_ne!(
        set_model.entries[0].label, set_model.entries[1].label,
        "colliding model labels must be disambiguated"
    );
}

#[test]
fn charts_commands_and_key_event_adapter_cover_filters_navigation_and_picker() {
    let (_temp, root) = temp_utf8_dir();
    let now = time::macros::datetime!(2026-12-20 12:00 UTC);
    let tasks = sample_charts_tasks(&root, now);
    let first_id = tasks[0].metadata.id;

    let mut state = ChartsState::default();
    state.refresh_task_data(&tasks, now);

    // Direct filter mutations: unchanged time is no-op; changed time clears drill/period and picker.
    state.apply_command(ChartsFilterCommand::ActivateSelected);
    assert!(state.nav.drilled);
    assert!(state.nav.period.is_some());
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Workflow));
    assert!(state.picker.is_some());

    let noop_time =
        state.apply_command(ChartsFilterCommand::SetTimeRange(ChartsTimeFilter::Last7d));
    assert!(!noop_time.filters_changed);
    assert!(state.nav.drilled);
    assert!(state.picker.is_none());

    let changed_time =
        state.apply_command(ChartsFilterCommand::SetTimeRange(ChartsTimeFilter::Last30d));
    assert!(changed_time.filters_changed);
    assert!(!state.nav.drilled);
    assert!(state.nav.period.is_none());
    assert_eq!(state.filters.time, ChartsTimeFilter::Last30d);

    // Toggle each set filter group, clear group, clear all while preserving time.
    assert!(
        state
            .apply_command(ChartsFilterCommand::ToggleWorkflow("ask".to_owned()))
            .filters_changed
    );
    assert!(
        state
            .apply_command(ChartsFilterCommand::ToggleStatus("failed".to_owned()))
            .filters_changed
    );
    assert!(
        state
            .apply_command(ChartsFilterCommand::ToggleHarness("codex".to_owned()))
            .filters_changed
    );
    assert!(
        state
            .apply_command(ChartsFilterCommand::ToggleModel("gpt-5.5".to_owned()))
            .filters_changed
    );
    assert!(
        state
            .apply_command(ChartsFilterCommand::ClearFilterGroup(
                ChartsSetFilterKind::Workflow
            ))
            .filters_changed
    );
    assert!(
        !state
            .apply_command(ChartsFilterCommand::ClearFilterGroup(
                ChartsSetFilterKind::Workflow
            ))
            .filters_changed
    );
    assert!(
        state
            .apply_command(ChartsFilterCommand::ClearFilters)
            .filters_changed
    );
    assert_eq!(state.filters.time, ChartsTimeFilter::Last30d);
    assert!(
        !state
            .apply_command(ChartsFilterCommand::ClearFilters)
            .filters_changed
    );

    // View cycling, selection, detail scrolling, drill & exit drill, activate task, refresh.
    state.apply_command(ChartsFilterCommand::SetTimeRange(ChartsTimeFilter::Last7d));
    state.refresh_filters(&tasks, now);
    state.apply_command(ChartsFilterCommand::SwitchView(ChartView::Trends));
    state.apply_command(ChartsFilterCommand::CycleView { forward: true });
    assert_eq!(state.nav.view, ChartView::Breakdown);
    state.apply_command(ChartsFilterCommand::CycleView { forward: false });
    assert_eq!(state.nav.view, ChartView::Trends);

    // Vertical detail scrolling in Trends when max_detail > 0.
    state.nav.max_detail = 3;
    state.apply_command(ChartsFilterCommand::Navigate(ChartsNavDirection::Down));
    assert_eq!(state.nav.detail, 1);
    state.apply_command(ChartsFilterCommand::Navigate(ChartsNavDirection::Up));
    assert_eq!(state.nav.detail, 0);

    // Scroll on Trends moves period left/right.
    state.apply_command(ChartsFilterCommand::Scroll(-1));
    assert_eq!(state.nav.row, 5);
    state.apply_command(ChartsFilterCommand::Scroll(1));
    assert_eq!(state.nav.row, 6);

    // Drill into period, activate task to emit open_task, then exit drill.
    state.apply_command(ChartsFilterCommand::ActivateSelected);
    assert_eq!(state.nav.view, ChartView::Tasks);
    assert!(state.nav.drilled);
    let open = state.apply_command(ChartsFilterCommand::ActivateSelected);
    assert_eq!(open.open_task, Some(first_id));

    // Horizontal detail scrolling in Tasks when max_detail > 0.
    state.nav.max_detail = 2;
    state.apply_command(ChartsFilterCommand::Navigate(ChartsNavDirection::Right));
    assert_eq!(state.nav.detail, 1);
    state.apply_command(ChartsFilterCommand::Navigate(ChartsNavDirection::Left));
    assert_eq!(state.nav.detail, 0);

    state.apply_command(ChartsFilterCommand::ExitDrill);
    assert_eq!(state.nav.view, ChartView::Trends);
    assert!(!state.nav.drilled);
    assert!(
        state
            .apply_command(ChartsFilterCommand::RequestRefresh)
            .request_refresh
    );

    // Modal picker flow: cycle groups, toggle, reset, cancel, apply.
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Workflow));
    state.apply_command(ChartsFilterCommand::PickerCycleGroup { forward: true });
    assert_eq!(
        state.picker.as_ref().unwrap().filter,
        ChartsSetFilterKind::Status
    );
    state.apply_command(ChartsFilterCommand::PickerCycleGroup { forward: false });
    assert_eq!(
        state.picker.as_ref().unwrap().filter,
        ChartsSetFilterKind::Workflow
    );
    state.apply_command(ChartsFilterCommand::TogglePickerRow(0));
    state.apply_command(ChartsFilterCommand::PickerAction(ChartPickerAction::All));
    assert!(state.picker.as_ref().unwrap().draft.workflows.is_empty());
    state.apply_command(ChartsFilterCommand::TogglePickerRow(0));
    state.apply_command(ChartsFilterCommand::PickerAction(ChartPickerAction::Reset));
    assert!(state.picker.as_ref().unwrap().draft.workflows.is_empty());
    state.apply_command(ChartsFilterCommand::TogglePickerRow(0));
    state.apply_command(ChartsFilterCommand::PickerAction(ChartPickerAction::Cancel));
    assert!(state.picker.is_none());
    assert!(state.filters.workflows.is_empty());

    // Time range picker immediate apply on row toggle.
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Time));
    state.apply_command(ChartsFilterCommand::PickerNavigate(ChartsNavDirection::End));
    assert_eq!(state.picker.as_ref().unwrap().selected, 4);
    let applied = state.apply_command(ChartsFilterCommand::TogglePickerRow(0));
    assert!(applied.filters_changed);
    assert!(state.picker.is_none());
    assert_eq!(state.filters.time, ChartsTimeFilter::Last24h);

    // KeyEvent -> ChartsFilterCommand adapter checks.
    let release = KeyEvent {
        code: KeyCode::Tab,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Release,
        state: crossterm::event::KeyEventState::NONE,
    };
    assert_eq!(key_event_to_charts_command(&state, release), None);

    assert_eq!(
        key_event_to_charts_command(&state, KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)),
        Some(ChartsFilterCommand::CycleView { forward: false })
    );
    assert_eq!(
        key_event_to_charts_command(&state, KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE)),
        Some(ChartsFilterCommand::CycleView { forward: false })
    );
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)
        ),
        Some(ChartsFilterCommand::SwitchView(ChartView::Tasks))
    );
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)
        ),
        Some(ChartsFilterCommand::RequestRefresh)
    );
    assert_eq!(
        key_event_to_charts_command(&state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        None
    );
    state.nav.drilled = true;
    assert_eq!(
        key_event_to_charts_command(&state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        Some(ChartsFilterCommand::ExitDrill)
    );

    // Picker-open key mappings.
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Workflow));
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)
        ),
        Some(ChartsFilterCommand::TogglePickerRow(0))
    );
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)
        ),
        Some(ChartsFilterCommand::PickerAction(ChartPickerAction::All))
    );
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)
        ),
        Some(ChartsFilterCommand::PickerAction(ChartPickerAction::Reset))
    );
    assert_eq!(
        key_event_to_charts_command(&state, KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)),
        Some(ChartsFilterCommand::PickerCycleGroup { forward: false })
    );
    state.apply_command(ChartsFilterCommand::OpenPicker(ChartsFilterKind::Time));
    assert_eq!(
        key_event_to_charts_command(
            &state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)
        ),
        None
    );
}

#[test]
fn charts_tui_render_parity_and_guarded_fs_zero_io() {
    let (_temp, root) = temp_utf8_dir();
    let now = time::macros::datetime!(2026-12-20 12:00 UTC);
    let tasks = sample_charts_tasks(&root, now);

    let mut app = TuiApp::new_with_defaults(root.clone(), None).unwrap();
    app.recent_tasks = tasks.clone();
    app.charts.refresh_task_data(&tasks, now);
    app.charts.source_loc = Some(SourceLocStatus::Available(2_000));
    app.limit_relevance.codex = true;

    let _io_guard = crate::tui::guarded_fs::forbid_io();

    // 1. Trends view (Unicode & ASCII) + hitboxes + footer hint.
    let trends_text = render_charts_text(&mut app, 100, 24);
    assert!(trends_text.contains("[1 Trends]"));
    assert!(trends_text.contains("[T 7d]"));
    assert!(trends_text.contains("Cost"));
    assert!(trends_text.contains("Tokens"));
    assert!(trends_text.contains("Left/Right inspect"));
    assert!(app.charts.nav.page >= 1);
    assert!(app.layout.main_content_hits.iter().any(|hit| matches!(
        hit.kind,
        MainContentHitKind::ChartView(ChartView::Breakdown)
    )));
    assert!(
        app.layout
            .main_content_hits
            .iter()
            .any(|hit| matches!(hit.kind, MainContentHitKind::ChartRow(_)))
    );

    app.icon_mode = IconMode::Ascii;
    let trends_ascii = render_charts_text(&mut app, 100, 24);
    assert!(trends_ascii.contains('|'));
    assert!(trends_ascii.contains('#'));
    app.icon_mode = IconMode::Unicode;

    // 2. Breakdown view with histogram, token mix, and Codex allowances.
    app.switch_chart_view(ChartView::Breakdown);
    let breakdown_text = render_charts_text(&mut app, 100, 30);
    assert!(breakdown_text.contains("[2 Breakdown]"));
    assert!(breakdown_text.contains("Task Cost Histogram   No known cost: 1"));
    assert!(breakdown_text.contains("All matching steps"));
    assert!(breakdown_text.contains("Unpriced tokens 42000"));
    assert!(breakdown_text.contains("Account-wide allowance estimates (unfiltered)"));
    assert!(breakdown_text.contains("Limits  Codex 5h collecting data wk collecting data"));
    assert!(app.charts.nav.rows >= 3);

    // 3. Tasks view (range & drilled into empty period).
    app.switch_chart_view(ChartView::Tasks);
    let tasks_text = render_charts_text(&mut app, 100, 24);
    assert!(tasks_text.contains("[3 Tasks]"));
    assert!(tasks_text.contains("Fix charts boundary"));
    assert!(tasks_text.contains("Whole-task LOC"));
    assert!(tasks_text.contains("Enter output   Up/Down select   PgUp/PgDn"));

    app.switch_chart_view(ChartView::Trends);
    app.select_chart_row(0);
    app.handle_charts_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let drilled_empty_text = render_charts_text(&mut app, 100, 24);
    assert!(drilled_empty_text.contains("No tasks in this period. Esc returns to Trends."));
    assert!(drilled_empty_text.contains("Enter output   Esc trends   Up/Down select"));
    app.handle_charts_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    // 4. Code view.
    app.switch_chart_view(ChartView::Code);
    let code_text = render_charts_text(&mut app, 90, 24);
    assert!(code_text.contains("[4 Code]"));
    assert!(code_text.contains("Whole-task changes"));
    assert!(code_text.contains("Filtered costs"));
    assert!(code_text.contains("Project-wide denominator"));
    assert!(code_text.contains("2.0K"));
    assert!(code_text.contains("Up/Down scroll   Home/End"));

    // 5. Narrow/short viewport overflow and footer hints.
    app.switch_chart_view(ChartView::Trends);
    app.charts
        .filters
        .workflows
        .insert("plan_implement_review".to_owned());
    app.charts.filters.statuses.insert("completed".to_owned());
    let narrow_text = render_charts_text(&mut app, 32, 8);
    assert!(narrow_text.contains("[F 2 active]"));
    assert!(app.charts.nav.max_detail > 0);
    assert_eq!(
        charts_footer_hint(ChartView::Trends, false, true),
        "L/R inspect  Up/Down scroll  Enter tasks"
    );
    assert_eq!(
        charts_footer_hint(ChartView::Tasks, false, true),
        "L/R details   Enter output   Up/Down select   PgUp/PgDn"
    );
    app.charts.filters.workflows.clear();
    app.charts.filters.statuses.clear();

    // 6. Time range picker and set-filter picker popovers + hitboxes + page update.
    app.activate_charts_filter(ChartsFilterKind::Time);
    let time_picker_text = render_charts_text(&mut app, 80, 24);
    assert!(time_picker_text.contains("Time range"));
    assert!(time_picker_text.contains("7d    Daily"));
    assert!(app.charts.picker.as_ref().unwrap().page >= 5);
    assert!(
        app.layout
            .popover_hits
            .iter()
            .any(|hit| matches!(hit.kind, PopoverHitKind::ChartsPickerEntry(1)))
    );
    assert!(app.layout.popover_hits.iter().any(|hit| matches!(
        hit.kind,
        PopoverHitKind::ChartPickerAction(ChartPickerAction::Apply)
    )));

    app.activate_charts_filter(ChartsFilterKind::Workflow);
    let filter_picker_text = render_charts_text(&mut app, 80, 24);
    assert!(filter_picker_text.contains("Filters   Tab group   Space toggle"));
    assert!(filter_picker_text.contains("[Workflow]"));
    assert!(filter_picker_text.contains("plan_implement_review"));
    assert!(app.layout.popover_hits.iter().any(|hit| matches!(
        hit.kind,
        PopoverHitKind::ChartPickerAction(ChartPickerAction::Group(ChartsSetFilterKind::Model))
    )));
    app.chart_picker_action(ChartPickerAction::Cancel);

    // 7. Error banner & empty state rendering.
    app.charts.set_error(Some("worker panicked".to_owned()));
    let error_text = render_charts_text(&mut app, 80, 20);
    assert!(error_text.contains("Refresh failed. R retry   worker panicked"));
    app.charts.set_error(None);
    app.charts.aggregate_cache = None;
    let loading_text = render_charts_text(&mut app, 80, 20);
    assert!(loading_text.contains("Loading charts..."));
}
