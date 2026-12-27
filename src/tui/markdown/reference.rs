use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

pub(super) struct LinkCapture {
    pub(super) destination: String,
    label: String,
}

impl LinkCapture {
    pub(super) fn observe<'a>(
        active: &mut Option<Self>,
        event: &Event<'_>,
        markup: &'a str,
        definition: impl FnOnce(&str) -> Option<&'a str>,
    ) -> Option<String> {
        match event {
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                id,
                ..
            }) => {
                *active = Some(Self {
                    destination: windows_destination(markup, *link_type, dest_url, || {
                        definition(id)
                    })
                    .unwrap_or(dest_url)
                    .to_owned(),
                    label: String::new(),
                });
            }
            // Leave linked images alone as well as links in image alt text.
            Event::Start(Tag::Image { .. }) => *active = None,
            Event::End(TagEnd::Link) => {
                let link = active.take()?;
                return suffix(link.label.trim(), &link.destination);
            }
            Event::Text(text) | Event::Code(text) | Event::InlineMath(text) => {
                active.as_mut()?.label.push_str(text);
            }
            Event::SoftBreak | Event::HardBreak => active.as_mut()?.label.push(' '),
            _ => {}
        }
        None
    }
}

// Markdown consumes backslashes before punctuation. Match the parsed destination
// against its source so titles and closing delimiters stay outside the path.
pub(in crate::tui) fn windows_destination<'a>(
    markup: &'a str,
    link_type: LinkType,
    parsed: &str,
    definition: impl FnOnce() -> Option<&'a str>,
) -> Option<&'a str> {
    let (_, tail) = match link_type {
        LinkType::Inline => markup.rsplit_once("](")?,
        LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut => {
            definition()?.split_once("]:")?
        }
        _ => return None,
    };
    let raw = tail.trim_start().trim_start_matches('<');
    if !raw.contains('\\') || parsed.contains('/') {
        return None;
    }
    let mut rest = raw;
    for ch in parsed.chars() {
        if ch.is_ascii_punctuation() && (ch != '\\' || rest.starts_with("\\\\")) {
            rest = rest.strip_prefix('\\').unwrap_or(rest);
        }
        rest = rest.strip_prefix(ch)?;
    }
    Some(&raw[..raw.len() - rest.len()])
}

fn suffix(label: &str, destination: &str) -> Option<String> {
    let mut path = destination;
    if let Some((scheme, rest)) = destination.split_once(':')
        && !scheme.contains(['/', '\\'])
    {
        match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => {
                if !rest.starts_with("//") {
                    return None;
                }
                let url = Url::parse(destination).ok()?;
                return annotation(label, url.host_str()?, None);
            }
            "file" => path = rest,
            _ if scheme.len() == 1 && rest.starts_with(['/', '\\']) => {}
            // A bare filename with a line suffix can look like a URI scheme.
            "tel" | "sms" | "mailto" | "urn" | "data" | "javascript" => return None,
            _ if split_location(destination).0 == scheme => {}
            _ => return None,
        }
    }
    let (path, fragment) = path.split_once('#').unwrap_or((path, ""));
    let path = path.split('?').next()?;
    let file = path.rsplit(['/', '\\']).next()?;
    let decoded = percent_decode_str(file).decode_utf8().ok()?;
    let fragment = percent_decode_str(fragment).decode_utf8().ok()?;
    let (file, line, _) = location(&decoded, &fragment).ok()?;
    if matches!(file, "" | "." | "..")
        || file.contains(char::is_control)
        || file.contains(['/', '\\', ':'])
    {
        return None;
    }
    annotation(label, file, line)
}

fn source_match(fragment: &str) -> Option<regex::Captures<'_>> {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[Ll]([0-9]+)(?:[Cc:][0-9]+)?(?:-[Ll]?([0-9]+)(?:[Cc:][0-9]+)?)?$").unwrap()
    });
    SOURCE.captures(fragment)
}

pub(super) fn location<'a>(
    path: &'a str,
    fragment: &'a str,
) -> anyhow::Result<(&'a str, Option<&'a str>, Option<usize>)> {
    let (base, line) = split_location(path);
    let positive = |n: &str| -> anyhow::Result<usize> {
        let value = n.parse::<usize>()?;
        anyhow::ensure!(value > 0, "Invalid source location");
        Ok(value)
    };
    if let Some(n) = line {
        positive(n)?;
        positive(path.rsplit(':').next().unwrap())?;
    }
    if let Some(m) = source_match(fragment) {
        anyhow::ensure!(line.is_none(), "Conflicting source locations");
        for number in fragment
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
        {
            positive(number)?;
        }
        let start = m.get(1).unwrap().as_str();
        let end = m.get(2).map(|n| positive(n.as_str())).transpose()?;
        let first = positive(start)?;
        anyhow::ensure!(end.is_none_or(|n| n >= first), "Invalid source range");
        return Ok((base, Some(start), end));
    }
    anyhow::ensure!(
        !(fragment.starts_with(['L', 'l'])
            && fragment.as_bytes().get(1).is_some_and(u8::is_ascii_digit)),
        "Invalid source reference"
    );
    anyhow::ensure!(
        line.is_none() || fragment.is_empty(),
        "Conflicting source locations"
    );
    Ok((base, line, None))
}

fn number(value: &str) -> Option<&str> {
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())).then_some(value)
}

fn split_location(file: &str) -> (&str, Option<&str>) {
    let Some((base, last)) = file.rsplit_once(':') else {
        return (file, None);
    };
    let Some(line) = number(last) else {
        return (file, None);
    };
    if let Some((name, first)) = base.rsplit_once(':')
        && let Some(first) = number(first)
    {
        return (name, Some(first));
    }
    (base, Some(line))
}

fn annotation(label: &str, name: &str, line: Option<&str>) -> Option<String> {
    let label = label.to_ascii_lowercase();
    let name_lower = name.to_ascii_lowercase();
    let has_name = label.match_indices(&name_lower).any(|(start, _)| {
        let boundary = |c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.');
        label[..start].chars().next_back().is_none_or(boundary)
            && label[start + name.len()..]
                .chars()
                .next()
                .is_none_or(boundary)
    });
    static LOCATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:[:#]l?|\bl(?:ine\s+)?)([0-9]+)(?:c[0-9]+)?\b").unwrap());
    let line = line.filter(|line| {
        !LOCATION
            .captures_iter(&label.replace(&name_lower, " "))
            .any(|m| &m[1] == *line)
    });
    match (has_name, line) {
        (true, None) => None,
        (true, Some(line)) => Some(format!(":{line}")),
        (false, None) => Some(format!(" ({name})")),
        (false, Some(line)) => Some(format!(" ({name}:{line})")),
    }
}
