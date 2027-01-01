use super::*;

#[test]
fn history_notes_count_auxiliary_classifications_and_explains() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut classifier = recorded_request();
    classifier.index = 2;
    classifier.evidence = None;
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let exec = &mut meta.step_executions[0];
    exec.requests = vec![recorded_request(), classifier];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Failed,
    });
    for number in 1..=5 {
        let mut usage = crate::tui::explain::sample_usage(1, OffsetDateTime::now_utc());
        usage.model = Some("billing".into());
        usage.model_requested = number == 1;
        exec.transcripts.push(AuxiliaryTranscript {
            request: TranscriptRequest::Explain {
                number,
                request_id: usage.request_id,
            },
            status: if number == 1 {
                TranscriptStatus::Interrupted
            } else {
                TranscriptStatus::Completed
            },
        });
        meta.steps[0].explanation_usage.push(usage);
    }
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1\n\nExplain: 5")
    );
    let markdown = model_execution::history_markdown(meta);
    assert!(!markdown.contains("Notes"), "{markdown}");
    meta.step_executions[0].requests[1].status = HarnessInvocationStatus::Running;
    meta.step_executions[0].transcripts[0].status = TranscriptStatus::Interrupted;
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1\n\nExplain: 5")
    );
}

#[test]
fn classifier_repair_history_counts_one_classification() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut first = recorded_request();
    first.index = 2;
    first.evidence = None;
    first.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let mut repair = recorded_request();
    repair.index = 3;
    repair.evidence = None;
    repair.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let exec = &mut meta.step_executions[0];
    exec.requests = vec![recorded_request(), first, repair];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Failed,
    });
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1"),
        "{}",
        rows[0].settings[0].notes
    );
    assert_eq!(meta.step_executions[0].transcripts.len(), 1);
    meta.step_executions[0].transcripts[0].status = TranscriptStatus::Completed;
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    assert!(
        model_execution::selection_details(meta, &meta.step_executions[0])
            .contains("Classification: 1"),
        "{}",
        rows[0].settings[0].notes
    );
}

#[test]
fn history_notes_count_auxiliary_labeling_alongside_classification() {
    use crate::artifacts::{AuxiliaryTranscript, TranscriptRequest, TranscriptStatus};
    let (_temp, root) = temp_root();
    let (mut run, _) = single_artifact_recent_task(&root, "plan", "plan.md", "Original");
    let meta = &mut run.metadata;
    let mut classifier = recorded_request();
    classifier.index = 2;
    classifier.selection.step = crate::harness_adapters::PLAN_DIFFICULTY_INVOCATION.into();
    let mut labeler = recorded_request();
    labeler.index = 3;
    labeler.selection.step = crate::harness_adapters::PLAN_LABELING_INVOCATION.into();
    labeler.selection.role = Some(HarnessRole::Labeling);
    let exec = &mut meta.step_executions[0];
    exec.requests = vec![recorded_request(), classifier, labeler];
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::classification(2),
        status: TranscriptStatus::Completed,
    });
    exec.transcripts.push(AuxiliaryTranscript {
        request: TranscriptRequest::labeling(3),
        status: TranscriptStatus::Completed,
    });
    let rows = model_execution::history(meta, false);
    assert_eq!(rows[0].settings.len(), 1);
    let details = model_execution::selection_details(meta, &meta.step_executions[0]);
    assert!(details.contains("Classification\n"), "{details}");
    assert!(details.contains("Labeling\n"), "{details}");
    assert!(
        details.contains("Classification: 1\n\nLabeling: 1"),
        "{details}"
    );
}
