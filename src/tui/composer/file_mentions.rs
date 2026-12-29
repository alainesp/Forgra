use super::*;
use crate::path_containment::ContainmentRoots;

const FILE_MENTION_SAMPLE_LIMIT: u64 = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct FileMentionCompletion {
    pub(in crate::tui) selected: usize,
    pub(in crate::tui) token_start: usize,
    pub(in crate::tui) token_end: usize,
    pub(in crate::tui) matches: Vec<FileMentionCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct FileMentionCandidate {
    pub(in crate::tui) path: String,
    pub(in crate::tui) changed: bool,
}

/// Text-vs-binary classification memo keyed by absolute path, validated by
/// (size, modified) on every use. Persisted across repository-index loads
/// so an unchanged file is sampled once per session, not once per refresh.
pub(in crate::tui) type MentionTextCache =
    std::collections::BTreeMap<String, (u64, Option<(u64, u32)>, bool)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) struct FileMentionCandidateRefreshSession {
    pub(in crate::tui) token_start: usize,
}

#[cfg(test)]
pub(in crate::tui) fn file_mention_completion(
    prompt: &str,
    cursor: usize,
    selected: usize,
    candidates: impl FnOnce() -> Vec<FileMentionCandidate>,
) -> Option<FileMentionCompletion> {
    file_mention_completion_from_iter(prompt, cursor, selected, candidates())
}

pub(in crate::tui) fn file_mention_completion_from_candidates(
    prompt: &str,
    cursor: usize,
    selected: usize,
    candidates: &[FileMentionCandidate],
) -> Option<FileMentionCompletion> {
    file_mention_completion_from_iter(prompt, cursor, selected, candidates.iter().cloned())
}

fn file_mention_completion_from_iter(
    prompt: &str,
    cursor: usize,
    selected: usize,
    candidates: impl IntoIterator<Item = FileMentionCandidate>,
) -> Option<FileMentionCompletion> {
    let token = file_mention_token_at(prompt, cursor)?;
    let query = token.query.to_ascii_lowercase();
    let matches = candidates
        .into_iter()
        .filter(|candidate| candidate.path.to_ascii_lowercase().contains(&query))
        .collect::<Vec<_>>();
    Some(FileMentionCompletion {
        selected: selected.min(matches.len().saturating_sub(1)),
        token_start: token.start,
        token_end: token.end,
        matches,
    })
}

pub(in crate::tui) fn load_file_mention_candidates(
    base: &Utf8Path,
    allowed_root: &Utf8Path,
    git_status: &GitStatusSnapshot,
    mention_text_cache: &mut MentionTextCache,
) -> Vec<FileMentionCandidate> {
    let Ok(roots) =
        ContainmentRoots::from_existing_dirs([(allowed_root, "file mention workspace root")])
    else {
        return Vec::new();
    };
    let mut command = crate::git::git_command(base);
    command.args([
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
    ]);
    crate::git::note_git_spawn_args(&[std::ffi::OsString::from("ls-files")]);
    let Ok(output) = command.output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let changed_paths = git_status_paths(git_status)
        .into_iter()
        .map(|(path, _)| path)
        .collect::<BTreeSet<_>>();
    let mut candidates = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .filter_map(|path| String::from_utf8(path.to_vec()).ok())
        .map(|path| path.replace('\\', "/"))
        .filter(|path| file_mention_path_is_eligible(base, &roots, path, mention_text_cache))
        .map(|path| FileMentionCandidate {
            changed: changed_paths.contains(&path),
            path,
        })
        .collect::<Vec<_>>();

    candidates.sort_by(|left, right| {
        right
            .changed
            .cmp(&left.changed)
            .then_with(|| {
                left.path
                    .to_ascii_lowercase()
                    .cmp(&right.path.to_ascii_lowercase())
            })
            .then_with(|| left.path.cmp(&right.path))
    });
    candidates
}

fn file_mention_path_is_eligible(
    base: &Utf8Path,
    roots: &ContainmentRoots,
    relative: &str,
    mention_text_cache: &mut MentionTextCache,
) -> bool {
    let Ok(path) = roots.resolve_existing_relative_file(
        base,
        Utf8Path::new(relative),
        "file mention candidate",
    ) else {
        return false;
    };
    if file_mention_known_asset(relative) {
        return true;
    }
    if file_mention_blocked_binary_extension(relative) {
        return false;
    }
    // Classify only new or changed files; unchanged (size, modified)
    // entries reuse the previous sampling result.
    let key = path.as_str().to_owned();
    let stamp = fs::metadata(&path).ok().map(|metadata| {
        (
            metadata.len(),
            metadata
                .modified()
                .ok()
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|elapsed| (elapsed.as_secs(), elapsed.subsec_nanos())),
        )
    });
    if let Some((size, modified)) = stamp
        && let Some((cached_size, cached_modified, text)) = mention_text_cache.get(&key).copied()
        && cached_size == size
        && cached_modified == modified
    {
        return text;
    }
    let text = file_mention_looks_text(&path);
    if let Some((size, modified)) = stamp {
        if mention_text_cache.len() >= 4096 {
            mention_text_cache.retain(|path, _| std::path::Path::new(path).exists());
            while mention_text_cache.len() >= 4096
                && let Some(oldest) = mention_text_cache.keys().next().cloned()
            {
                mention_text_cache.remove(&oldest);
            }
        }
        mention_text_cache.insert(key, (size, modified, text));
    }
    text
}

fn file_mention_known_asset(relative: &str) -> bool {
    matches!(
        file_extension_lower(relative).as_deref(),
        Some(
            "bmp"
                | "doc"
                | "docx"
                | "gif"
                | "jpeg"
                | "jpg"
                | "md"
                | "odf"
                | "ods"
                | "odt"
                | "pdf"
                | "png"
                | "ppt"
                | "pptx"
                | "rtf"
                | "svg"
                | "tif"
                | "tiff"
                | "txt"
                | "webp"
                | "xls"
                | "xlsx"
        )
    )
}

fn file_mention_blocked_binary_extension(relative: &str) -> bool {
    matches!(
        file_extension_lower(relative).as_deref(),
        Some(
            "7z" | "a"
                | "app"
                | "ar"
                | "bin"
                | "bz2"
                | "class"
                | "dll"
                | "dmg"
                | "dylib"
                | "exe"
                | "gz"
                | "iso"
                | "jar"
                | "lib"
                | "msi"
                | "o"
                | "obj"
                | "pdb"
                | "pyc"
                | "rar"
                | "so"
                | "tar"
                | "tgz"
                | "wasm"
                | "xz"
                | "zip"
        )
    )
}

fn file_extension_lower(relative: &str) -> Option<String> {
    Utf8Path::new(relative)
        .extension()
        .map(|extension| extension.to_ascii_lowercase())
}

fn file_mention_looks_text(path: &Utf8Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    let mut sample = file.take(FILE_MENTION_SAMPLE_LIMIT);
    if sample.read_to_end(&mut bytes).is_err() {
        return false;
    }
    !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok()
}

pub(in crate::tui) fn file_mention_text(path: &str) -> String {
    if path.chars().any(char::is_whitespace) || path.contains('"') {
        format!("@\"{}\"", path.replace('"', "\\\""))
    } else {
        format!("@{path}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct FileMentionToken {
    pub(in crate::tui) start: usize,
    pub(in crate::tui) end: usize,
    pub(in crate::tui) query: String,
}

pub(in crate::tui) fn file_mention_token_at(
    prompt: &str,
    cursor: usize,
) -> Option<FileMentionToken> {
    let cursor = clamp_to_char_boundary(prompt, cursor);
    for (index, ch) in prompt[..cursor].char_indices().rev() {
        if ch == '@' && file_mention_has_valid_boundary(prompt, index) {
            return file_mention_token_at_start(prompt, index, cursor);
        }
    }
    None
}

fn file_mention_token_at_start(
    prompt: &str,
    start: usize,
    cursor: usize,
) -> Option<FileMentionToken> {
    let after_at = start + '@'.len_utf8();
    if cursor < after_at {
        return None;
    }
    if prompt[after_at..].starts_with('{') {
        return None;
    }

    if prompt[after_at..].starts_with('"') {
        let query_start = after_at + '"'.len_utf8();
        if cursor < query_start {
            return None;
        }
        let closing_quote = prompt[query_start..]
            .char_indices()
            .find(|(_, ch)| *ch == '"')
            .map(|(offset, _)| query_start + offset);
        if let Some(closing_quote) = closing_quote
            && cursor > closing_quote
        {
            return None;
        }
        let end = closing_quote.map_or(prompt.len(), |index| index + '"'.len_utf8());
        return Some(FileMentionToken {
            start,
            end,
            query: prompt[query_start..cursor].to_owned(),
        });
    }

    let end = prompt[after_at..]
        .char_indices()
        .find(|(_, ch)| file_mention_unquoted_terminator(*ch))
        .map_or(prompt.len(), |(offset, _)| after_at + offset);
    if cursor > end {
        return None;
    }
    Some(FileMentionToken {
        start,
        end,
        query: prompt[after_at..cursor].to_owned(),
    })
}

fn file_mention_has_valid_boundary(prompt: &str, mention_start: usize) -> bool {
    mention_start == 0
        || prompt[..mention_start]
            .chars()
            .next_back()
            .is_some_and(file_mention_boundary)
}

fn file_mention_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '[' | '(' | '{' | '<' | ',' | ':' | ';' | '=' | '\'' | '"'
        )
}

fn file_mention_unquoted_terminator(ch: char) -> bool {
    ch.is_whitespace() || file_mention_no_space_before(ch)
}

pub(in crate::tui) fn file_mention_no_space_before(ch: char) -> bool {
    matches!(ch, ']' | ')' | '}' | '>' | ',' | ';' | ':' | '\'' | '"')
}

pub(in crate::tui) fn prompt_file_mention_ranges(prompt: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while let Some((start, end)) = next_prompt_file_mention(prompt, cursor, prompt.len()) {
        ranges.push((start, end));
        cursor = end;
    }
    ranges
}

fn next_prompt_file_mention(prompt: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    for (offset, ch) in prompt[start..end].char_indices() {
        if ch != '@' {
            continue;
        }
        let mention_start = start + offset;
        if !file_mention_has_valid_boundary(prompt, mention_start) {
            continue;
        }
        let after_at = mention_start + ch.len_utf8();
        if after_at >= prompt.len() || prompt[after_at..].starts_with('{') {
            continue;
        }
        if prompt[after_at..].starts_with('"') {
            let path_start = after_at + '"'.len_utf8();
            let Some(closing_quote) = prompt[path_start..]
                .char_indices()
                .find(|(_, ch)| *ch == '"')
                .map(|(quote_offset, _)| path_start + quote_offset)
            else {
                continue;
            };
            if closing_quote > path_start {
                return Some((mention_start, (closing_quote + '"'.len_utf8()).min(end)));
            }
            continue;
        }
        let mention_end = prompt[after_at..]
            .char_indices()
            .find(|(_, ch)| file_mention_unquoted_terminator(*ch))
            .map_or(prompt.len(), |(path_offset, _)| after_at + path_offset);
        if mention_end > after_at {
            return Some((mention_start, mention_end.min(end)));
        }
    }
    None
}
