use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgentSessionState {
    Working,
    WaitingForInput,
    Done,
    Failed,
}

pub(super) fn agent_session_tab_title(
    mode: IconMode,
    state: AgentSessionState,
    title: &str,
) -> String {
    format!("{} {title}", agent_session_marker(mode, state))
}

pub(super) fn agent_session_marker(mode: IconMode, state: AgentSessionState) -> &'static str {
    agent_session_marker_for_frame(mode, state, tui_running_status_frame())
}

pub(super) fn agent_session_marker_for_frame(
    mode: IconMode,
    state: AgentSessionState,
    frame: usize,
) -> &'static str {
    match state {
        AgentSessionState::Working => tui_running_status_icon(mode, frame),
        AgentSessionState::WaitingForInput => "?",
        AgentSessionState::Done => tui_success_status_icon(mode),
        AgentSessionState::Failed => tui_failure_status_icon(mode),
    }
}
