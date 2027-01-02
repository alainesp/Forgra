use super::model::{SemanticAnsiLine, SemanticColor, SemanticSpan, SemanticStyle};

pub(super) fn ansi_sgr_lines(source: &str, base_style: SemanticStyle) -> Vec<SemanticAnsiLine> {
    let mut lines = Vec::new();
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let mut style = base_style;
    let mut chars = source.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\n' => {
                flush_ansi_span(&mut spans, &mut buffer, style);
                lines.push(SemanticAnsiLine::from_spans(std::mem::take(&mut spans)));
            }
            '\x1b' => {
                flush_ansi_span(&mut spans, &mut buffer, style);
                consume_ansi_escape(&mut chars, &mut style, base_style);
            }
            _ => buffer.push(ch),
        }
    }

    flush_ansi_span(&mut spans, &mut buffer, style);
    if !spans.is_empty() || lines.is_empty() || !source.ends_with('\n') {
        lines.push(SemanticAnsiLine::from_spans(spans));
    }
    lines
}

fn flush_ansi_span(spans: &mut Vec<SemanticSpan>, buffer: &mut String, style: SemanticStyle) {
    if buffer.is_empty() {
        return;
    }
    spans.push(SemanticSpan::styled(std::mem::take(buffer), style));
}

fn consume_ansi_escape<I>(
    chars: &mut std::iter::Peekable<I>,
    style: &mut SemanticStyle,
    base_style: SemanticStyle,
) where
    I: Iterator<Item = char>,
{
    match chars.next() {
        Some('[') => consume_csi_escape(chars, style, base_style),
        Some(']') => consume_osc_escape(chars),
        Some(_) | None => {}
    }
}

fn consume_csi_escape<I>(
    chars: &mut std::iter::Peekable<I>,
    style: &mut SemanticStyle,
    base_style: SemanticStyle,
) where
    I: Iterator<Item = char>,
{
    let mut parameters = String::new();
    for ch in chars.by_ref() {
        if ('@'..='~').contains(&ch) {
            if ch == 'm' {
                apply_sgr_parameters(&parameters, style, base_style);
            }
            return;
        }
        parameters.push(ch);
    }
}

fn consume_osc_escape<I>(chars: &mut std::iter::Peekable<I>)
where
    I: Iterator<Item = char>,
{
    while let Some(ch) = chars.next() {
        if ch == '\u{7}' {
            return;
        }
        if ch == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            return;
        }
    }
}

fn apply_sgr_parameters(parameters: &str, style: &mut SemanticStyle, base_style: SemanticStyle) {
    let values = if parameters.is_empty() {
        vec![Some(0)]
    } else {
        parameters
            .split(';')
            .map(|value| {
                if value.is_empty() {
                    Some(0)
                } else {
                    value.parse::<u16>().ok()
                }
            })
            .collect::<Vec<_>>()
    };

    let mut index = 0;
    while index < values.len() {
        match values[index] {
            Some(0) => {
                *style = base_style;
                index += 1;
            }
            Some(code @ (38 | 48)) => {
                if let Some((red, green, blue)) = sgr_truecolor(&values, index) {
                    apply_sgr_truecolor(style, code, red, green, blue);
                    index += 5;
                } else {
                    index += 1;
                }
            }
            Some(39) => {
                style.fg = base_style.fg;
                index += 1;
            }
            Some(49) => {
                style.bg = base_style.bg;
                index += 1;
            }
            _ => index += 1,
        }
    }
}

fn apply_sgr_truecolor(style: &mut SemanticStyle, code: u16, red: u8, green: u8, blue: u8) {
    let color = SemanticColor::Rgb(red, green, blue);
    match code {
        38 => style.fg = Some(color),
        48 => style.bg = Some(color),
        _ => {}
    }
}

fn sgr_truecolor(values: &[Option<u16>], index: usize) -> Option<(u8, u8, u8)> {
    if values.get(index + 1).copied().flatten() != Some(2) {
        return None;
    }
    let red = u8::try_from(values.get(index + 2).copied().flatten()?).ok()?;
    let green = u8::try_from(values.get(index + 3).copied().flatten()?).ok()?;
    let blue = u8::try_from(values.get(index + 4).copied().flatten()?).ok()?;
    Some((red, green, blue))
}
