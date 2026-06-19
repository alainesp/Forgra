use anyhow::{Result, bail};

const SLUG_RULE: &str =
    "expected a lowercase ASCII slug using [a-z0-9_-] with first char [a-z0-9_]";

pub(crate) fn validate_workflow_id(id: &str) -> Result<()> {
    validate_slug_id(id, "workflow id")
}

pub(crate) fn validate_step_id(id: &str) -> Result<()> {
    validate_slug_id(id, "step id")?;
    if id == "final" {
        bail!("step id 'final' is reserved");
    }
    Ok(())
}

fn validate_slug_id(id: &str, label: &str) -> Result<()> {
    if id.trim().is_empty() {
        bail!("{label} cannot be empty");
    }

    if !id.bytes().enumerate().all(|(index, byte)| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || byte == b'_'
            || (index > 0 && byte == b'-')
    }) {
        bail!("invalid {label} '{}': {SLUG_RULE}", id.escape_debug());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_ids_use_conservative_slug_grammar() {
        for id in [
            "ask",
            "plan_implement_review",
            "__hidden",
            "queue-resolver1",
        ] {
            validate_workflow_id(id).unwrap();
        }

        for id in [
            "", " ", "-start", "Plan", "bad/id", "bad\\id", ".", "..", "c:", "bad id", "bad\nid",
            "unicodé",
        ] {
            assert!(validate_workflow_id(id).is_err(), "{id:?}");
        }
    }

    #[test]
    fn step_ids_reject_final_selector_alias() {
        validate_step_id("queue-resolver1").unwrap();
        assert!(validate_step_id("final").is_err());
    }
}
