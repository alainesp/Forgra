pub(crate) mod tui_document;

pub fn default_max_active_tasks() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

pub fn effective_max_active_tasks(configured: Option<usize>) -> usize {
    configured.unwrap_or_else(default_max_active_tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_max_active_tasks_is_nonzero() {
        assert!(default_max_active_tasks() >= 1);
    }

    #[test]
    fn effective_max_active_tasks_uses_configured_or_default() {
        assert_eq!(effective_max_active_tasks(Some(3)), 3);
        assert_eq!(effective_max_active_tasks(None), default_max_active_tasks());
    }
}
