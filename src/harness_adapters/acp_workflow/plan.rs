//! The shared Markdown Plan contract uses this completion protocol.
use super::{HarnessQuestionKind, HarnessUserQuestion};
use crate::workflows::types::UserQuestionOption;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) const INSTRUCTIONS: &str = "Interview the user one question at a time. Prefer native ACP elicitation requests for questions. Wait for each answer before proceeding. Reserve <forgra_plan> and </forgra_plan> for the completed plan. Once all decisions are resolved, return only the complete updated Markdown plan enclosed in these markers.";

pub(crate) enum Reply<'a> {
    Plan(&'a str),
    Question(HarnessUserQuestion),
    Ambiguous,
}

pub(crate) fn classify(text: &str) -> Reply<'_> {
    let text = text.trim();
    let body = text
        .strip_prefix("<forgra_plan>")
        .and_then(|s| s.strip_suffix("</forgra_plan>"))
        .map(|plan| plan.trim_matches(['\r', '\n']));
    // A host without an image store cannot supply retained Markdown. Keep
    // payloads out of the interview fields while returning Plans verbatim.
    let blocks = prose(&crate::log_redaction::scrub_images(body.unwrap_or(text)));
    if let Some((decision, mut options)) = decision(&blocks, body.is_some()) {
        let other_index = options.len();
        options.push(UserQuestionOption {
            label: if other_index == 0 {
                "Enter answer"
            } else {
                "Other"
            }
            .into(),
            description: "Write your own answer".into(),
            recommended: false,
        });
        let text = crate::log_redaction::scrub_images(text);
        let question = if text.starts_with(decision) {
            text.into_owned()
        } else {
            format!("{decision}\n\n{text}")
        };
        return Reply::Question(HarnessUserQuestion {
            explain: Some({
                let mut identity = crate::user_questions::ExplainIdentity::new(false);
                identity.decision = Some(decision.to_owned());
                identity
            }),
            question,
            kind: HarnessQuestionKind::AcpQuestion {
                other_index: Some(other_index),
                multi: false,
            },
            options,
            restored_indices: Vec::new(),
        });
    }
    match body {
        Some(plan)
            if !plan.trim().is_empty()
                && !blocks.iter().any(|block| {
                    block.text.contains("<forgra_plan>") || block.text.contains("</forgra_plan>")
                }) =>
        {
            Reply::Plan(plan)
        }
        _ => Reply::Ambiguous,
    }
}

struct Block {
    text: String,
    heading: bool,
}

// Join wrapped prose, keeping interview labels and lettered choices separate.
fn push_prose(blocks: &mut Vec<Block>, text: &str, heading: bool) {
    let mut parts = text.lines().map(str::trim).filter(|s| !s.is_empty());
    let Some(first) = parts.next() else { return };
    let mut line = first.to_owned();
    for part in parts {
        if line.ends_with('?')
            || HEADING.is_match(&line)
            || HEADING.is_match(part)
            || CHOICE.is_match(part)
            || RECOMMENDATION.is_match(part)
        {
            blocks.push(Block {
                text: line,
                heading,
            });
            line = part.to_owned();
        } else {
            line.push(' ');
            line.push_str(part);
        }
    }
    blocks.push(Block {
        text: line,
        heading,
    });
}

fn prose(markdown: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut line = String::new();
    let mut ignored = 0;
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        match event {
            Event::Start(Tag::BlockQuote(_) | Tag::CodeBlock(_)) => ignored += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::CodeBlock) => ignored -= 1,
            _ if ignored > 0 => {}
            Event::Start(Tag::Item) => {
                if let Some(marker) = markdown[range].split_whitespace().next() {
                    line.push_str(marker);
                    line.push(' ');
                }
            }
            Event::Text(text) => line.push_str(&text),
            Event::Code(code) => {
                line.push('`');
                line.push_str(&code);
                line.push('`');
            }
            Event::SoftBreak => line.push('\n'),
            Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => {
                push_prose(
                    &mut blocks,
                    &line,
                    matches!(event, Event::End(TagEnd::Heading(_))),
                );
                line.clear();
            }
            _ => {}
        }
    }
    blocks
}

// Mask inline examples only for detection. The decision, context and saved
// plan retain their original words, including quoted values and code.
static EXAMPLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""[^"]*"|“[^”]*”|‘[^’]*’|\B'[^']*'\B|`[^`]*`"#).unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^
        (?:question\s*(?:\#?\d+(?:\s*(?:of|/)\s*\d+)?|for\s+you)\b
          |(?:open|clarifying|unresolved|pending)\s+questions?\b
          |question:
          |(?:decisions?|user\s+input|clarification)\s+(?:needed|required)\b)
    ",
    )
    .unwrap()
});
static REQUEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)
        (?:^|[.!:,]\s+)(?:
            please\s+(?:choose|select|pick|confirm|decide|specify|provide)\b
          |(?:choose|select|pick|decide)\s+(?:one|between|an?\s+option|which|your)\b
          |(?:let\s+me\s+know|tell\s+me)\b
          |(?:i|we)\s+need\s+(?:you\s+to|your\s+(?:input|decision|approval|confirmation|preference))\b
          |(?:
               (?:would|do|could|can|will|are)\s+you\b
             |(?:should|shall|may|can)\s+(?:i|we)\b
             |should\b[^?]*\bor\b
             |(?:what|which|how|where|when|who|is|does)\b[^?]*\b(?:you|your|should|shall|do\s+we)\b
           )[^?]*\?(?:\s*$|\s+(?:i\s+recommend|my\s+recommendation)\b)
        )
    ").unwrap()
});
static ANSWER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:yes|no)(?:[.,!:]|$)|(?:answer|decision|resolved):\s*\S)").unwrap()
});
static CHOICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:[-*+]\s+)?(?:option\s+)?\(?(\d+|[a-z])[.):]\s+(.+)$").unwrap()
});
static RECOMMENDATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^
        (?:(?:my\s+|our\s+)?recommendation|(?:i|we)\s+recommend|recommended(?:\s+option)?)
        \s*[:\-–—]?\s*(?:option\s+)?(.+)$
    ",
    )
    .unwrap()
});

fn decision(blocks: &[Block], marked: bool) -> Option<(&str, Vec<UserQuestionOption>)> {
    let mut interview = false;
    for (index, block) in blocks.iter().enumerate() {
        let text = block.text.trim_start_matches(['-', '*', '+']).trim_start();
        let prose = EXAMPLE.replace_all(text, |quoted: &regex::Captures<'_>| {
            "_".repeat(quoted[0].len())
        });
        let label = HEADING.is_match(&prose);
        if block.heading || label {
            interview = label;
        }
        let following = &blocks[index + 1..];
        if following
            .first()
            .is_some_and(|next| !next.heading && ANSWER.is_match(&next.text))
        {
            continue;
        }
        // Two questions can share a paragraph. The last one introduces any
        // following choices. Masked examples retain byte offsets into the text.
        let start = if prose.ends_with('?') {
            prose.rfind("? ").map_or(0, |i| i + 2)
        } else {
            0
        };
        let text = text[start..].trim_start();
        let prose = prose[start..].trim_start();
        if REQUEST.is_match(prose) {
            return Some((text, choices(following)));
        }
        if !prose.ends_with('?') && !label {
            continue;
        }
        let lower = prose.to_ascii_lowercase();
        if lower.starts_with("why ")
            || lower.starts_with("how will ")
            || lower.starts_with("what if ")
        {
            continue;
        }
        let options = choices(following);
        let standalone = (!marked && blocks.len() == 1)
            || (lower.starts_with("which ") && following.first().is_none_or(|next| next.heading));
        if !options.is_empty() || (prose.ends_with('?') && (interview || standalone)) {
            return Some((text, options));
        }
    }
    None
}

fn choices(blocks: &[Block]) -> Vec<UserQuestionOption> {
    let mut options = Vec::new();
    let mut recommendation = None;
    let mut first = None;
    for block in blocks {
        let line = &block.text;
        if options.is_empty()
            && matches!(
                line.trim_end_matches(':').to_ascii_lowercase().as_str(),
                "choices" | "options"
            )
        {
            continue;
        }
        if let Some(captures) = RECOMMENDATION.captures(line) {
            recommendation = captures.get(1).map(|m| m.as_str().to_ascii_lowercase());
            break;
        }
        if block.heading {
            break;
        }
        let Some(captures) = CHOICE.captures(line) else {
            break;
        };
        let marker = captures[1].to_ascii_lowercase();
        let base = first.get_or_insert(marker.as_bytes()[0]);
        if !matches!(*base, b'1' | b'a')
            || marker.len() != 1
            || marker.as_bytes()[0] != *base + options.len() as u8
        {
            return vec![];
        }
        let choice = captures[2].trim();
        let (label, description) = [" — ", " – ", " - ", ": "]
            .iter()
            .find_map(|separator| choice.split_once(separator))
            .unwrap_or((choice, ""));
        let recommended = choice.to_ascii_lowercase().contains("(recommended)");
        let label = crate::user_questions::sanitized_user_question_option_label(label);
        if label.is_empty() || label.eq_ignore_ascii_case("other") {
            return vec![];
        }
        options.push(UserQuestionOption {
            label,
            description: description.to_owned(),
            recommended,
        });
    }
    if !(2..=8).contains(&options.len()) {
        return vec![];
    }
    if let Some(recommendation) = recommendation {
        // Prefer the longest complete label, e.g. JSON Lines over JSON.
        let matches = |prefix: &str| {
            recommendation
                .strip_prefix(prefix)
                .is_some_and(|tail| !tail.starts_with(char::is_alphanumeric))
        };
        let by_label = options
            .iter()
            .enumerate()
            .filter(|(_, option)| matches(&option.label.to_ascii_lowercase()))
            .max_by_key(|(_, option)| option.label.len())
            .map(|(index, _)| index);
        let base = first.expect("at least two choices");
        if let Some(index) = by_label.or_else(|| {
            (0..options.len()).find(|&i| matches(&char::from(base + i as u8).to_string()))
        }) {
            options[index].recommended = true;
        }
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_history_plan_question_without_capture_omits_payload() {
        let diagram = "![chart](data:image/png;base64,privatepayload)";
        let text = format!("Which layout should we use?\n\n{diagram}");
        let Reply::Question(question) = classify(&text) else {
            panic!("missing interview question");
        };
        assert!(question.question.contains("Which layout"));
        assert!(!question.question.contains("privatepayload"));
        let wrapped = format!("<forgra_plan>{diagram}</forgra_plan>");
        assert!(matches!(classify(&wrapped), Reply::Plan(body) if body == diagram));
    }

    #[test]
    fn acp_plan_requires_one_complete_nonempty_envelope() {
        for text in [
            "",
            "## Plan\nDo the work.",
            "<forgra_plan> \n </forgra_plan>",
            "<forgra_plan>Incomplete",
            "Stray</forgra_plan>",
            "Intro\n<forgra_plan>Body</forgra_plan>",
            "<forgra_plan>A</forgra_plan>\n<forgra_plan>B</forgra_plan>",
            "<forgra_plan><forgra_plan>Nested</forgra_plan></forgra_plan>",
        ] {
            assert!(matches!(classify(text), Reply::Ambiguous), "{text}");
        }
    }

    #[test]
    fn acp_plan_preserves_examples_code_and_rhetorical_questions() {
        let plan = "# Plan\n\n## Why change this?\n\n1. Reduce noise.\n2. Save space.\n\n\
            > ### Question 1 of 5\n> Which preset do you want?\n> 1. Red\n> 2. Blue\n\n\
            ```md\nPlease choose one.\n1. Red\n2. Blue\n```\n\n    Should I use red?\n\n\
            `Which file should I use?` is sample copy.\n\n\"Which file should I use?\"\n\n\
            Should we break existing exports? No. Keep the format.\n\nRead /preview?mode=short.";
        let wrapped = format!("\n<forgra_plan>\r\n{plan}\n</forgra_plan>  ");
        let Reply::Plan(saved) = classify(&wrapped) else {
            panic!("rejected complete plan")
        };
        assert_eq!(saved, plan);
    }

    #[test]
    fn acp_plan_ignores_resolved_decisions_and_quoted_requests() {
        for body in [
            "## Should we keep the existing API?\n\nYes. Preserve the existing interface.",
            "Should we remove it?\n\n**No.** Keep it for compatibility.",
            "## Open questions\n\nNone.",
            r#"Display "Welcome. Please choose one of the supported formats.""#,
            "Show “Welcome. Please choose a preset.” on startup.",
            "Display 'Welcome. Please select a preset.' on startup.",
            "Render `Welcome. Please choose one.` on startup.",
        ] {
            let reply = format!("<forgra_plan>\n{body}\n</forgra_plan>");
            assert!(matches!(classify(&reply), Reply::Plan(_)), "{body}");
        }
    }

    #[test]
    fn acp_plan_finds_unresolved_decisions_across_markdown_blocks() {
        for (body, decision) in [
            (
                "## Open questions\n\nShould the default be light or dark?",
                "Should the default be light or dark?",
            ),
            (
                "Which format would you prefer, JSON\nor YAML?",
                "Which format would you prefer, JSON or YAML?",
            ),
            (
                "Which format do you prefer?\n\n## Implementation steps\n\n1. Add a serializer\n2. Add tests",
                "Which format do you prefer?",
            ),
            (
                "## Should we change the API?\n\nNo. Keep it.\n\n## Open questions\n\nDefault color?",
                "Default color?",
            ),
        ] {
            let wrapped = format!("<forgra_plan>\n# Draft\n\n{body}\n</forgra_plan>");
            for reply in [body, &wrapped] {
                let Reply::Question(q) = classify(reply) else {
                    panic!("missed decision in {reply}")
                };
                assert!(q.question.starts_with(decision), "{}", q.question);
                assert_eq!(
                    q.kind,
                    HarnessQuestionKind::AcpQuestion {
                        other_index: Some(0),
                        multi: false
                    }
                );
            }
        }
    }

    #[test]
    fn acp_plan_skips_rhetorical_questions_and_matches_one_recommendation() {
        for separator in [" ", "\n", "\n\n"] {
            let reply = format!(
                "<forgra_plan>\nWhy change the default?{separator}Which format?\n\n1. JSON\n2. JSON Lines\n\nRecommendation: JSON Lines\n</forgra_plan>"
            );
            let Reply::Question(q) = classify(&reply) else {
                panic!("missed interview in {reply}")
            };
            assert!(q.question.starts_with("Which format?"));
            assert_eq!(q.options.len(), 3);
            assert!(!q.options[0].recommended);
            assert!(q.options[1].recommended);
        }
    }

    #[test]
    fn acp_plan_pending_decisions_take_precedence_over_markers() {
        for text in [
            "Which scope?",
            "Should we enable caching? I recommend yes.",
            "**Should I update the examples too?**",
            "Before I proceed, please confirm the desired scope.",
            "## Decision needed\n\n- Do you prefer red or blue?",
            "## Question 2 of 5\n\nDefault color?\n\n1. Red\n3. Blue",
            "- Please choose a filename.",
        ] {
            let wrapped = format!("<forgra_plan>\n# Draft\n\n{text}\n</forgra_plan>");
            for reply in [text, wrapped.as_str()] {
                let Reply::Question(q) = classify(reply) else {
                    panic!("missed decision in {reply}")
                };
                assert_eq!(
                    q.kind,
                    HarnessQuestionKind::AcpQuestion {
                        other_index: Some(0),
                        multi: false
                    }
                );
                assert!(q.question.contains(text));
            }
        }
    }

    #[test]
    fn acp_plan_extracts_markdown_choices_and_recommendations() {
        let Reply::Question(q) = classify(
            "**Question 1 of 5**\n\nChoose one:\n\nA) **Red** - Warm\nB) Blue (Recommended)\nC) Green",
        ) else {
            panic!()
        };
        assert_eq!(q.options.len(), 4);
        assert_eq!(q.options[0].label, "Red");
        assert_eq!(q.options[0].description, "Warm");
        assert!(q.options[1].recommended);
        assert_eq!(q.options[1].label, "Blue");
    }
}
