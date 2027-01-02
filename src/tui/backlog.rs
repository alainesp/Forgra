use super::*;

pub(in crate::tui) mod detail;
mod model;
mod storage;
mod view;

pub(in crate::tui) use self::model::BacklogItem;
use self::storage::remove_backlog_attachment_dir;
pub(in crate::tui) use self::storage::{
    add_backlog_item, backlog_attachment_dir, backlog_items_from_tasks, backlog_queue_icon,
    load_backlog_items, remove_backlog_item,
};

pub(in crate::tui::backlog) fn backlog_assignee_tag(assignee: &str) -> Option<String> {
    let clean = sanitize_plain_text(assignee);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('@') {
        Some(trimmed.to_owned())
    } else {
        Some(format!("@{trimmed}"))
    }
}

pub(in crate::tui::backlog) fn backlog_checking_label(ascii: bool) -> &'static str {
    if ascii { "Checking..." } else { "Checking…" }
}
