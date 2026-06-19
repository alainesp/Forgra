use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

const MARKDOWN_TITLE_OPTIONS: Options = Options::ENABLE_STRIKETHROUGH;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RenderedBlockKind {
    Paragraph,
    Heading,
    Item,
    CodeBlock,
}

pub(crate) fn first_title_candidate<'a>(
    candidates: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<&'a str> {
    candidates
        .into_iter()
        .flatten()
        .find(|candidate| !candidate.trim().is_empty())
}

pub(crate) fn first_compact_title<'a>(
    candidates: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<String> {
    first_title_candidate(candidates).and_then(compact_title)
}

pub(crate) fn compact_title(text: &str) -> Option<String> {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!compact.is_empty()).then_some(compact)
}

pub(crate) fn prompt_title_from_markdown(prompt: &str) -> Option<String> {
    let block = first_rendered_markdown_block(prompt)?;
    first_sentence_title(&block)
}

pub(crate) fn plan_title_from_markdown(markdown: &str) -> Option<String> {
    let mut heading = String::new();
    let mut in_heading = false;

    for event in Parser::new_ext(markdown, MARKDOWN_TITLE_OPTIONS) {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                heading.clear();
                in_heading = true;
            }
            Event::End(TagEnd::Heading(_)) if in_heading => {
                in_heading = false;
                if let Some(title) = compact_title(&heading) {
                    return Some(title);
                }
            }
            event if in_heading => push_rendered_event_text(&mut heading, &event),
            _ => {}
        }
    }

    markdown.lines().find_map(compact_rendered_markdown_text)
}

fn first_rendered_markdown_block(markdown: &str) -> Option<String> {
    let mut block = String::new();
    let mut block_kind = None;

    for event in Parser::new_ext(markdown, MARKDOWN_TITLE_OPTIONS) {
        match event {
            Event::Start(Tag::Paragraph) => {
                block.clear();
                block_kind = Some(RenderedBlockKind::Paragraph);
            }
            Event::Start(Tag::Heading { .. }) => {
                block.clear();
                block_kind = Some(RenderedBlockKind::Heading);
            }
            Event::Start(Tag::Item) => {
                block.clear();
                block_kind = Some(RenderedBlockKind::Item);
            }
            Event::Start(Tag::CodeBlock(_)) => {
                block.clear();
                block_kind = Some(RenderedBlockKind::CodeBlock);
            }
            Event::End(TagEnd::Paragraph) if block_kind == Some(RenderedBlockKind::Paragraph) => {
                block_kind = None;
                if let Some(title) = compact_title(&block) {
                    return Some(title);
                }
            }
            Event::End(TagEnd::Heading(_)) if block_kind == Some(RenderedBlockKind::Heading) => {
                block_kind = None;
                if let Some(title) = compact_title(&block) {
                    return Some(title);
                }
            }
            Event::End(TagEnd::Item) if block_kind == Some(RenderedBlockKind::Item) => {
                block_kind = None;
                if let Some(title) = compact_title(&block) {
                    return Some(title);
                }
            }
            Event::End(TagEnd::CodeBlock) if block_kind == Some(RenderedBlockKind::CodeBlock) => {
                block_kind = None;
                if let Some(title) = compact_title(&block) {
                    return Some(title);
                }
            }
            event if block_kind.is_some() => push_rendered_event_text(&mut block, &event),
            _ => {}
        }
    }

    block_kind.and_then(|_| compact_title(&block))
}

fn first_sentence_title(block: &str) -> Option<String> {
    let sentence = match sentence_boundary(block) {
        Some(index) => &block[..index],
        None => block,
    };
    compact_title(sentence.trim_end_matches(['.', '?', '!']))
}

fn sentence_boundary(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|(index, character)| {
            matches!(character, '.' | '?' | '!')
                && text[index + character.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(index, _)| index)
}

fn compact_rendered_markdown_text(markdown: &str) -> Option<String> {
    let mut text = String::new();
    for event in Parser::new_ext(markdown, MARKDOWN_TITLE_OPTIONS) {
        push_rendered_event_text(&mut text, &event);
    }
    compact_title(&text)
}

fn push_rendered_event_text(text: &mut String, event: &Event<'_>) {
    match event {
        Event::Text(value)
        | Event::Code(value)
        | Event::InlineMath(value)
        | Event::DisplayMath(value)
        | Event::FootnoteReference(value) => {
            text.push_str(value);
        }
        Event::SoftBreak | Event::HardBreak => {
            text.push(' ');
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_title_prefers_first_non_empty_rendered_heading() {
        assert_eq!(
            plan_title_from_markdown("\nintro\n# Main Plan\nbody").as_deref(),
            Some("Main Plan")
        );
        assert_eq!(
            plan_title_from_markdown("\nfirst useful line\n# Later").as_deref(),
            Some("Later")
        );
        assert_eq!(
            plan_title_from_markdown("#\n\n## Later").as_deref(),
            Some("Later")
        );
    }

    #[test]
    fn plan_title_flattens_heading_inline_markdown() {
        assert_eq!(
            plan_title_from_markdown(
                "# **Implementation** _Plan_ with `code`, [link](https://example.com), and ~~old~~"
            )
            .as_deref(),
            Some("Implementation Plan with code, link, and old")
        );
    }

    #[test]
    fn plan_title_flattens_first_non_empty_fallback_line() {
        assert_eq!(
            plan_title_from_markdown(
                "\n **Bold** _line_ with `code`, [link](https://example.com), and ~~old~~\nbody"
            )
            .as_deref(),
            Some("Bold line with code, link, and old")
        );
    }

    #[test]
    fn plan_title_ignores_empty_rendered_titles() {
        assert_eq!(plan_title_from_markdown("#\n\n  \n").as_deref(), None);
    }

    #[test]
    fn prompt_title_uses_first_plain_text_sentence() {
        assert_eq!(
            prompt_title_from_markdown("Fix dashboard cards. Then update docs.").as_deref(),
            Some("Fix dashboard cards")
        );
    }

    #[test]
    fn prompt_title_uses_first_rendered_heading_sentence() {
        assert_eq!(
            prompt_title_from_markdown("# Fix **dashboard** cards! Then update docs.").as_deref(),
            Some("Fix dashboard cards")
        );
    }

    #[test]
    fn prompt_title_uses_first_rendered_list_item_sentence() {
        assert_eq!(
            prompt_title_from_markdown("- Fix `queue` cards? Then update docs.\n- Later")
                .as_deref(),
            Some("Fix queue cards")
        );
    }

    #[test]
    fn prompt_title_flattens_inline_markdown() {
        assert_eq!(
            prompt_title_from_markdown(
                "Ship **task** _titles_ with `Markdown`, [links](https://example.com), and ~~old~~ syntax."
            )
            .as_deref(),
            Some("Ship task titles with Markdown, links, and old syntax")
        );
    }

    #[test]
    fn prompt_title_uses_whole_first_block_without_sentence_punctuation() {
        assert_eq!(
            prompt_title_from_markdown("\nFirst block without punctuation\n\nSecond block.")
                .as_deref(),
            Some("First block without punctuation")
        );
    }

    #[test]
    fn prompt_title_strips_sentence_punctuation() {
        assert_eq!(
            prompt_title_from_markdown("Ship it! Then continue.").as_deref(),
            Some("Ship it")
        );
        assert_eq!(
            prompt_title_from_markdown("Can ship? Then continue.").as_deref(),
            Some("Can ship")
        );
        assert_eq!(
            prompt_title_from_markdown("Wait?! Then continue.").as_deref(),
            Some("Wait")
        );
    }

    #[test]
    fn prompt_title_rejects_empty_prompts() {
        assert_eq!(prompt_title_from_markdown(" \n\t ").as_deref(), None);
        assert_eq!(prompt_title_from_markdown("#\n\n").as_deref(), None);
    }

    #[test]
    fn prompt_title_ignores_decimal_and_non_boundary_punctuation() {
        assert_eq!(
            prompt_title_from_markdown("Support version 1.2 and example.com links. Then continue.")
                .as_deref(),
            Some("Support version 1.2 and example.com links")
        );
    }

    #[test]
    fn prompt_title_uses_code_block_text() {
        assert_eq!(
            prompt_title_from_markdown("```\nrun tests. then ship\n```\n\nLater").as_deref(),
            Some("run tests")
        );
    }

    #[test]
    fn title_candidate_helpers_choose_first_raw_non_blank_candidate() {
        assert_eq!(
            first_title_candidate([
                None,
                Some(" \n\t "),
                Some("  raw\n title  "),
                Some("later title"),
            ]),
            Some("  raw\n title  ")
        );
        assert_eq!(
            first_compact_title([
                None,
                Some(" \n\t "),
                Some("  raw\n title  "),
                Some("later title"),
            ])
            .as_deref(),
            Some("raw title")
        );
        assert_eq!(first_title_candidate([None, Some(" \n\t ")]), None);
        assert_eq!(first_compact_title([None, Some(" \n\t ")]), None);
    }

    #[test]
    fn compact_title_collapses_whitespace_and_rejects_empty_text() {
        assert_eq!(
            compact_title("  Fix   the\n task\t title  ").as_deref(),
            Some("Fix the task title")
        );
        assert_eq!(compact_title(" \n\t "), None);
    }
}
