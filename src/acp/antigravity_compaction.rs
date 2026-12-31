use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;

use super::provider::Provider;
use crate::project_environment::ProjectCommandEnvironment;

pub(super) const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub(super) const COMPACT_SETTLE_TIMEOUT: Duration = Duration::from_millis(300);
pub(super) const COMPACT_SETTLE_STEP: Duration = Duration::from_millis(50);

const ID_PREFIX: &str = "agy-checkpoint:";
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
const CHECKPOINT_MARKER: &[u8] = b"\"CHECKPOINT\"";

#[derive(Debug, Deserialize)]
struct CheckpointLine {
    #[serde(default)]
    step_index: Option<u64>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

fn advertised(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Object(_)) | Some(Value::Bool(true)))
}

pub(super) fn agent_advertises_compaction(init: &Value) -> bool {
    let Some(capabilities) = init.get("agentCapabilities") else {
        return false;
    };
    advertised(capabilities.pointer("/sessionCapabilities/compaction"))
        || advertised(capabilities.pointer("/session_capabilities/compaction"))
        || advertised(capabilities.pointer("/session/compaction"))
        || advertised(capabilities.get("compaction"))
}

fn environment_home(environment: &ProjectCommandEnvironment, name: &str) -> Option<OsString> {
    let matches = |key: &str| {
        if cfg!(windows) {
            key.eq_ignore_ascii_case(name)
        } else {
            key == name
        }
    };
    environment
        .variables()
        .iter()
        .rev()
        .find(|(key, _)| matches(key))
        .map(|(_, value)| value.clone())
        .filter(|value| !value.is_empty())
}

fn resolve_home_dir_with(
    environment: &ProjectCommandEnvironment,
    mut process_var: impl FnMut(&'static str) -> Option<OsString>,
) -> Option<PathBuf> {
    let names = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    names.into_iter().find_map(|name| {
        environment_home(environment, name)
            .or_else(|| process_var(name).filter(|value| !value.is_empty()))
            .map(PathBuf::from)
    })
}

fn resolve_home_dir(environment: &ProjectCommandEnvironment) -> Option<PathBuf> {
    resolve_home_dir_with(environment, std::env::var_os)
}

fn is_safe_session_id(session_id: &str) -> bool {
    if session_id.is_empty()
        || session_id == "."
        || session_id == ".."
        || session_id.contains(['/', '\\', '\0', ':'])
    {
        return false;
    }
    let path = Path::new(session_id);
    let mut components = path.components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    ) && path.is_relative()
}

fn transcript_path(environment: &ProjectCommandEnvironment, session_id: &str) -> Option<PathBuf> {
    if !is_safe_session_id(session_id) {
        return None;
    }
    let home = resolve_home_dir(environment)?;
    Some(
        home.join(".gemini")
            .join("antigravity-cli")
            .join("brain")
            .join(session_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl"),
    )
}

fn session_brain_dir(path: &Path) -> Option<&Path> {
    path.ancestors().nth(3)
}

fn checkpoint_id(line: &[u8]) -> Option<String> {
    if !line
        .windows(CHECKPOINT_MARKER.len())
        .any(|window| window == CHECKPOINT_MARKER)
    {
        return None;
    }
    let parsed: CheckpointLine = serde_json::from_slice(line).ok()?;
    let step_index = parsed.step_index?;
    if parsed.kind.as_deref() != Some("CHECKPOINT")
        || parsed.status.as_deref() != Some("DONE")
        || parsed.source.as_deref() != Some("SYSTEM")
    {
        return None;
    }
    Some(format!("{ID_PREFIX}{step_index}"))
}

fn append_bounded(line: &mut Vec<u8>, oversized: &mut bool, slice: &[u8]) {
    if *oversized || slice.is_empty() {
        return;
    }
    if line.len() + slice.len() > MAX_LINE_BYTES {
        *oversized = true;
        line.clear();
    } else {
        line.extend_from_slice(slice);
    }
}

fn scan_new_checkpoints(
    file: &mut File,
    start: u64,
    limit_len: u64,
) -> std::io::Result<(u64, Vec<String>)> {
    let mut ids = Vec::new();
    if start >= limit_len {
        return Ok((start, ids));
    }
    let mut position = start;
    let mut committed = start;
    let mut remaining = limit_len - start;
    let mut line = Vec::new();
    let mut oversized = false;
    let mut buffer = [0_u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len() as u64) as usize;
        let read = match file.read(&mut buffer[..want]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        remaining -= read as u64;
        let mut segment_start = 0;
        for (index, byte) in buffer[..read].iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            let piece = &buffer[segment_start..index];
            if !oversized {
                let candidate = if line.is_empty() {
                    piece
                } else {
                    append_bounded(&mut line, &mut oversized, piece);
                    &line
                };
                if !oversized && let Some(id) = checkpoint_id(candidate) {
                    ids.push(id);
                }
            }
            line.clear();
            oversized = false;
            committed = position + index as u64 + 1;
            segment_start = index + 1;
        }
        append_bounded(&mut line, &mut oversized, &buffer[segment_start..read]);
        position += read as u64;
    }
    Ok((committed, ids))
}

#[derive(Debug, Default, Clone, Copy)]
struct FileCursor {
    offset: u64,
    last_len: Option<u64>,
    last_modified: Option<SystemTime>,
}

fn poll_new_ids_sync(path: &Path, mut cursor: FileCursor) -> (FileCursor, Vec<String>) {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return (FileCursor::default(), Vec::new());
        }
        Err(_) => return (cursor, Vec::new()),
    };
    if !metadata.is_file() {
        return (cursor, Vec::new());
    }
    let stat_len = metadata.len();
    let stat_modified = metadata.modified().ok();
    let shrunk =
        stat_len < cursor.offset || cursor.last_len.is_some_and(|previous| stat_len < previous);
    if shrunk {
        cursor.offset = 0;
    } else if cursor.last_len == Some(stat_len) && cursor.last_modified == stat_modified {
        return (cursor, Vec::new());
    }
    let Ok(mut file) = File::open(path) else {
        return (cursor, Vec::new());
    };
    let (len, modified) = match file.metadata() {
        Ok(open_meta) if open_meta.is_file() => (open_meta.len(), open_meta.modified().ok()),
        Ok(_) => return (cursor, Vec::new()),
        Err(_) => (stat_len, stat_modified),
    };
    if len < cursor.offset || cursor.last_len.is_some_and(|previous| len < previous) {
        cursor.offset = 0;
    }
    if cursor.offset > 0 && file.seek(SeekFrom::Start(cursor.offset)).is_err() {
        return (cursor, Vec::new());
    }
    let Ok((new_offset, ids)) = scan_new_checkpoints(&mut file, cursor.offset, len) else {
        return (cursor, Vec::new());
    };
    (
        FileCursor {
            offset: new_offset,
            last_len: Some(len),
            last_modified: modified,
        },
        ids,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkKind {
    Thought,
    Message,
}

#[derive(Debug, Default)]
pub(super) struct Watcher {
    path: Option<PathBuf>,
    enabled: bool,
    cursor: FileCursor,
    last_chunk: Option<ChunkKind>,
}

impl Watcher {
    pub(super) fn new(
        provider: Provider,
        environment: &ProjectCommandEnvironment,
        session_id: &str,
        native_compaction: bool,
    ) -> Self {
        let active = provider == Provider::Antigravity && !native_compaction;
        let path = active
            .then(|| transcript_path(environment, session_id))
            .flatten();
        Self {
            enabled: active && path.is_some(),
            path,
            cursor: FileCursor::default(),
            last_chunk: None,
        }
    }

    pub(super) fn disabled() -> Self {
        Self::default()
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn disable(&mut self) {
        self.enabled = false;
    }

    pub(super) fn reset_bursts(&mut self) {
        self.last_chunk = None;
    }

    /// Returns `true` when an incoming current-turn `session/update` marks a
    /// low-frequency event boundary where newly written checkpoints should be
    /// surfaced ahead of the update.
    pub(super) fn is_update_boundary(
        &mut self,
        update: &Value,
        assistant_message: Option<&str>,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        let kind = update["sessionUpdate"].as_str();
        let previous = std::mem::replace(
            &mut self.last_chunk,
            match kind {
                Some("agent_thought_chunk") => Some(ChunkKind::Thought),
                Some("agent_message_chunk") => Some(ChunkKind::Message),
                _ => None,
            },
        );
        match kind {
            Some("tool_call" | "usage_update" | "plan") => true,
            Some("agent_message_chunk") => match update["messageId"].as_str() {
                Some(id) => assistant_message != Some(id),
                None => previous != Some(ChunkKind::Message),
            },
            Some("agent_thought_chunk") => previous != Some(ChunkKind::Thought),
            _ => false,
        }
    }

    pub(super) async fn might_exist(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let Some(path) = self.path.clone() else {
            return false;
        };
        tokio::task::spawn_blocking(move || {
            path.exists() || session_brain_dir(&path).is_some_and(Path::exists)
        })
        .await
        .unwrap_or(false)
    }

    pub(super) async fn seed_baseline(&mut self) -> Vec<String> {
        self.cursor = FileCursor::default();
        self.poll_new_ids().await
    }

    pub(super) async fn poll_new_ids(&mut self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        let Some(path) = self.path.clone() else {
            return Vec::new();
        };
        let cursor = self.cursor;
        let Ok((next_cursor, ids)) =
            tokio::task::spawn_blocking(move || poll_new_ids_sync(&path, cursor)).await
        else {
            return Vec::new();
        };
        self.cursor = next_cursor;
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_utf8_dir;
    use serde_json::json;
    use std::fs::OpenOptions;
    use std::io::Write;

    fn test_environment(home: &str) -> ProjectCommandEnvironment {
        ProjectCommandEnvironment::for_test_vars(&[("USERPROFILE", home), ("HOME", home)])
    }

    fn transcript(home: &str, session_id: &str) -> PathBuf {
        transcript_path(&test_environment(home), session_id).expect("transcript path")
    }

    fn append(path: &Path, line: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(line.as_bytes()).unwrap();
        file.write_all(b"\n").unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn agent_advertises_compaction_detects_supported_shapes_only() {
        for init in [
            json!({"agentCapabilities":{"sessionCapabilities":{"compaction":{}}}}),
            json!({"agentCapabilities":{"session_capabilities":{"compaction":{}}}}),
            json!({"agentCapabilities":{"session":{"compaction":{}}}}),
            json!({"agentCapabilities":{"compaction":{}}}),
            json!({"agentCapabilities":{"compaction":true}}),
        ] {
            assert!(agent_advertises_compaction(&init), "{init}");
        }
        for init in [
            json!({"protocolVersion":1}),
            json!({"agentCapabilities":{}}),
            json!({"agentCapabilities":{"loadSession":true}}),
            json!({"agentCapabilities":{"sessionCapabilities":{"compaction":false}}}),
            json!({"agentCapabilities":{"compaction":null}}),
            json!({"agentCapabilities":{"compaction":[]}}),
            json!({"agentCapabilities":{"compaction":"yes"}}),
        ] {
            assert!(!agent_advertises_compaction(&init), "{init}");
        }
    }

    #[test]
    fn resolve_home_dir_matches_child_process_env_precedence() {
        let (primary, secondary) = if cfg!(windows) {
            ("USERPROFILE", "HOME")
        } else {
            ("HOME", "USERPROFILE")
        };
        let env_secondary_only = ProjectCommandEnvironment::for_test_vars(&[(secondary, "/alt")]);
        let resolved = resolve_home_dir_with(&env_secondary_only, |name| {
            (name == primary).then(|| OsString::from("/process-primary"))
        });
        assert_eq!(resolved, Some(PathBuf::from("/process-primary")));

        let env_primary = ProjectCommandEnvironment::for_test_vars(&[(primary, "/env-primary")]);
        let resolved = resolve_home_dir_with(&env_primary, |name| {
            (name == primary).then(|| OsString::from("/process-primary"))
        });
        assert_eq!(resolved, Some(PathBuf::from("/env-primary")));

        let resolved = resolve_home_dir_with(&env_secondary_only, |_| None);
        assert_eq!(resolved, Some(PathBuf::from("/alt")));
    }

    #[test]
    fn safe_session_ids_reject_path_escapes_and_drive_prefixes() {
        for id in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "C:foo",
            "C:\\x",
            "a\0b",
        ] {
            assert!(!is_safe_session_id(id), "{id:?}");
        }
        assert!(is_safe_session_id("59955d01-891a-4dfc-ab4b-0673dab3738c"));
        assert!(is_safe_session_id("session_1"));
    }

    #[test]
    fn checkpoint_parser_accepts_only_completed_system_checkpoints() {
        assert_eq!(
            checkpoint_id(
                br#"{"step_index":269,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","content":"private summary"}"#
            ),
            Some("agy-checkpoint:269".into())
        );
        for ignored in [
            br#"{"step_index":1,"source":"SYSTEM","type":"USER_INPUT","status":"DONE"}"#.as_slice(),
            br#"{"step_index":2,"source":"SYSTEM","type":"PLANNER_RESPONSE","status":"DONE"}"#,
            br#"{"step_index":3,"source":"SYSTEM","type":"GENERIC","status":"DONE"}"#,
            br#"{"step_index":4,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE"}"#,
            br#"{"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"RUNNING"}"#,
            br#"{"step_index":6,"source":"USER","type":"CHECKPOINT","status":"DONE"}"#,
            br#"{"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
            br#"{"step_index":"7","source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
            br#"{"step_index":8,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE""#,
            b"\xff\xfe{\"step_index\":9,\"source\":\"SYSTEM\",\"type\":\"CHECKPOINT\",\"status\":\"DONE\"}",
            br#"{"step_index":10,"source":"SYSTEM","type":"GENERIC","status":"DONE","content":"CHECKPOINT"}"#,
        ] {
            assert_eq!(checkpoint_id(ignored), None, "{ignored:?}");
        }
    }

    #[test]
    fn update_boundary_tracks_bursts_and_resets_cleanly() {
        let (_temp, root) = temp_utf8_dir();
        let env = test_environment(root.as_str());
        let mut watcher = Watcher::new(Provider::Antigravity, &env, "s", false);

        for kind in ["tool_call", "usage_update", "plan"] {
            assert!(watcher.is_update_boundary(&json!({"sessionUpdate": kind}), None));
        }
        assert!(!watcher.is_update_boundary(&json!({"sessionUpdate": "tool_call_update"}), None));

        // Thought bursts scan only on the first chunk after non-thought activity.
        assert!(watcher.is_update_boundary(&json!({"sessionUpdate": "agent_thought_chunk"}), None));
        assert!(
            !watcher.is_update_boundary(&json!({"sessionUpdate": "agent_thought_chunk"}), None)
        );
        watcher.reset_bursts();
        assert!(watcher.is_update_boundary(&json!({"sessionUpdate": "agent_thought_chunk"}), None));

        // Message chunks without messageId scan once per burst; with messageId scan on ID changes.
        assert!(watcher.is_update_boundary(&json!({"sessionUpdate": "agent_message_chunk"}), None));
        assert!(
            !watcher.is_update_boundary(&json!({"sessionUpdate": "agent_message_chunk"}), None)
        );
        assert!(watcher.is_update_boundary(
            &json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1"}),
            None,
        ));
        assert!(!watcher.is_update_boundary(
            &json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1"}),
            Some("m1"),
        ));
        assert!(watcher.is_update_boundary(
            &json!({"sessionUpdate": "agent_message_chunk", "messageId": "m2"}),
            Some("m1"),
        ));

        watcher.disable();
        assert!(!watcher.is_update_boundary(&json!({"sessionUpdate": "tool_call"}), None));
    }

    #[tokio::test]
    async fn watcher_seeds_and_tails_complete_lines_incrementally() {
        let (_temp, root) = temp_utf8_dir();
        let home = root.join("home");
        let env = test_environment(home.as_str());
        let path = transcript(home.as_str(), "s");
        let path_std = path.clone();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        append(
            &path,
            r#"{"step_index":10,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","content":"private"}"#,
        );
        append(
            &path,
            r#"{"step_index":11,"source":"SYSTEM","type":"GENERIC","status":"DONE"}"#,
        );
        let mut watcher = Watcher::new(Provider::Antigravity, &env, "s", false);
        assert!(watcher.is_enabled());
        assert!(watcher.might_exist().await);
        assert_eq!(watcher.seed_baseline().await, ["agy-checkpoint:10"]);
        let seeded_offset = watcher.cursor.offset;
        assert_eq!(seeded_offset, std::fs::metadata(&path_std).unwrap().len());
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());

        let partial = r#"{"step_index":12,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#;
        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(partial.as_bytes()).unwrap();
            file.sync_all().unwrap();
        }
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());
        assert_eq!(watcher.cursor.offset, seeded_offset);
        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"\n").unwrap();
            file.sync_all().unwrap();
        }
        assert_eq!(watcher.poll_new_ids().await, ["agy-checkpoint:12"]);
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn watcher_resets_after_truncation_recreation_and_malformed_or_oversized_lines() {
        let (_temp, root) = temp_utf8_dir();
        let home = root.join("home");
        let env = test_environment(home.as_str());
        let mut watcher = Watcher::new(Provider::Antigravity, &env, "s", false);
        assert!(!watcher.might_exist().await);
        assert_eq!(watcher.seed_baseline().await, Vec::<String>::new());
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());

        let path = transcript(home.as_str(), "s");
        append(
            &path,
            r#"{"step_index":20,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
        );
        assert!(watcher.might_exist().await);
        assert_eq!(watcher.poll_new_ids().await, ["agy-checkpoint:20"]);

        // Append a long incomplete tail, then shrink to a replacement shorter than
        // last_len while still longer than the committed offset.
        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(&[b'x'; 200]).unwrap();
            file.sync_all().unwrap();
        }
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n",
                r#"{"step_index":4,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
                r#"{"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
            ),
        )
        .unwrap();
        assert_eq!(
            watcher.poll_new_ids().await,
            ["agy-checkpoint:4", "agy-checkpoint:5"]
        );

        // Delete and recreate with a larger file; observing NotFound resets the cursor.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());
        std::fs::write(
            &path,
            format!(
                "{}\n{}\n{}\n",
                r#"{"step_index":6,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","content":"larger recreated file"}"#,
                r#"{"step_index":7,"source":"SYSTEM","type":"GENERIC","status":"DONE","content":"padding to exceed previous length"}"#,
                r#"{"step_index":8,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
            ),
        )
        .unwrap();
        assert_eq!(
            watcher.poll_new_ids().await,
            ["agy-checkpoint:6", "agy-checkpoint:8"]
        );

        {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"not-json\n\xff\xfe\n").unwrap();
            // Oversized line exceeding MAX_LINE_BYTES is discarded cleanly.
            let chunk = [b'a'; 64 * 1024];
            for _ in 0..130 {
                file.write_all(&chunk).unwrap();
            }
            file.write_all(b"\n").unwrap();
            file.write_all(
                b"{\"step_index\":9,\"source\":\"SYSTEM\",\"type\":\"CHECKPOINT\",\"status\":\"DONE\"}\n",
            )
            .unwrap();
            file.sync_all().unwrap();
        }
        assert_eq!(watcher.poll_new_ids().await, ["agy-checkpoint:9"]);

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        assert_eq!(watcher.poll_new_ids().await, Vec::<String>::new());
    }

    #[tokio::test]
    async fn watcher_is_inactive_for_native_compaction_and_other_providers() {
        let (_temp, root) = temp_utf8_dir();
        let home = root.join("home");
        let env = test_environment(home.as_str());
        let path = transcript(home.as_str(), "s");
        append(
            &path,
            r#"{"step_index":30,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
        );

        let mut native = Watcher::new(Provider::Antigravity, &env, "s", true);
        assert!(!native.is_enabled());
        assert!(!native.might_exist().await);
        assert!(native.seed_baseline().await.is_empty());
        assert!(native.poll_new_ids().await.is_empty());

        for provider in [Provider::OpenCode, Provider::Claude, Provider::Copilot] {
            let mut watcher = Watcher::new(provider, &env, "s", false);
            assert!(!watcher.is_enabled(), "{provider:?}");
            assert!(!watcher.might_exist().await, "{provider:?}");
            assert!(watcher.seed_baseline().await.is_empty(), "{provider:?}");
            assert!(watcher.poll_new_ids().await.is_empty(), "{provider:?}");
        }

        let mut disabled = Watcher::new(Provider::Antigravity, &env, "s", false);
        assert_eq!(disabled.seed_baseline().await, ["agy-checkpoint:30"]);
        disabled.disable();
        assert!(!disabled.is_enabled());
        assert!(disabled.poll_new_ids().await.is_empty());
        append(
            &path,
            r#"{"step_index":31,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE"}"#,
        );
        assert!(disabled.poll_new_ids().await.is_empty());

        let unsafe_id = Watcher::new(Provider::Antigravity, &env, "../escape", false);
        assert!(!unsafe_id.is_enabled());
    }
}
