//! Index the verified inline comparison without consulting the checkout or blobs.
use super::saved;
use crate::task_runner::conflict_display_text;
use crate::workflows::types::ImplementationFileLineStats;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum ConflictDiffKind {
    // Index in the proposal's ordered list of extra files.
    File(Option<usize>),
    Header,
    Hunk,
    Added,
    Deleted,
    Context,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::tui) struct ConflictDiff {
    pub lines: Vec<(String, ConflictDiffKind)>,
    pub sections: BTreeMap<String, (usize, Option<ImplementationFileLineStats>)>,
}

impl ConflictDiff {
    pub(in crate::tui) fn parse(diff: &str, paths: &[String]) -> Self {
        use ConflictDiffKind::*;
        let mut lines = Vec::new();
        let mut sections = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut ambiguous = BTreeSet::new();
        for path in paths {
            if !seen.insert(path.as_str()) {
                ambiguous.insert(path.clone());
            }
        }
        // Keep every line, even when one section has no reliable path or counts.
        let mut rest = diff;
        while !rest.is_empty() {
            let (line, tail) = rest.split_once('\n').unwrap_or((rest, ""));
            let Some(header) = line.strip_prefix("diff --git ") else {
                lines.push((conflict_display_text(line), Context));
                rest = tail;
                continue;
            };
            let start = lines.len();
            lines.push((conflict_display_text(line), File(None)));
            let end = if tail.starts_with("diff --git ") {
                0
            } else {
                tail.find("\ndiff --git ").map_or(tail.len(), |n| n + 1)
            };
            let (body, next) = tail.split_at(end);
            rest = next;
            let mut in_hunk = false;
            for line in body.split_terminator('\n') {
                let kind = if line.starts_with("@@") {
                    in_hunk = true;
                    Hunk
                } else if !in_hunk {
                    Header
                } else if line.starts_with('+') {
                    Added
                } else if line.starts_with('-') {
                    Deleted
                } else {
                    Context
                };
                lines.push((conflict_display_text(line), kind));
            }
            let Ok(section) = saved::parse_section(header, body) else {
                continue;
            };
            let name = &section.new;
            if !seen.contains(name.as_str()) {
                continue;
            }
            if sections.contains_key(name)
                || (section.old != *name && seen.contains(section.old.as_str()))
                || !consistent_paths(&section)
            {
                ambiguous.insert(name.clone());
                continue;
            }
            sections.insert(name.clone(), (start, line_stats(name, body)));
        }
        for name in ambiguous {
            sections.remove(&name);
        }
        for (index, path) in paths.iter().enumerate() {
            if let Some((start, _)) = sections.get(path) {
                lines[*start].1 = File(Some(index));
            }
        }
        Self { lines, sections }
    }
}

fn consistent_paths(section: &saved::Section<'_>) -> bool {
    let mut rename = (None, None);
    let mut files = (None, None);
    for line in section.body.lines().take_while(|l| !l.starts_with("@@")) {
        if let Some(from) = line.strip_prefix("rename from ") {
            if rename.0.replace(saved::decode(from)).is_some() {
                return false;
            }
        } else if let Some(to) = line.strip_prefix("rename to ") {
            if rename.1.replace(saved::decode(to)).is_some() {
                return false;
            }
        } else if let Some(old) = line.strip_prefix("--- ") {
            if files
                .0
                .replace(saved::decode(old.trim_end_matches('\t')))
                .is_some()
            {
                return false;
            }
        } else if let Some(new) = line.strip_prefix("+++ ")
            && files
                .1
                .replace(saved::decode(new.trim_end_matches('\t')))
                .is_some()
        {
            return false;
        }
    }
    let renamed = match rename {
        (Some(from), Some(to)) => from == section.old && to == section.new,
        (None, None) => section.old == section.new,
        _ => false,
    };
    renamed
        && match files {
            (None, None) => true,
            (Some(a), Some(b)) => {
                (a == section.source || a == "/dev/null")
                    && (b == section.destination || b == "/dev/null")
                    && (a != "/dev/null" || b != "/dev/null")
            }
            _ => false,
        }
}

fn line_stats(path: &str, body: &str) -> Option<ImplementationFileLineStats> {
    let mut stats = ImplementationFileLineStats {
        path: path.to_owned(),
        deleted: 0,
        added: 0,
        modified: 0,
    };
    let mut lines = body.lines().peekable();
    let mut metadata_only = false;
    let mut file_headers = false;
    while let Some(line) = lines.next_if(|l| !l.starts_with("@@")) {
        if line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("new mode ")
            || line.starts_with("rename to ")
        {
            metadata_only = true;
        } else if line.starts_with("--- ") || line.starts_with("+++ ") {
            file_headers = true;
        } else if !["index ", "old mode ", "similarity index ", "rename from "]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        {
            return None;
        }
    }
    if lines.peek().is_none() {
        return (metadata_only && !file_headers).then_some(stats);
    }
    while let Some(header) = lines.next() {
        let [(_, mut old), (_, mut new)] = saved::hunk_ranges(header).ok()?;
        let mut deleted = 0;
        let mut added = 0;
        // Pair adjacent edits within one change group. Context and hunk
        // boundaries separate groups, but missing-newline markers do not.
        let mut flush = |deleted: u32, added: u32| {
            let paired = deleted.min(added);
            stats.modified += paired;
            stats.deleted += deleted - paired;
            stats.added += added - paired;
        };
        while let Some(line) = lines.next_if(|l| !l.starts_with("@@")) {
            match line.as_bytes().first()? {
                b'-' => {
                    old = old.checked_sub(1)?;
                    deleted += 1;
                }
                b'+' => {
                    new = new.checked_sub(1)?;
                    added += 1;
                }
                b' ' => {
                    old = old.checked_sub(1)?;
                    new = new.checked_sub(1)?;
                    flush(deleted, added);
                    (deleted, added) = (0, 0);
                }
                b'\\' if line == "\\ No newline at end of file" => {}
                _ => return None,
            }
        }
        if old != 0 || new != 0 {
            return None;
        }
        flush(deleted, added);
    }
    Some(stats)
}

#[cfg(test)]
mod tests {
    use super::{ConflictDiff, ConflictDiffKind};

    #[test]
    fn conflict_diff_groups_replacements_per_hunk_and_preserves_literal_markers() {
        let patch = "\
diff --git a/file b/file
--- a/file
+++ b/file
@@ -1,4 +1,4 @@
--- old
-removed
+++ new
 context
-before
+after
+added
@@ -9,2 +9 @@
-old
\\ No newline at end of file
+new
\\ No newline at end of file
-old tail
@@ -15,0 +15 @@
+new tail
";
        let parsed = ConflictDiff::parse(patch, &["file".into()]);
        let (header, stats) = &parsed.sections["file"];
        assert_eq!(*header, 0);
        let stats = stats.as_ref().unwrap();
        assert_eq!((stats.deleted, stats.added, stats.modified), (2, 2, 3));
        assert_eq!(parsed.lines[1].1, ConflictDiffKind::Header);
        assert_eq!(parsed.lines[4].1, ConflictDiffKind::Deleted);
        assert_eq!(parsed.lines[6].1, ConflictDiffKind::Added);
        assert!(parsed.lines.iter().map(|l| l.0.as_str()).eq(patch.lines()));
    }

    #[test]
    fn conflict_diff_maps_quoted_unicode_renames_and_add_delete_by_path() {
        let patch = concat!(
            "diff --git \"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"\n",
            "new file mode 100644\n--- /dev/null\n+++ \"b/caf\\303\\251.rs\"\n",
            "@@ -0,0 +1,2 @@\n+new\n+new\n",
            "diff --git a/dir/a b/old file b/dir/a b/old file\n",
            "deleted file mode 100644\n--- a/dir/a b/old file\t\n+++ /dev/null\n",
            "@@ -1 +0,0 @@\n-gone\n",
            "diff --git a/old file b/文件\nsimilarity index 100%\n",
            "rename from old file\nrename to 文件\n",
            "diff --git a/empty b/empty\nnew file mode 100644\nindex 0000000..e69de29\n",
        );
        let files = ["文件", "empty", "dir/a b/old file", "café.rs"].map(String::from);
        let parsed = ConflictDiff::parse(patch, &files);
        assert_eq!(parsed.sections.len(), 4);
        for (index, (path, expected)) in files
            .iter()
            .zip([(0, 0), (0, 0), (1, 0), (0, 2)])
            .enumerate()
        {
            let (header, counts) = &parsed.sections[path];
            let counts = counts.as_ref().unwrap();
            assert_eq!(parsed.lines[*header].1, ConflictDiffKind::File(Some(index)));
            assert_eq!((counts.deleted, counts.added), expected);
            assert_eq!(counts.modified, 0);
        }
    }

    #[test]
    fn conflict_diff_rejects_ambiguous_headers_and_incomplete_counts_independently() {
        let patch = "\
diff --git a/dup b/dup
@@ -1 +1 @@
-a
+b
diff --git a/dup b/dup
diff --git a/bad b/bad
--- a/bad
+++ b/different
diff --git a/truncated b/truncated
@@ -0,0 +1,2 @@
+just one
diff --git a/file b/file
@@ -1 +1 @@
-a
+b
diff --git a/missing b/missing
Binary files a/missing and b/missing differ
";
        let paths = ["dup", "bad", "truncated", "file", "missing"].map(String::from);
        let diff = ConflictDiff::parse(patch, &paths);
        assert!(!diff.sections.contains_key("dup"));
        assert!(!diff.sections.contains_key("bad"));
        assert_eq!(diff.lines[0].1, ConflictDiffKind::File(None));
        assert!(diff.sections["truncated"].1.is_none());
        assert!(diff.sections["missing"].1.is_none());
        assert_eq!(diff.sections["file"].1.as_ref().unwrap().modified, 1);
        assert!(diff.lines.iter().map(|l| l.0.as_str()).eq(patch.lines()));
        let repeated = ConflictDiff::parse(patch, &["file".into(), "file".into()]);
        assert!(repeated.sections.is_empty());
    }
}
