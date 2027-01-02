use super::model::{
    GitDiffContent, GitSideContentError, diff_bytes, document_from_lines, git_diff_sides,
    git_side_lines, load_git_diff_side,
};
use crate::bounded_process::run_interactive;
use crate::tui::explorer::FILE_SIZE_LIMIT;
use crate::tui::git_panel::git_command::{TUI_GIT_COMMAND_TIMEOUT, run_tui_git_bytes_at};
use crate::tui::git_panel::{GitChangeEntry, GitFileStatus};
use crate::tui::tabs::FileContent;
use anyhow::{Context, Result};
use camino::Utf8Path;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;

fn objects<'a>(bytes: &'a [u8], path: &str, staged: bool) -> Option<Vec<&'a str>> {
    let mut found = None;
    let mut records = bytes.strip_suffix(&[0])?.split(|b| *b == 0);
    while let Some(record) = records.next() {
        // Type 2 consumes an extra NUL-delimited source path. Never treat
        // that path as an ordinary record, even if it resembles one.
        let fields = record.splitn(9, |b| *b == b' ').collect::<Vec<_>>();
        match fields.first().copied()? {
            b"2" => {
                let destination = fields.get(8)?.splitn(2, |b| *b == b' ').nth(1)?;
                if records.next()? == path.as_bytes() || destination == path.as_bytes() {
                    return None;
                }
                continue;
            }
            b"1" if fields.len() == 9 => {}
            b"u" if record.splitn(11, |b| *b == b' ').nth(10)? != path.as_bytes() => continue,
            _ => return None,
        }
        if fields[8] != path.as_bytes() {
            continue;
        }
        if found.is_some()
            || fields[2] != b"N..."
            || !fields[3..6]
                .iter()
                .all(|m| matches!(*m, b"100644" | b"100755"))
            || !matches!(fields[1], b"M." | b".M" | b"MM")
            || fields[1][usize::from(!staged)] != b'M'
        {
            return None;
        }
        let head = std::str::from_utf8(fields[6]).ok()?;
        let index = std::str::from_utf8(fields[7]).ok()?;
        if head.len() != index.len()
            || ![head, index].iter().all(|id| {
                matches!(id.len(), 40 | 64)
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                    && id.bytes().any(|b| b != b'0')
            })
        {
            return None;
        }
        found = Some(if staged {
            vec![head, index]
        } else {
            vec![index]
        });
    }
    found
}

fn batch(mut input: impl Write, output: impl Read, ids: &[String]) -> Result<Vec<FileContent>> {
    let mut reader = BufReader::new(output);
    let mut files = Vec::new();
    for id in ids {
        let mut header = |verb: &str| -> Result<u64> {
            writeln!(input, "{verb} {id}")?;
            input.flush()?;
            let mut line = String::new();
            reader.by_ref().take(128).read_line(&mut line)?;
            let size = line
                .strip_prefix(id)
                .and_then(|s| s.strip_prefix(" blob "))
                .and_then(|s| s.strip_suffix('\n'))
                .context("Invalid git batch header")?;
            Ok(size.parse()?)
        };
        let size = header("info")?;
        if size > FILE_SIZE_LIMIT {
            files.push(FileContent::TooLarge(size));
            break;
        }
        anyhow::ensure!(header("contents")? == size, "Git batch size changed");
        let mut bytes = vec![0; size as usize + 1];
        reader.read_exact(&mut bytes)?;
        anyhow::ensure!(bytes.pop() == Some(b'\n'), "Invalid git batch terminator");
        let file = diff_bytes(bytes);
        let stop = !matches!(file, FileContent::Text(_));
        files.push(file);
        if stop {
            break;
        }
    }
    drop(input);
    anyhow::ensure!(reader.fill_buf()?.is_empty(), "Unexpected git batch output");
    Ok(files)
}

pub(super) fn load(base: &Utf8Path, entry: &GitChangeEntry, path: &str) -> Option<GitDiffContent> {
    if entry.old_path.is_some()
        || !matches!(
            entry.status,
            GitFileStatus::Staged | GitFileStatus::Unstaged
        )
    {
        return None;
    }
    let bytes = run_tui_git_bytes_at(
        base,
        [
            "--literal-pathspecs",
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=no",
        ],
    )
    .ok()?;
    let ids = objects(&bytes, path, entry.status == GitFileStatus::Staged)?
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut command = crate::git::git_command(base);
    command.args(["cat-file", "--batch-command"]);
    crate::git::note_git_spawn_args(&[std::ffi::OsString::from("cat-file")]);
    let result = run_interactive(
        command,
        "git cat-file",
        TUI_GIT_COMMAND_TIMEOUT,
        move |input, output| batch(input, output, &ids),
    );
    let mut files = match result {
        Ok(Some(files)) => files.into_iter(),
        Ok(None) => return None,
        Err(e) => return Some(GitDiffContent::Unreadable(format!("{e:#}"))),
    };
    let (left, mut right) = git_diff_sides(entry);
    let read = || -> std::result::Result<_, GitSideContentError> {
        let old = git_side_lines(files.next().ok_or_else(|| {
            GitSideContentError::Unreadable("Missing Git batch response".into())
        })?)?;
        let new = match files.next() {
            Some(file) => file,
            None if entry.status == GitFileStatus::Staged => {
                return Err(GitSideContentError::Unreadable("Missing index blob".into()));
            }
            None => load_git_diff_side(base, &mut right)
                .map_err(|e| GitSideContentError::Unreadable(format!("{}: {e:#}", right.title)))?,
        };
        let mut doc = document_from_lines(left, right, old, git_side_lines(new)?);
        // A fresh M status includes mode-only changes with identical text.
        doc.clean = false;
        Ok(doc)
    };
    Some(
        read()
            .map(|doc| GitDiffContent::Diff(Arc::new(doc)))
            .unwrap_or_else(GitDiffContent::from),
    )
}

#[cfg(test)]
mod tests {
    use super::{FILE_SIZE_LIMIT, FileContent, batch, objects};

    #[test]
    fn mixed_and_ambiguous_records() {
        let h = "a".repeat(40);
        let i = "b".repeat(40);
        let record = format!("1 MM N... 100644 100644 100644 {h} {i} a b\0");
        assert_eq!(
            objects(record.as_bytes(), "a b", true).unwrap(),
            [h.as_str(), i.as_str()]
        );
        assert_eq!(
            objects(record.as_bytes(), "a b", false).unwrap(),
            [i.as_str()]
        );
        assert!(objects(record.repeat(2).as_bytes(), "a b", true).is_none());
        let rename = format!("2 R. N... 100644 100644 100644 {h} {i} R100 other\0a b\0");
        assert!(objects(format!("{record}{rename}").as_bytes(), "a b", true).is_none());
        for status in ["A.", "D.", "UU", ".R"] {
            assert!(objects(record.replace("MM", status).as_bytes(), "a b", true).is_none());
        }
    }

    #[test]
    fn batch_checks_framing_and_limit() {
        let ids = ["abc".to_owned()];
        for data in [
            "abc tree 1\n",
            "xyz blob 1\n",
            "abc blob 1\nabc blob 2\n",
            "abc blob 1\nabc blob 1\nxx",
            "abc blob 1\nabc blob 1\nx\ny",
        ] {
            assert!(batch(Vec::new(), data.as_bytes(), &ids).is_err());
        }
        let mut commands = Vec::new();
        let data = format!("abc blob {}\n", FILE_SIZE_LIMIT + 1);
        assert!(matches!(
            batch(&mut commands, data.as_bytes(), &ids).unwrap()[0],
            FileContent::TooLarge(_)
        ));
        assert_eq!(commands, b"info abc\n");
        let data = format!(
            "abc blob {0}\nabc blob {0}\n{1}\n",
            FILE_SIZE_LIMIT,
            "x".repeat(FILE_SIZE_LIMIT as usize)
        );
        assert!(matches!(
            batch(Vec::new(), data.as_bytes(), &ids).unwrap()[0],
            FileContent::Text(_)
        ));
    }
}
