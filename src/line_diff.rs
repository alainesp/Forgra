use similar::{DiffTag, TextDiff};

const REPLACE_PAIR_PRODUCT_LIMIT: usize = 1024;
const REPLACE_TEXT_SIZE_LIMIT: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineDiffRowKind {
    Unchanged,
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineDiffRow {
    pub(crate) left_index: Option<usize>,
    pub(crate) right_index: Option<usize>,
    pub(crate) kind: LineDiffRowKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LineDiffStats {
    pub(crate) deleted: u32,
    pub(crate) added: u32,
    pub(crate) modified: u32,
}

pub(crate) fn align_line_diff(left: &[String], right: &[String]) -> Vec<LineDiffRow> {
    let left_refs = left.iter().map(String::as_str).collect::<Vec<_>>();
    let right_refs = right.iter().map(String::as_str).collect::<Vec<_>>();
    let diff = TextDiff::from_slices(&left_refs, &right_refs);
    let mut rows = Vec::new();
    for op in diff.ops() {
        match op.tag() {
            DiffTag::Equal => {
                for (left_index, right_index) in op.old_range().zip(op.new_range()) {
                    push_row(
                        &mut rows,
                        Some(left_index),
                        Some(right_index),
                        LineDiffRowKind::Unchanged,
                    );
                }
            }
            DiffTag::Delete => {
                for left_index in op.old_range() {
                    push_row(&mut rows, Some(left_index), None, LineDiffRowKind::Deleted);
                }
            }
            DiffTag::Insert => {
                for right_index in op.new_range() {
                    push_row(&mut rows, None, Some(right_index), LineDiffRowKind::Added);
                }
            }
            DiffTag::Replace => {
                let left_indices = op.old_range().collect::<Vec<_>>();
                let right_indices = op.new_range().collect::<Vec<_>>();
                push_replacement_rows(&mut rows, left, right, &left_indices, &right_indices);
            }
        }
    }
    rows
}

pub(crate) fn line_diff_stats(left: &[String], right: &[String]) -> LineDiffStats {
    let mut stats = LineDiffStats::default();
    for row in align_line_diff(left, right) {
        match row.kind {
            LineDiffRowKind::Deleted => stats.deleted = stats.deleted.saturating_add(1),
            LineDiffRowKind::Added => stats.added = stats.added.saturating_add(1),
            LineDiffRowKind::Modified => stats.modified = stats.modified.saturating_add(1),
            LineDiffRowKind::Unchanged => {}
        }
    }
    stats
}

fn push_row(
    rows: &mut Vec<LineDiffRow>,
    left_index: Option<usize>,
    right_index: Option<usize>,
    kind: LineDiffRowKind,
) {
    rows.push(LineDiffRow {
        left_index,
        right_index,
        kind,
    });
}

fn push_replacement_rows(
    rows: &mut Vec<LineDiffRow>,
    left: &[String],
    right: &[String],
    left_indices: &[usize],
    right_indices: &[usize],
) {
    if left_indices.len() == right_indices.len()
        || replacement_pairing_exceeds_guard(left, right, left_indices, right_indices)
    {
        push_positional_replacement_rows(rows, left_indices, right_indices);
        return;
    }

    let pairs = best_replacement_pairs(left, right, left_indices, right_indices);
    push_ordered_replacement_rows(rows, left_indices, right_indices, &pairs);
}

fn replacement_pairing_exceeds_guard(
    left: &[String],
    right: &[String],
    left_indices: &[usize],
    right_indices: &[usize],
) -> bool {
    if left_indices.len().saturating_mul(right_indices.len()) > REPLACE_PAIR_PRODUCT_LIMIT {
        return true;
    }

    let left_size = left_indices.iter().fold(0usize, |total, index| {
        total.saturating_add(left[*index].len())
    });
    let right_size = right_indices.iter().fold(0usize, |total, index| {
        total.saturating_add(right[*index].len())
    });
    left_size.saturating_add(right_size) > REPLACE_TEXT_SIZE_LIMIT
}

fn push_positional_replacement_rows(
    rows: &mut Vec<LineDiffRow>,
    left_indices: &[usize],
    right_indices: &[usize],
) {
    let pair_count = left_indices.len().min(right_indices.len());
    for index in 0..pair_count {
        push_row(
            rows,
            Some(left_indices[index]),
            Some(right_indices[index]),
            LineDiffRowKind::Modified,
        );
    }
    for left_index in &left_indices[pair_count..] {
        push_row(rows, Some(*left_index), None, LineDiffRowKind::Deleted);
    }
    for right_index in &right_indices[pair_count..] {
        push_row(rows, None, Some(*right_index), LineDiffRowKind::Added);
    }
}

fn push_ordered_replacement_rows(
    rows: &mut Vec<LineDiffRow>,
    left_indices: &[usize],
    right_indices: &[usize],
    pairs: &[(usize, usize)],
) {
    let mut next_left = 0;
    let mut next_right = 0;

    for &(left_pos, right_pos) in pairs {
        for left_index in &left_indices[next_left..left_pos] {
            push_row(rows, Some(*left_index), None, LineDiffRowKind::Deleted);
        }
        for right_index in &right_indices[next_right..right_pos] {
            push_row(rows, None, Some(*right_index), LineDiffRowKind::Added);
        }
        push_row(
            rows,
            Some(left_indices[left_pos]),
            Some(right_indices[right_pos]),
            LineDiffRowKind::Modified,
        );
        next_left = left_pos + 1;
        next_right = right_pos + 1;
    }

    for left_index in &left_indices[next_left..] {
        push_row(rows, Some(*left_index), None, LineDiffRowKind::Deleted);
    }
    for right_index in &right_indices[next_right..] {
        push_row(rows, None, Some(*right_index), LineDiffRowKind::Added);
    }
}

fn best_replacement_pairs(
    left: &[String],
    right: &[String],
    left_indices: &[usize],
    right_indices: &[usize],
) -> Vec<(usize, usize)> {
    if left_indices.len() <= right_indices.len() {
        best_long_side_positions(
            left_indices.len(),
            right_indices.len(),
            |left_pos, right_pos| {
                line_similarity(
                    left[left_indices[left_pos]].as_str(),
                    right[right_indices[right_pos]].as_str(),
                )
            },
        )
    } else {
        best_long_side_positions(
            right_indices.len(),
            left_indices.len(),
            |right_pos, left_pos| {
                line_similarity(
                    left[left_indices[left_pos]].as_str(),
                    right[right_indices[right_pos]].as_str(),
                )
            },
        )
        .into_iter()
        .map(|(right_pos, left_pos)| (left_pos, right_pos))
        .collect()
    }
}

fn best_long_side_positions(
    short_len: usize,
    long_len: usize,
    score: impl Fn(usize, usize) -> f32,
) -> Vec<(usize, usize)> {
    let mut scores = vec![vec![0.0; long_len]; short_len];
    for (short_pos, row) in scores.iter_mut().enumerate() {
        for (long_pos, value) in row.iter_mut().enumerate() {
            *value = score(short_pos, long_pos);
        }
    }

    let mut best = vec![vec![0.0; long_len + 1]; short_len + 1];
    for short_pos in (0..short_len).rev() {
        for long_pos in (0..long_len).rev() {
            let remaining_short = short_len - short_pos;
            let remaining_long = long_len - long_pos;
            if remaining_long < remaining_short {
                best[short_pos][long_pos] = f32::NEG_INFINITY;
                continue;
            }

            let take = scores[short_pos][long_pos] + best[short_pos + 1][long_pos + 1];
            let skip = best[short_pos][long_pos + 1];
            best[short_pos][long_pos] = take.max(skip);
        }
    }

    let mut pairs = Vec::with_capacity(short_len);
    let mut short_pos = 0;
    let mut long_pos = 0;
    while short_pos < short_len {
        let remaining_short = short_len - short_pos;
        let remaining_long = long_len - long_pos;
        let take = scores[short_pos][long_pos] + best[short_pos + 1][long_pos + 1];
        let skip = best[short_pos][long_pos + 1];
        if remaining_long == remaining_short || take >= skip {
            pairs.push((short_pos, long_pos));
            short_pos += 1;
        }
        long_pos += 1;
    }
    pairs
}

fn line_similarity(left: &str, right: &str) -> f32 {
    TextDiff::from_chars(left, right).ratio()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn kinds(left: &[&str], right: &[&str]) -> Vec<LineDiffRowKind> {
        align_line_diff(&lines(left), &lines(right))
            .into_iter()
            .map(|row| row.kind)
            .collect()
    }

    fn diff_rows(left: &[&str], right: &[&str]) -> Vec<LineDiffRow> {
        align_line_diff(&lines(left), &lines(right))
    }

    #[test]
    fn line_diff_stats_classify_pure_adds() {
        assert_eq!(
            line_diff_stats(&lines(&[]), &lines(&["one", "two"])),
            LineDiffStats {
                deleted: 0,
                added: 2,
                modified: 0
            }
        );
        assert_eq!(
            kinds(&[], &["one", "two"]),
            vec![LineDiffRowKind::Added, LineDiffRowKind::Added]
        );
    }

    #[test]
    fn line_diff_stats_classify_pure_deletes() {
        assert_eq!(
            line_diff_stats(&lines(&["one", "two"]), &lines(&[])),
            LineDiffStats {
                deleted: 2,
                added: 0,
                modified: 0
            }
        );
        assert_eq!(
            kinds(&["one", "two"], &[]),
            vec![LineDiffRowKind::Deleted, LineDiffRowKind::Deleted]
        );
    }

    #[test]
    fn line_diff_stats_classify_one_to_one_modifies() {
        assert_eq!(
            line_diff_stats(&lines(&["old"]), &lines(&["new"])),
            LineDiffStats {
                deleted: 0,
                added: 0,
                modified: 1
            }
        );
        assert_eq!(kinds(&["old"], &["new"]), vec![LineDiffRowKind::Modified]);
    }

    #[test]
    fn line_diff_stats_classify_uneven_replacements() {
        assert_eq!(
            line_diff_stats(&lines(&["old-a", "old-b"]), &lines(&["new-a"])),
            LineDiffStats {
                deleted: 1,
                added: 0,
                modified: 1
            }
        );
        assert_eq!(
            line_diff_stats(&lines(&["old-a"]), &lines(&["new-a", "new-b"])),
            LineDiffStats {
                deleted: 0,
                added: 1,
                modified: 1
            }
        );
    }

    #[test]
    fn uneven_replacement_deletes_extra_old_before_best_modified_pair() {
        assert_eq!(
            diff_rows(
                &["unrelated old line", "let value = old_name;"],
                &["let value = new_name;"]
            ),
            vec![
                LineDiffRow {
                    left_index: Some(0),
                    right_index: None,
                    kind: LineDiffRowKind::Deleted
                },
                LineDiffRow {
                    left_index: Some(1),
                    right_index: Some(0),
                    kind: LineDiffRowKind::Modified
                }
            ]
        );
    }

    #[test]
    fn uneven_replacement_adds_extra_new_before_best_modified_pair() {
        assert_eq!(
            diff_rows(
                &["let value = old_name;"],
                &["unrelated new line", "let value = new_name;"]
            ),
            vec![
                LineDiffRow {
                    left_index: None,
                    right_index: Some(0),
                    kind: LineDiffRowKind::Added
                },
                LineDiffRow {
                    left_index: Some(0),
                    right_index: Some(1),
                    kind: LineDiffRowKind::Modified
                }
            ]
        );
    }

    #[test]
    fn same_size_replacements_remain_positional() {
        assert_eq!(
            diff_rows(&["left-a", "left-b"], &["right-a", "right-b"]),
            vec![
                LineDiffRow {
                    left_index: Some(0),
                    right_index: Some(0),
                    kind: LineDiffRowKind::Modified
                },
                LineDiffRow {
                    left_index: Some(1),
                    right_index: Some(1),
                    kind: LineDiffRowKind::Modified
                }
            ]
        );
    }

    #[test]
    fn large_replacement_blocks_use_positional_fallback() {
        let mut left = vec!["unmatched old prefix".to_owned()];
        left.extend((0..32).map(|index| format!("entry {index}: old value")));
        let right = (0..32)
            .map(|index| format!("entry {index}: new value"))
            .collect::<Vec<_>>();

        let rows = align_line_diff(&left, &right);

        assert_eq!(
            rows.first(),
            Some(&LineDiffRow {
                left_index: Some(0),
                right_index: Some(0),
                kind: LineDiffRowKind::Modified
            })
        );
        assert_eq!(
            rows.last(),
            Some(&LineDiffRow {
                left_index: Some(32),
                right_index: None,
                kind: LineDiffRowKind::Deleted
            })
        );
        assert_eq!(rows.len(), 33);
    }

    #[test]
    fn line_diff_stats_ignore_unchanged_lines() {
        assert_eq!(
            line_diff_stats(&lines(&["same", "old"]), &lines(&["same", "new"])),
            LineDiffStats {
                deleted: 0,
                added: 0,
                modified: 1
            }
        );
        assert_eq!(
            kinds(&["same"], &["same"]),
            vec![LineDiffRowKind::Unchanged]
        );
    }
}
