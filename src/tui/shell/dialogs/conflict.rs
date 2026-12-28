use super::*;
use crate::task_runner::{VerifiedConflictReview, conflict_display_text};
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::tui) struct ConflictPresentation {
    summary: String,
    conflicts: Vec<String>,
    changes: Vec<Change>,
    stats: LineStats,
    source: ConflictSource,
}

#[derive(Debug, PartialEq, Eq)]
enum ConflictSource {
    // saved_question_is_current compares the full artifact, including stats
    // that could not be matched to a displayed status row.
    Git(GitConflictResolutionCheckpoint),
    Review(Extra),
}

#[derive(Debug, PartialEq, Eq)]
struct Extra {
    status: Vec<StatusRow>,
    diff: Vec<(String, ConflictDiffKind)>,
}

#[derive(Debug, PartialEq, Eq)]
struct Change {
    label: StatusRow,
    stats: Option<ImplementationFileLineStats>,
    linked: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct StatusRow {
    text: String,
    codes: Option<(char, char)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct ConflictLink {
    rows: Range<usize>,
    destination: usize,
}

impl TuiApp {
    pub(super) fn conflict_file_at(
        &self,
        body: &SelectableDialogBody,
        position: SelectableTextPosition,
    ) -> Option<DialogFilePress> {
        let hit = self.layout.approval_body_hit.as_ref()?;
        let link = hit
            .conflict_links
            .iter()
            .find(|link| link.rows.contains(&position.row))?;
        let review = self.layout.displayed_conflict_review?;
        let question = self.pending_user_question_dialog()?;
        let current = self
            .recent_task(question.task_id)?
            .metadata
            .step(&question.step_id)?;
        if !review.verified
            || hit.key != question.key
            || question.conflict_review() != Some(review)
            || current.retry_state.conflict_review != Some(review.review)
            || self.user_question_state.as_ref()?.approval_body_scroll != hit.scroll
        {
            return None;
        }
        // Don't make the indentation, alignment spaces or trailing margin clickable.
        let mut end = 0;
        let span = body.rows.get(position.row)?.spans.iter().find(|span| {
            end += span.width();
            end > position.column
        })?;
        if !span.style.add_modifier.contains(Modifier::UNDERLINED)
            && !span.content.starts_with(['-', '+', '~'])
        {
            return None;
        }
        Some(DialogFilePress::Conflict {
            key: question.key,
            review,
            position,
            destination: link.destination,
        })
    }
}

fn display_path(path: &str) -> String {
    conflict_display_text(path)
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

impl StatusRow {
    fn new(line: &str, codes: Option<(char, char)>) -> Self {
        if let Some((a, b)) = codes
            && (a.is_control() || b.is_control())
        {
            return Self {
                text: conflict_display_text(&format!("{a}{b} {line}")),
                codes: None,
            };
        }
        Self {
            text: conflict_display_text(line),
            codes,
        }
    }

    fn line(&self, palette: ThemePalette) -> Line<'static> {
        let Some((index, worktree)) = self.codes else {
            return Line::from(Span::styled(self.text.clone(), palette.text_style()));
        };
        let (index_style, worktree_style) = git_conflict_status_styles(index, worktree, palette);
        Line::from(vec![
            Span::styled(index.to_string(), index_style),
            Span::styled(worktree.to_string(), worktree_style),
            Span::styled(" ", palette.text_style()),
            Span::styled(self.text.clone(), palette.text_style()),
        ])
    }
}

impl ConflictPresentation {
    pub(super) fn git(result: GitConflictResolutionCheckpoint) -> Self {
        let mut by_path = result
            .file_line_stats
            .iter()
            .flatten()
            .map(|s| (s.path.as_str(), s))
            .collect::<BTreeMap<_, _>>();
        let changes = result
            .status_porcelain
            .lines()
            .map(crate::git::parse_git_conflict_status_row)
            .filter(|row| !row.line.trim().is_empty())
            .map(|row| Change {
                label: StatusRow::new(row.remainder, row.status),
                stats: row
                    .destination_path
                    .as_deref()
                    .and_then(|path| by_path.remove(path))
                    .cloned(),
                linked: false,
            })
            .collect::<Vec<_>>();
        Self {
            summary: conflict_display_text(&result.summary),
            conflicts: result
                .originally_conflicted_paths
                .iter()
                .map(|path| display_path(path))
                .collect(),
            stats: LineStats::measure(changes.iter().map(|change| change.stats.as_ref())),
            changes,
            source: ConflictSource::Git(result),
        }
    }

    pub(super) fn extra(review: VerifiedConflictReview) -> Self {
        let ConflictDiff {
            lines,
            mut sections,
        } = ConflictDiff::parse(&review.diff, &review.paths);
        let changes = review
            .paths
            .into_iter()
            .map(|path| {
                let section = sections.remove(&path);
                Change {
                    label: StatusRow {
                        text: display_path(&path),
                        codes: None,
                    },
                    linked: section.is_some(),
                    stats: section.and_then(|(_, stats)| stats),
                }
            })
            .collect::<Vec<_>>();
        let status = review
            .status
            .lines()
            .map(crate::git::parse_git_conflict_status_row)
            .map(|row| StatusRow::new(row.remainder, row.status))
            .collect();
        Self {
            summary: conflict_display_text(&review.summary),
            conflicts: review
                .conflicts
                .iter()
                .map(|path| display_path(path))
                .collect(),
            stats: LineStats::measure(changes.iter().map(|change| change.stats.as_ref())),
            changes,
            source: ConflictSource::Review(Extra {
                status,
                diff: lines,
            }),
        }
    }

    pub(super) fn body(
        &self,
        width: u16,
        palette: ThemePalette,
        icon_mode: IconMode,
    ) -> (SelectableDialogBody, Vec<ConflictLink>) {
        let mut body = CheckpointBuilder::new(&self.summary, width, palette, icon_mode);
        let (title, original) = if matches!(self.source, ConflictSource::Review(_)) {
            ("Extra changes", "Original conflicts")
        } else {
            ("Git changes", "Originally conflicted paths")
        };
        body.push(
            self.stats
                .heading(format!("{title} ({})", self.changes.len()), palette),
        );
        if self.changes.is_empty() {
            body.push(Line::from(Span::styled("Clean", palette.muted_style())));
        }
        let longest = self
            .changes
            .iter()
            .map(|c| c.label.text.width() + if c.label.codes.is_some() { 3 } else { 0 })
            .max()
            .unwrap_or_default();
        let column = self.stats.column(width, longest);
        let mut file_rows = Vec::with_capacity(self.changes.len());
        for change in &self.changes {
            let label = if matches!(self.source, ConflictSource::Review(_)) {
                let mut style = Style::default().fg(palette.accent);
                if change.linked {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                Line::from(Span::styled(change.label.text.clone(), style))
            } else {
                change.label.line(palette)
            };
            let slots = if self.stats.available {
                self.stats.slots(change.stats.as_ref(), palette)
            } else {
                Line::default()
            };
            file_rows.push(body.text.push_aligned(label, slots, column));
        }
        body.push(Line::default());
        body.push(checkpoint_subsection_heading(
            format!("{original} ({})", self.conflicts.len()),
            palette,
        ));
        if self.conflicts.is_empty() {
            body.push(Line::from(Span::styled("None", palette.muted_style())));
        }
        for path in &self.conflicts {
            body.push(Line::from(Span::styled(
                path.clone(),
                Style::default().fg(palette.warning),
            )));
        }
        let mut links = Vec::new();
        if let ConflictSource::Review(extra) = &self.source {
            body.push(Line::default());
            body.push(checkpoint_subsection_heading("Git status", palette));
            for row in &extra.status {
                body.push(row.line(palette));
            }
            body.push(Line::default());
            body.push(checkpoint_subsection_heading("Full unified diff", palette));
            for (text, kind) in &extra.diff {
                let line = diff_line(text, *kind, palette);
                let header = body.text.push_block([line], Some(0));
                if let ConflictDiffKind::File(Some(index)) = kind {
                    let rows = file_rows[*index].clone();
                    let destination = header.start;
                    links.push(ConflictLink {
                        rows: header,
                        destination: rows.start,
                    });
                    links.push(ConflictLink { rows, destination });
                }
            }
        }
        (body.finish(), links)
    }
}

fn diff_line(text: &str, kind: ConflictDiffKind, palette: ThemePalette) -> Line<'static> {
    use ConflictDiffKind::*;
    let mut style = match kind {
        File(_) => Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
        Header => Style::default().fg(palette.accent),
        Hunk => Style::default()
            .fg(palette.warning)
            .add_modifier(Modifier::BOLD),
        _ => palette.text_style(),
    };
    if matches!(kind, File(Some(_))) {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    let mut line = Line::from(Span::styled(text.to_owned(), style));
    line.style.bg = match kind {
        Added => diff_row_background(DiffRowKind::Added, DiffSide::Right, palette),
        Deleted => diff_row_background(DiffRowKind::Deleted, DiffSide::Left, palette),
        _ => None,
    };
    line
}

fn git_conflict_status_styles(
    index: char,
    worktree: char,
    palette: ThemePalette,
) -> (Style, Style) {
    if matches!(
        (index, worktree),
        ('U', 'U') | ('A', 'A') | ('D', 'D') | ('A', 'U') | ('U', 'A') | ('D', 'U') | ('U', 'D')
    ) {
        let conflict = Style::default()
            .fg(palette.error)
            .add_modifier(Modifier::BOLD);
        return (conflict, conflict);
    }
    if (index, worktree) == ('?', '?') {
        let untracked = Style::default().fg(palette.accent);
        return (untracked, untracked);
    }
    if (index, worktree) == ('!', '!') {
        let ignored = palette.muted_style();
        return (ignored, ignored);
    }
    let index_style = match index {
        'A' | 'M' => Style::default().fg(palette.success),
        'D' => Style::default().fg(palette.error),
        'R' | 'C' => Style::default().fg(palette.renamed),
        _ => palette.text_style(),
    };
    let worktree_style = match worktree {
        'A' => Style::default().fg(palette.success),
        'M' => Style::default().fg(palette.warning),
        'D' => Style::default().fg(palette.error),
        'R' | 'C' => Style::default().fg(palette.renamed),
        _ => palette.text_style(),
    };
    (index_style, worktree_style)
}
