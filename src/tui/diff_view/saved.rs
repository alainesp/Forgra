use super::*;
use anyhow::ensure;
use std::io::{Read, Write};

const PATCH_LIMIT: u64 = 32 * 1024 * 1024;

pub(super) fn load(
    base: &Utf8Path,
    t: &SavedDiff,
    info: &mut SnapshotInfo,
    checkpoint_cache: &std::sync::Mutex<CheckpointSnapshotCache>,
) -> GitDiffContent {
    if let Some(live) = &t.live {
        let content = load_agent_worktree_git_diff_content(base, live, info, checkpoint_cache);
        if !matches!(content, GitDiffContent::Unreadable(_)) {
            return content;
        }
    }
    info.saved = true;
    info.rename_alias = None;
    snapshot(base, t, info).unwrap_or_else(|e| {
        GitDiffContent::Unreadable(format!("Saved snapshot #{}: {e:#}", t.sequence))
    })
}

fn snapshot(base: &Utf8Path, t: &SavedDiff, info: &mut SnapshotInfo) -> Result<GitDiffContent> {
    let store = ArtifactStore::find_from(base, t.task)?;
    let metadata = store.read_metadata()?;
    let e = metadata
        .execution(t.sequence)
        .context("missing execution")?;
    ensure!(
        metadata.id == t.task && e.step_id == t.step,
        "wrong patch execution"
    );
    let roots = ContainmentRoots::from_existing_dirs([(store.root(), "task directory")])?;
    let relative = Utf8Path::new(&e.execution_dir).join("patch.patch");
    let path = roots.resolve_existing_relative_file(store.root(), &relative, "execution patch")?;
    ensure!(
        path.file_name() == Some("patch.patch")
            && path.parent().and_then(Utf8Path::file_name) == Some(e.execution_dir.as_str()),
        "patch redirects outside its execution"
    );
    let mut patch = String::new();
    std::fs::File::open(path)?
        .take(PATCH_LIMIT + 1)
        .read_to_string(&mut patch)?;
    ensure!(
        patch.len() as u64 <= PATCH_LIMIT,
        "execution patch exceeds 32 MiB"
    );
    let name = normalized_git_object_path(&t.path)?;
    let section = file_section(&patch, &name)?;
    let content = render_section(&metadata.target, &section)?;
    if section.old != section.new {
        info.rename_alias = Some(if section.old == name {
            section.new
        } else {
            section.old
        });
    }
    Ok(content)
}

pub(super) fn decode(s: &str) -> String {
    if s.starts_with('"') {
        crate::git::decode_git_c_style_quoted_path(s)
    } else {
        s.to_owned()
    }
}

pub(super) struct Section<'a> {
    pub(super) old: String,
    pub(super) new: String,
    pub(super) source: String,
    pub(super) destination: String,
    pub(super) body: &'a str,
}

pub(super) fn parse_section<'a>(header: &str, body: &'a str) -> Result<Section<'a>> {
    // Git leaves spaces unquoted. The two encoded names have equal lengths
    // unless renamed, in which case the extended headers give their lengths.
    let mut headers = body
        .lines()
        .take_while(|s| !s.starts_with("@@ ") && *s != "GIT binary patch");
    let rename = headers.find_map(|s| s.strip_prefix("rename from "));
    let (split, prefixed) = if let Some(from) = rename {
        let to = headers
            .next()
            .and_then(|s| s.strip_prefix("rename to "))
            .context("missing rename destination")?;
        let bare = from.len() + 1 + to.len();
        ensure!(
            header.len() == bare || header.len() == bare + 4,
            "invalid rename paths"
        );
        let prefix = header.len() != bare;
        (from.len() + if prefix { 2 } else { 0 }, Some(prefix))
    } else {
        (header.len() / 2, None)
    };
    let (a, b) = header
        .split_at_checked(split)
        .context("invalid patch paths")?;
    let source = decode(a);
    let destination = decode(b.strip_prefix(' ').context("invalid patch separator")?);
    let (old, new) = if prefixed == Some(false) || source == destination {
        (source.as_str(), destination.as_str())
    } else {
        [("a/", "b/"), ("c/", "w/"), ("c/", "i/"), ("i/", "w/")]
            .into_iter()
            .find_map(|(a, b)| Some((source.strip_prefix(a)?, destination.strip_prefix(b)?)))
            .context("invalid patch prefixes")?
    };
    Ok(Section {
        old: old.to_owned(),
        new: new.to_owned(),
        source,
        destination,
        body,
    })
}

fn file_section<'a>(patch: &'a str, path: &str) -> Result<Section<'a>> {
    let mut found = None;
    let mut remaining = patch
        .strip_prefix("diff --git ")
        .context("invalid patch header")?;
    loop {
        let (header, rest) = remaining.split_once('\n').context("missing patch body")?;
        let next = rest.find("\ndiff --git ").map(|i| i + 1);
        let mut section = parse_section(header, &rest[..next.unwrap_or(rest.len())])?;
        section.old = normalized_git_object_path(&section.old)?;
        section.new = normalized_git_object_path(&section.new)?;
        if path == section.old || path == section.new {
            ensure!(found.is_none(), "ambiguous patch path");
            found = Some(section);
        }
        let Some(next) = next else { break };
        remaining = &rest[next + "diff --git ".len()..];
    }
    found.context("file absent from saved patch")
}

fn render_section(repo: &Utf8Path, section: &Section<'_>) -> Result<GitDiffContent> {
    let Section { old, new, body, .. } = section;
    let mut lines = body.split_terminator('\n').peekable();
    let mut index = None;
    let mut added = false;
    let mut deleted = false;
    let mut modes = 0;
    let mut rename = 0;
    let mut headers = 0;
    let mut binary = false;
    while let Some(&line) = lines.peek() {
        if line.starts_with("@@ ") {
            break;
        }
        lines.next();
        if let Some((kind, mode)) = line.rsplit_once(' ')
            && matches!(
                kind,
                "new file mode" | "deleted file mode" | "old mode" | "new mode"
            )
        {
            ensure!(
                mode.len() == 6 && mode.bytes().all(|c| matches!(c, b'0'..=b'7')),
                "invalid file mode"
            );
        }
        if let Some(rest) = line.strip_prefix("index ") {
            let (a, b) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.split_once(".."))
                .context("invalid blob index")?;
            ensure!(
                index.is_none()
                    && a.len() == b.len()
                    && (4..=64).contains(&a.len())
                    && a.bytes().chain(b.bytes()).all(|v| v.is_ascii_hexdigit()),
                "invalid blob IDs"
            );
            index = Some((a, b));
        } else if line.starts_with("new file mode ") {
            added = true
        } else if line.starts_with("deleted file mode ") {
            deleted = true
        } else if line.starts_with("old mode ") {
            modes |= 1
        } else if line.starts_with("new mode ") {
            modes |= 2
        } else if let Some(p) = line.strip_prefix("rename from ") {
            ensure!(decode(p) == *old, "wrong rename source");
            rename |= 1
        } else if let Some(p) = line.strip_prefix("rename to ") {
            ensure!(decode(p) == *new, "wrong rename destination");
            rename |= 2
        } else if let Some(p) = line.strip_prefix("--- ") {
            ensure!(
                decode(p.trim_end_matches('\t'))
                    == if added { "/dev/null" } else { &section.source },
                "wrong source path"
            );
            ensure!(headers == 0, "duplicate source header");
            headers |= 1
        } else if let Some(p) = line.strip_prefix("+++ ") {
            ensure!(
                decode(p.trim_end_matches('\t'))
                    == if deleted {
                        "/dev/null"
                    } else {
                        &section.destination
                    },
                "wrong destination path"
            );
            ensure!(headers == 1, "missing or duplicate source header");
            headers |= 2
        } else if line == "GIT binary patch" || line.starts_with("Binary files ") {
            binary = true;
            if line == "GIT binary patch" {
                let (before, after) = index.context("missing binary blob index")?;
                validate_binary(repo, body, before, after)?;
            } else {
                ensure!(
                    line.ends_with(" differ") && line.contains(" and ") && lines.peek().is_none(),
                    "invalid binary marker"
                );
            }
            break;
        } else {
            ensure!(
                line.starts_with("similarity index "),
                "unexpected patch header"
            )
        }
    }
    ensure!(
        !(added && deleted) && rename == if old == new { 0 } else { 3 } && matches!(modes, 0 | 3),
        "inconsistent patch metadata"
    );
    if !binary
        && lines.peek().is_none()
        && index.is_none()
        && headers == 0
        && !added
        && !deleted
        && (rename == 3 || modes == 3)
    {
        return Ok(GitDiffContent::Diff(
            GitDiffDocument {
                large: false,
                clean: false,
                newline_note: format!(
                    "Saved snapshot · Metadata only · {}",
                    body.lines().collect::<Vec<_>>().join(" · ")
                ),
                left_title: old.clone(),
                right_title: new.clone(),
                left_path: Some(old.into()),
                right_path: Some(new.into()),
                rows: vec![],
            }
            .into(),
        ));
    }
    let (before, after) = index.context("missing blob index")?;
    ensure!(
        added == before.bytes().all(|c| c == b'0') && deleted == after.bytes().all(|c| c == b'0'),
        "inconsistent blob index"
    );
    if binary {
        ensure!(headers == 0, "unexpected binary patch headers");
        return Ok(GitDiffContent::Binary);
    }
    ensure!(
        headers == 3 && lines.peek().is_some()
            || headers == 0 && lines.peek().is_none() && (added || deleted),
        "missing patch hunks"
    );
    let (original_size, original_bytes) = if added {
        (Some(0), Some(Vec::new()))
    } else {
        match crate::git::cat_file_batch_at(
            repo,
            &[before.to_owned()],
            FILE_SIZE_LIMIT,
            super::git_panel::git_command::TUI_GIT_COMMAND_TIMEOUT,
        )?
        .into_iter()
        .next()
        {
            Some(crate::git::BatchObject::Object { bytes, .. }) => {
                (Some(bytes.len() as u64), Some(bytes))
            }
            Some(crate::git::BatchObject::TooLarge { size, .. }) => {
                return Ok(GitDiffContent::TooLarge(size));
            }
            _ => (None, None),
        }
    };
    let hunks = match parse_hunks(lines, added, deleted, original_size)? {
        ParsedHunks::Text(hunks) => hunks,
        ParsedHunks::Unavailable(content) => return Ok(content),
    };
    let side = |title: String, path: &str| GitDiffSide {
        title,
        path: Some(path.into()),
        source: GitContentSource::Empty,
    };
    let left = side(format!("Original: {old}"), old);
    let right = side(format!("Saved snapshot: {new}"), new);
    let original = if added {
        Some(Vec::new())
    } else if let Some(bytes) = original_bytes {
        match git_side_lines(diff_bytes(bytes)) {
            Ok(lines) => Some(lines),
            Err(e) => return Ok(e.into()),
        }
    } else {
        None
    };
    let mut doc = if let Some(original) = original {
        let mut updated = Vec::new();
        let mut pos = 0;
        for (x, _, a, b) in hunks {
            ensure!(
                original.get(x..x + a.len()) == Some(&a),
                "hunk does not match original blob"
            );
            updated.extend_from_slice(&original[pos..x]);
            updated.extend(b);
            pos = x + a.len();
        }
        updated.extend_from_slice(&original[pos..]);
        let size = updated.iter().map(String::len).sum::<usize>() as u64;
        if size > FILE_SIZE_LIMIT {
            return Ok(GitDiffContent::TooLarge(size));
        }
        if deleted {
            ensure!(updated.is_empty(), "incomplete deletion")
        } else {
            verify_result(repo, &updated, after)?
        }
        document_from_lines(left, right, original, updated)
    } else {
        let mut doc = document_from_lines(left, right, vec![], vec![]);
        doc.right_title = format!("Saved sections only: {new}");
        doc.newline_note = "Saved sections only · original blob unavailable".into();
        doc.clean = false;
        let mut last = 0;
        let mut sizes = [0usize; 2];
        for (x, y, a, b) in hunks {
            sizes[0] += a.iter().map(String::len).sum::<usize>();
            sizes[1] += b.iter().map(String::len).sum::<usize>();
            doc.large = sizes[0].max(sizes[1]) > preview_layout::INLINE as usize;
            if x > last {
                let gap = DiffLine {
                    number: 0,
                    text: "⋯ omitted lines ⋯".into(),
                };
                doc.rows.push(DiffRow {
                    left: Some(gap.clone()),
                    right: Some(gap),
                    kind: DiffRowKind::Unchanged,
                });
            }
            last = x + a.len();
            for mut row in align_diff_lines(&a, &b) {
                for (line, offset) in [(&mut row.left, x), (&mut row.right, y)] {
                    if let Some(l) = line {
                        l.number += offset;
                        l.text.truncate(l.text.trim_end_matches(['\r', '\n']).len());
                    }
                }
                doc.rows.push(row);
            }
        }
        doc
    };
    if added || deleted {
        let action = if added { "Added file" } else { "Deleted file" };
        doc.newline_note = format!("Saved snapshot · {action} {}", doc.newline_note);
    }
    Ok(GitDiffContent::Diff(doc.into()))
}

fn range(value: &str) -> Result<(usize, usize)> {
    let (start, count) = value.split_once(',').unwrap_or((value, "1"));
    let start = start.parse::<u32>()? as usize;
    let count = count.parse::<u32>()? as usize;
    Ok((
        start
            .checked_sub(usize::from(count != 0))
            .context("invalid hunk start")?,
        count,
    ))
}

pub(super) fn hunk_ranges(header: &str) -> Result<[(usize, usize); 2]> {
    let ranges = header
        .strip_prefix("@@ -")
        .and_then(|s| s.split_once(" @@"))
        .and_then(|(s, _)| s.split_once(" +"))
        .context("invalid hunk header")?;
    Ok([range(ranges.0)?, range(ranges.1)?])
}

fn validate_binary(repo: &Utf8Path, body: &str, before: &str, after: &str) -> Result<()> {
    let (_, payload) = body
        .split_once("GIT binary patch\n")
        .context("missing binary payload")?;
    let mut blocks = payload.split("\n\n");
    // --binary writes forward and reverse blocks. Git accepts a missing reverse
    // block, so check both and bound their declared sizes before decoding.
    for _ in 0..2 {
        let (header, data) = blocks
            .next()
            .and_then(|s| s.split_once('\n'))
            .context("truncated binary patch")?;
        let size = header
            .strip_prefix("literal ")
            .or_else(|| header.strip_prefix("delta "))
            .context("invalid binary block")?
            .parse::<u64>()?;
        ensure!(
            !data.is_empty() && size <= PATCH_LIMIT,
            "empty or oversized binary patch block"
        );
    }
    ensure!(
        blocks.next() == Some("") && blocks.next().is_none(),
        "invalid binary patch ending"
    );
    // --numstat only parses input, with no index or worktree updates.
    let input =
        format!("diff --git a/file b/file\nindex {before}..{after}\nGIT binary patch\n{payload}");
    let output = git_with_input(repo, &["apply", "--numstat", "-"], input.as_bytes())?;
    ensure!(
        output.status.success() && output.stdout.starts_with(b"-\t-\t"),
        "corrupt binary patch"
    );
    Ok(())
}

// hash-object without -w only computes the blob ID. This also detects a
// truncated patch that ends exactly between two otherwise valid hunks.
fn verify_result(repo: &Utf8Path, lines: &[String], expected: &str) -> Result<()> {
    let output = git_with_input(repo, &["hash-object", "--stdin"], lines.concat().as_bytes())?;
    ensure!(
        output.status.success() && output.stdout.starts_with(expected.as_bytes()),
        "saved result does not match patch blob ID"
    );
    Ok(())
}

fn git_with_input(repo: &Utf8Path, args: &[&str], input: &[u8]) -> Result<std::process::Output> {
    use std::process::Stdio;
    let mut command = crate::git::git_command(repo);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::git::note_git_spawn_args(&[args.first().unwrap_or(&"git").to_string().into()]);
    let mut child = command.spawn()?;
    let written = child
        .stdin
        .take()
        .context("missing git stdin")?
        .write_all(input);
    let output = child.wait_with_output()?;
    written?;
    Ok(output)
}

type Hunk = (usize, usize, Vec<String>, Vec<String>);

enum ParsedHunks {
    Text(Vec<Hunk>),
    Unavailable(GitDiffContent),
}

fn parse_hunks(
    mut lines: std::iter::Peekable<std::str::SplitTerminator<'_, char>>,
    added: bool,
    deleted: bool,
    original_size: Option<u64>,
) -> Result<ParsedHunks> {
    // Measure borrowed lines first. Even a one-byte line would otherwise
    // allocate a String on each affected side before we reject a large patch.
    let mut probe = lines.clone();
    let mut sizes = [0_u64; 2];
    while let Some(line) = probe.next() {
        if line.starts_with("@@ ") {
            continue;
        }
        let (tag, text) = line.split_at_checked(1).context("invalid hunk line")?;
        if text.contains('\0') {
            return Ok(ParsedHunks::Unavailable(GitDiffContent::Binary));
        }
        ensure!(matches!(tag, " " | "-" | "+"), "invalid hunk marker");
        let newline = probe.next_if_eq(&"\\ No newline at end of file").is_none();
        let len = text.len() as u64 + u64::from(newline);
        if tag != "+" {
            sizes[0] += len;
        }
        if tag != "-" {
            sizes[1] += len;
        }
    }
    // Both sides include the same unchanged bytes outside the saved hunks.
    let unchanged = original_size
        .unwrap_or(sizes[0])
        .checked_sub(sizes[0])
        .context("hunks exceed original blob")?;
    let size = unchanged + sizes[0].max(sizes[1]);
    if size > FILE_SIZE_LIMIT {
        return Ok(ParsedHunks::Unavailable(GitDiffContent::TooLarge(size)));
    }
    let mut hunks = Vec::new();
    let mut end = [0, 0];
    while let Some(header) = lines.next() {
        let [(x, n), (y, m)] = hunk_ranges(header)?;
        ensure!(
            x >= end[0] && y >= end[1] && x - end[0] == y - end[1],
            "inconsistent hunk positions"
        );
        let mut left = Vec::new();
        let mut right = Vec::new();
        while let Some(&line) = lines.peek() {
            if line.starts_with("@@ ") {
                break;
            }
            lines.next();
            let (tag, text) = line.split_at_checked(1).context("invalid hunk line")?;
            let mut text = text.to_owned();
            if lines.peek() == Some(&"\\ No newline at end of file") {
                lines.next();
            } else {
                text.push('\n')
            }
            if tag != "+" {
                left.push(text.clone())
            }
            if tag != "-" {
                right.push(text)
            }
        }
        ensure!(
            (!added || n == 0)
                && (!deleted || m == 0)
                && left.len() == n
                && right.len() == m
                && left != right,
            "invalid hunk counts or contents"
        );
        end = [x + n, y + m];
        hunks.push((x, y, left, right));
    }
    Ok(ParsedHunks::Text(hunks))
}

#[test]
fn preview_limit_saved_short_lines_measure_through_final_marker() {
    let body = format!(
        "@@ -0,0 +1,2097154 @@\n{}+end\n\\ No newline at end of file\n",
        "+\n".repeat(2_097_153)
    );
    assert!(matches!(
        parse_hunks(body.split_terminator('\n').peekable(), true, false, Some(0)).unwrap(),
        ParsedHunks::Unavailable(GitDiffContent::TooLarge(2_097_156))
    ));
}

#[test]
fn preview_limit_saved_hunks_counts_each_side() {
    for size in [262_145, 2_097_152, 2_097_153] {
        let body = format!(
            "@@ -1 +1 @@\n-{}\n+{}\n",
            "a".repeat(size - 1),
            "b".repeat(size - 1)
        );
        match parse_hunks(body.split_terminator('\n').peekable(), false, false, None).unwrap() {
            ParsedHunks::Text(_) => assert!(size <= 2_097_152),
            ParsedHunks::Unavailable(GitDiffContent::TooLarge(n)) => assert_eq!(n, 2_097_153),
            _ => panic!("unexpected saved patch result"),
        }
    }
}

#[test]
fn preview_limit_saved_counts_unchanged_bytes_outside_hunks() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Utf8Path::from_path(dir.path()).unwrap();
    crate::git::run_git_status_at(repo, ["init", "-q"]).unwrap();
    let blob = git_with_input(repo, &["hash-object", "-w", "--stdin"], b"keep\nold\n").unwrap();
    let before = std::str::from_utf8(&blob.stdout).unwrap().trim();
    for size in [2_097_152, 2_097_153] {
        let patch = format!(
            "diff --git a/file b/file\nindex {before}..{}\n--- a/file\n+++ b/file\n@@ -2 +2 @@\n-old\n+{}\n",
            "1".repeat(before.len()),
            "x".repeat(size - 1)
        );
        let section = file_section(&patch, "file").unwrap();
        assert!(matches!(
            render_section(repo, &section).unwrap(),
            GitDiffContent::TooLarge(n) if n == size as u64 + 5
        ));
    }
}
