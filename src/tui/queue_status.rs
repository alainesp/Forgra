use super::*;

pub(super) fn queue_blocker_warning(blocker: &QueueBlockedItem, icon_mode: IconMode) -> String {
    let short_id = blocker.id.to_string().chars().take(8).collect::<String>();
    let phase = queue_phase_label(blocker.phase);
    let status = match blocker.status {
        QueueItemStatus::Conflict | QueueItemStatus::Failed => "failed",
        QueueItemStatus::Blocked => "blocked",
        QueueItemStatus::ConfirmationRequired => "requires confirmation",
        QueueItemStatus::WaitingForUser => "is waiting for user input",
        QueueItemStatus::Interrupted => "was interrupted",
        QueueItemStatus::Running => "is already running",
        QueueItemStatus::Pending => "is pending",
        QueueItemStatus::Succeeded => "already succeeded",
        QueueItemStatus::Reworked => "was reworked",
        QueueItemStatus::Cancelled => "was cancelled",
    };
    let detail = if let Some(error) = blocker.error.as_deref().filter(|error| !error.is_empty()) {
        format!(": {error}")
    } else {
        String::new()
    };
    let icon = queue_conflict_icon(blocker.status, blocker.phase, icon_mode)
        .map(|icon| format!("{icon} "))
        .unwrap_or_default();
    format!(
        "{icon}Queue blocked at {short_id}: {} {status} during {phase}{detail}",
        blocker.title
    )
}

pub(super) fn queue_conflict_icon(
    status: QueueItemStatus,
    phase: QueuePhase,
    icon_mode: IconMode,
) -> Option<&'static str> {
    if status != QueueItemStatus::Conflict && phase != QueuePhase::ResolvingConflicts {
        return None;
    }
    Some(match icon_mode {
        IconMode::Ascii => "!",
        IconMode::Unicode => "⚠",
        IconMode::Nerd => "",
    })
}

fn queue_phase_label(phase: QueuePhase) -> &'static str {
    match phase {
        QueuePhase::Queued => "queueing",
        QueuePhase::WaitingForConfirmation => "confirmation",
        QueuePhase::WaitingForUser => "user question",
        QueuePhase::RemoteSync => "remote sync",
        QueuePhase::Fetch => "fetch",
        QueuePhase::FastForward => "fast-forward",
        QueuePhase::Rebase => "rebase",
        QueuePhase::CheckClean => "clean check",
        QueuePhase::RunningGit => "git command",
        QueuePhase::Pushing => "push",
        QueuePhase::ApplyingPatch => "patch apply",
        QueuePhase::ResolvingConflicts => "conflict resolution",
        QueuePhase::Staging => "staging",
        QueuePhase::GeneratingCommitMessage => "commit message generation",
        QueuePhase::PreviewingUi => "previewing UI",
        QueuePhase::UploadingUiPreview => "uploading UI preview",
        QueuePhase::Tests => "tests",
        QueuePhase::Committing => "commit",
        QueuePhase::ClosingIssue => "closing issue",
        QueuePhase::Completed => "completion",
    }
}
