use std::collections::HashSet;
#[cfg(not(test))]
use std::fs;

#[cfg(test)]
use anyhow::bail;
use anyhow::{Context, Result};
use camino::Utf8Path;
use pulldown_cmark::{Event, Options, Parser, Tag};
use serde_json::Value;
use uuid::Uuid;

use crate::artifacts::TranscriptEvent;
use crate::log_redaction::redact_transcript_text;
#[cfg(test)]
use crate::tui::guarded_fs as fs;
use crate::tui::interactive_sessions::{ReplyMarker, ReplySource, interactive_session_dir};

#[cfg(test)]
use super::Resolved;
use super::{Entry, ImageStore, Owner, Source, background, reference, source::direct};

fn references(events: &[TranscriptEvent]) -> HashSet<Uuid> {
    events.iter().filter_map(reference).collect()
}

// A path mentioned in prose or code must not displace an image in the proposal.
fn destinations(text: &str) -> HashSet<String> {
    Parser::new_ext(text, Options::ENABLE_TABLES)
        .filter_map(|event| match event {
            Event::Start(Tag::Image { dest_url, .. }) => Some(redact_transcript_text(&dest_url)),
            _ => None,
        })
        .collect()
}

impl Entry {
    fn take_destination(&self, targets: &mut HashSet<String>, current: bool) -> bool {
        // Only the original ID can claim an explicit reference, even if the
        // later message also recorded its spelling as a local destination.
        targets.remove(&format!("forgra:image/{}", self.id))
            || (current
                && matches!(&self.source, Source::Local(path)
                if !path.starts_with("forgra:image/") && targets.remove(path)))
    }
}

impl ImageStore {
    // Ask includes the original answer as background, independently of the
    // continuation turns. Carry only images from that answer into the Plan.
    pub(in crate::tui) fn answer_events(&self, answer: String) -> Result<Vec<TranscriptEvent>> {
        let store = self.clone();
        background(move || {
            let mut targets = destinations(&answer);
            let mut events = vec![];
            for entry in store.manifest(&store.directory()?)?.current().rev() {
                if entry.take_destination(&mut targets, true) {
                    events.push(entry.event());
                }
            }
            events.reverse();
            Ok(events)
        })
    }

    pub(super) fn inherited(base: &Utf8Path, session: Uuid) -> Result<Vec<Self>> {
        let dir = interactive_session_dir(base, session).join("images");
        direct(base, &dir)?;
        let mut groups = Vec::new();
        if dir.try_exists()? {
            for child in fs::read_dir(dir)? {
                if let Ok(group) = child?.file_name().to_string_lossy().parse::<Uuid>() {
                    groups.push(Self {
                        base: base.to_owned(),
                        last: Default::default(),
                        owner: Owner::Inherited { session, group },
                    });
                }
            }
        }
        Ok(groups)
    }

    #[cfg(test)]
    pub(in crate::tui) fn resolve_inherited(
        base: &Utf8Path,
        session: Uuid,
        id: Uuid,
    ) -> Result<Resolved> {
        let base = base.to_owned();
        background(move || {
            Self::chat_record(&base, session)?;
            for store in Self::inherited(&base, session)? {
                let manifest = store.manifest(&store.directory()?)?;
                if let Some(entry) = manifest.entries.iter().find(|e| e.id == id) {
                    return store.original(entry);
                }
            }
            bail!("Unknown inherited image")
        })
    }
    fn copy(&self, entries: impl Iterator<Item = (Self, Entry)>) -> Result<()> {
        let mut entries = entries.peekable();
        if entries.peek().is_none() {
            return Ok(());
        }
        self.save_entries(entries.map(|(source, mut entry)| {
            let bytes = source.original(&entry).map(|image| image.bytes);
            entry.source = Source::Copy {
                owner: source.owner,
                reference: entry.id,
            };
            (entry, bytes)
        }))?;
        Ok(())
    }

    pub(in crate::tui) fn fork(
        base: &Utf8Path,
        parent: Uuid,
        session: Uuid,
        events: &[TranscriptEvent],
    ) -> Result<()> {
        let ids = references(events);
        if ids.is_empty() {
            return Ok(());
        }
        let base = base.to_owned();
        background(move || {
            let record = Self::chat_record(&base, parent)?;
            let mut groups: Vec<Self> = record
                .turns
                .iter()
                .filter_map(|turn| {
                    Some(Self::turn(
                        &base,
                        parent,
                        turn.index,
                        turn.turn_generation?,
                        None,
                    ))
                })
                .collect();
            groups.extend(Self::inherited(&base, parent)?);
            groups.push(Self::chat_background(&base, parent));
            for source in groups {
                let dest = Self {
                    base: base.clone(),
                    last: Default::default(),
                    owner: Owner::Inherited {
                        session,
                        group: Uuid::new_v4(),
                    },
                };
                let manifest = source.manifest(&source.directory()?)?;
                dest.copy(
                    manifest
                        .current_entries()
                        .filter(|e| ids.contains(&e.id))
                        .map(|e| (source.clone(), e)),
                )?;
            }
            Ok(())
        })
    }

    pub(crate) fn import(
        &self,
        base: &Utf8Path,
        source: &Value,
        proposal: &str,
        events: &[TranscriptEvent],
    ) -> Result<()> {
        let ids = references(events);
        if ids.is_empty() {
            return Ok(());
        }
        let session = serde_json::from_value(source["session_id"].clone())?;
        let ask = source
            .get("ask")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?;
        let mut turns = source["turns"]
            .as_array()
            .context("Missing Plan turns")?
            .iter()
            .rev()
            .map(|turn| {
                Ok(Self::turn(
                    base,
                    session,
                    serde_json::from_value(turn["index"].clone())?,
                    serde_json::from_value(turn["generation"].clone())?,
                    ask,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let proposal = proposal.to_owned();
        let dest = self.clone();
        background(move || {
            let mut priority = destinations(&proposal);
            // The saved reply marker identifies the actual proposal even if
            // later discussion reused the same destination in this turn.
            let proposal_message = turns
                .first()
                .map(|store| -> Result<_> {
                    let record = store.session()?;
                    let turn = match store.owner {
                        Owner::Chat { turn, .. } | Owner::Ask { turn, .. } => turn,
                        _ => unreachable!(),
                    };
                    Ok(
                        match record
                            .turns
                            .iter()
                            .find(|t| t.index == turn)
                            .and_then(|t| t.reply.as_ref())
                        {
                            Some(ReplyMarker::Message {
                                proposal: true,
                                source: ReplySource::Plan { turn, .. },
                                ..
                            }) => Some(format!("plan-{turn}")),
                            Some(ReplyMarker::Message {
                                proposal: true,
                                source: ReplySource::Assistant { key, .. },
                                ..
                            }) => Some(key.clone()),
                            _ => None,
                        },
                    )
                })
                .transpose()?
                .flatten();
            if let Some(key) = ask {
                let current = turns.first().context("Missing Ask Plan turn")?;
                current.session()?;
                let (store, metadata) = key.validated_task(&current.base)?;
                if metadata.is_user_ask() {
                    turns.push(Self::execution(&store, "ask", key.sequence)?);
                }
            }
            let mut proposed = vec![];
            let mut discussion = vec![];
            for (index, store) in turns.into_iter().enumerate() {
                let manifest = store.manifest(&store.directory()?)?;
                for entry in manifest.current_entries().rev() {
                    if !ids.contains(&entry.id) {
                        continue;
                    }
                    let in_proposal = index == 0
                        && proposal_message
                            .as_ref()
                            .is_none_or(|key| key == &entry.message);
                    if entry.take_destination(&mut priority, in_proposal) {
                        proposed.push((store.clone(), entry));
                    } else {
                        discussion.push((store.clone(), entry));
                    }
                }
            }
            dest.copy(proposed.into_iter().chain(discussion))
        })
    }
}
