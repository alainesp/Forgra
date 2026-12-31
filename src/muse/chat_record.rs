//! Versioned durable Muse chat record beside `muse.json`.
//!
//! `muse.json` stays the recovery record for the saved user turn.
//! This record holds what background reconciliation owns: the
//! authoritative checkpoint cursor, Forgra-originated prompt
//! identities with delivery state, and durable blocked background
//! requests. Background activity never writes `muse.json`. Records
//! are atomic and validated; an invalid record blocks instead of
//! resetting. When absent, the existing recovery cursor seeds the
//! first checkpoint.

use crate::artifacts::{read_json, write_json};
use crate::harness_adapters::HarnessUserQuestion;
use anyhow::{Result, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) const CHAT_RECORD_NAME: &str = "muse-chat.json";
pub(crate) const CHAT_RECORD_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PromptDelivery {
    Pending,
    Accepted,
    Unconfirmed,
    NotSent,
}

/// One prompt Forgra itself sent into an automatic turn (`turn/steer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ForgraPrompt {
    pub command_id: Uuid,
    pub text: String,
    pub text_sha256: String,
    pub delivery: PromptDelivery,
    pub turn_id: Option<String>,
}

/// A provider request raised by background work, recorded before it
/// is presented so host loss cannot lose it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct BlockedRequest {
    /// Session/host-scoped identity, never a turn-generation identity.
    pub identity: String,
    pub epoch: u64,
    pub approval: bool,
    /// `approvalId` or `userInputId` value.
    pub request_id: String,
    pub turn_id: String,
    /// SHA-256 identity of the full provider params, as in `Pending`.
    pub request_sha256: String,
    pub question: HarnessUserQuestion,
    pub choices: Vec<String>,
    /// User answer in saved-answer form, once given.
    pub answer: Option<serde_json::Value>,
    /// Command ID once submission was attempted; never resent.
    pub submitted: Option<Uuid>,
    /// Host lost after presentation; explicit resolution required.
    pub unavailable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatRecord {
    pub version: u8,
    pub owner: Utf8PathBuf,
    pub session: String,
    pub checkpoint: String,
    #[serde(default)]
    pub prompts: Vec<ForgraPrompt>,
    #[serde(default)]
    pub blocked: Option<BlockedRequest>,
}

impl ChatRecord {
    pub(crate) fn path_for(recovery_path: &Utf8Path) -> Utf8PathBuf {
        recovery_path.with_file_name(CHAT_RECORD_NAME)
    }

    pub(crate) fn seed(owner: Utf8PathBuf, session: &str, checkpoint: &str) -> Self {
        Self {
            version: CHAT_RECORD_VERSION,
            owner,
            session: session.to_owned(),
            checkpoint: checkpoint.to_owned(),
            prompts: Vec::new(),
            blocked: None,
        }
    }

    /// Load the record, seeding from the recovery cursor when absent.
    /// An invalid record is an error: reconciliation blocks rather
    /// than resetting underneath durable transcript evidence.
    pub(crate) fn load(path: &Utf8Path) -> Result<Self> {
        let record: Self = read_json(path)
            .map_err(|_| anyhow::anyhow!("Unreadable Muse chat record at {path}"))?;
        record.validate(path)?;
        Ok(record)
    }

    pub(crate) fn load_or_seed(
        path: &Utf8Path,
        session: &str,
        seed_checkpoint: &str,
    ) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::seed(path.to_owned(), session, seed_checkpoint));
        }
        let record = Self::load(path)?;
        ensure!(
            record.session == session,
            "Muse chat record belongs to another session at {path}. Use /fresh."
        );
        Ok(record)
    }

    /// Load an existing record for a brand-new session with no saved
    /// `muse.json`, re-seeding only when an orphan record carries no
    /// steered prompts or blocked requests (e.g. a pre-turn failure).
    pub(crate) fn load_or_seed_fresh(
        path: &Utf8Path,
        session: &str,
        seed_checkpoint: &str,
    ) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::seed(path.to_owned(), session, seed_checkpoint));
        }
        let existing = Self::load(path)?;
        if existing.session == session {
            Ok(existing)
        } else if existing.prompts.is_empty() && existing.blocked.is_none() {
            Ok(Self::seed(path.to_owned(), session, seed_checkpoint))
        } else {
            anyhow::bail!("Muse chat record belongs to another session at {path}. Use /fresh.")
        }
    }

    pub(crate) fn validate(&self, path: &Utf8Path) -> Result<()> {
        let invalid = |what: &str| anyhow::anyhow!("invalid Muse chat record at {path}: {what}");
        if self.version != CHAT_RECORD_VERSION {
            return Err(invalid("version"));
        }
        if self.owner != path {
            return Err(invalid("owner"));
        }
        if self.session.is_empty() {
            return Err(invalid("session"));
        }
        if self.checkpoint.is_empty() {
            return Err(invalid("checkpoint"));
        }
        if self.prompts.iter().any(|p| {
            p.command_id.get_version_num() != 7
                || p.text.trim().is_empty()
                || p.text_sha256.is_empty()
                || p.turn_id.as_ref().is_some_and(|t| t.is_empty())
        }) {
            return Err(invalid("prompts"));
        }
        if let Some(blocked) = &self.blocked
            && (blocked.identity.is_empty()
                || blocked.identity
                    != Self::scoped_blocked_identity(blocked.epoch, &blocked.request_sha256)
                || blocked.request_id.is_empty()
                || blocked.turn_id.is_empty()
                || blocked.request_sha256.is_empty()
                || !blocked.question.kind.is_muse()
                || blocked.question.options.is_empty()
                || blocked
                    .submitted
                    .is_some_and(|id| id.get_version_num() != 7))
        {
            return Err(invalid("blocked request"));
        }
        Ok(())
    }

    pub(crate) fn save(&self) -> Result<()> {
        self.validate(&self.owner)?;
        write_json(&self.owner, self)
    }

    pub(crate) fn forgra_commands(&self) -> std::collections::HashSet<String> {
        self.prompts
            .iter()
            .filter(|p| {
                matches!(
                    p.delivery,
                    PromptDelivery::Accepted
                        | PromptDelivery::Pending
                        | PromptDelivery::Unconfirmed
                )
            })
            .map(|p| p.command_id.to_string())
            .collect()
    }

    pub(crate) fn forgra_text_hashes(&self) -> std::collections::HashSet<String> {
        self.prompts
            .iter()
            .filter(|p| {
                matches!(
                    p.delivery,
                    PromptDelivery::Accepted
                        | PromptDelivery::Pending
                        | PromptDelivery::Unconfirmed
                )
            })
            .map(|p| p.text_sha256.clone())
            .collect()
    }

    pub(crate) fn unconfirmed(&self) -> Option<&ForgraPrompt> {
        self.prompts
            .iter()
            .find(|p| p.delivery == PromptDelivery::Unconfirmed)
    }

    /// Session/host-scoped identity for a background provider request.
    pub(crate) fn scoped_blocked_identity(epoch: u64, request_sha256: &str) -> String {
        format!("muse-background-request:{epoch}:{request_sha256}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_adapters::HarnessQuestionKind;

    fn question() -> HarnessUserQuestion {
        HarnessUserQuestion {
            kind: HarnessQuestionKind::MusePermission,
            question: "Muse permission?".into(),
            options: vec![crate::workflows::types::UserQuestionOption {
                label: "approved — Run".into(),
                description: "Once".into(),
                recommended: false,
            }],
            explain: None,
            restored_indices: vec![],
        }
    }

    #[test]
    fn chat_record_seeds_from_recovery_cursor_and_validates() -> Result<()> {
        let (dir, root) = crate::test_support::temp_utf8_dir();
        let _ = dir;
        let path = root.join(CHAT_RECORD_NAME);
        let record = ChatRecord::load_or_seed(&path, "sess", "cursor-7")?;
        assert_eq!(record.checkpoint, "cursor-7");
        assert!(record.prompts.is_empty());
        let record = ChatRecord {
            prompts: vec![ForgraPrompt {
                command_id: Uuid::now_v7(),
                text: "please check".into(),
                text_sha256: "abc".into(),
                delivery: PromptDelivery::Accepted,
                turn_id: Some("bg1".into()),
            }],
            blocked: Some(BlockedRequest {
                identity: ChatRecord::scoped_blocked_identity(3, "deadbeef"),
                epoch: 3,
                approval: true,
                request_id: "ap1".into(),
                turn_id: "bg1".into(),
                request_sha256: "deadbeef".into(),
                question: question(),
                choices: vec!["c1".into()],
                answer: None,
                submitted: None,
                unavailable: false,
            }),
            ..record
        };
        record.save()?;
        let loaded = ChatRecord::load_or_seed(&path, "sess", "ignored")?;
        assert_eq!(loaded, record);
        assert_eq!(loaded.forgra_commands().len(), 1);
        assert!(loaded.unconfirmed().is_none());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn chat_record_invalid_blocks_instead_of_resetting() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let path = root.join(CHAT_RECORD_NAME);
        std::fs::write(&path, "{\"version\":9}")?;
        assert!(ChatRecord::load_or_seed(&path, "sess", "c").is_err());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn chat_record_fresh_reseeds_empty_orphan_and_blocks_active_or_corrupt() -> Result<()> {
        let (_dir, root) = crate::test_support::temp_utf8_dir();
        let path = root.join(CHAT_RECORD_NAME);
        let seeded = ChatRecord::load_or_seed_fresh(&path, "sess-1", "head-1")?;
        assert_eq!(seeded.session, "sess-1");
        assert_eq!(seeded.checkpoint, "head-1");
        seeded.save()?;

        let same = ChatRecord::load_or_seed_fresh(&path, "sess-1", "ignored")?;
        assert_eq!(same, seeded);

        let reseeded = ChatRecord::load_or_seed_fresh(&path, "sess-2", "head-2")?;
        assert_eq!(reseeded.session, "sess-2");
        assert_eq!(reseeded.checkpoint, "head-2");

        let mut with_prompt = ChatRecord::seed(path.clone(), "sess-old", "head-old");
        with_prompt.prompts.push(ForgraPrompt {
            command_id: Uuid::now_v7(),
            text: "steered".into(),
            text_sha256: "abc".into(),
            delivery: PromptDelivery::Accepted,
            turn_id: Some("bg1".into()),
        });
        with_prompt.save()?;
        let err = ChatRecord::load_or_seed_fresh(&path, "sess-new", "head-new").unwrap_err();
        assert!(format!("{err:#}").contains("belongs to another session"));

        let mut with_blocked = ChatRecord::seed(path.clone(), "sess-old", "head-old");
        with_blocked.blocked = Some(BlockedRequest {
            identity: ChatRecord::scoped_blocked_identity(1, "deadbeef"),
            epoch: 1,
            approval: true,
            request_id: "ap1".into(),
            turn_id: "bg1".into(),
            request_sha256: "deadbeef".into(),
            question: question(),
            choices: vec!["c1".into()],
            answer: None,
            submitted: None,
            unavailable: false,
        });
        with_blocked.save()?;
        let err = ChatRecord::load_or_seed_fresh(&path, "sess-new", "head-new").unwrap_err();
        assert!(format!("{err:#}").contains("belongs to another session"));

        std::fs::write(&path, "{\"version\":9}")?;
        assert!(ChatRecord::load_or_seed_fresh(&path, "sess-new", "head-new").is_err());
        Ok(())
    }
}
