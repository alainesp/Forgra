use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

use anyhow::{Context, Result};
use camino::Utf8Path;

pub(crate) const HARNESS_OUTPUT_TAIL_CAP: usize = 1024 * 1024;
const HARNESS_ERROR_TAIL_CHARS: usize = 4096;

#[derive(Debug, Clone)]
pub(crate) struct BoundedByteTail {
    bytes: Vec<u8>,
    cap: usize,
}

impl Default for BoundedByteTail {
    fn default() -> Self {
        Self::new(HARNESS_OUTPUT_TAIL_CAP)
    }
}

impl BoundedByteTail {
    fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            cap,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        if self.cap == 0 {
            self.bytes.clear();
            return;
        }
        if chunk.len() >= self.cap {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&chunk[chunk.len().saturating_sub(self.cap)..]);
            return;
        }
        let overflow = self
            .bytes
            .len()
            .saturating_add(chunk.len())
            .saturating_sub(self.cap);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
        self.bytes.extend_from_slice(chunk);
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn to_string_lossy(&self) -> String {
        let text = String::from_utf8_lossy(&self.bytes);
        if text.len() <= self.cap {
            text.into_owned()
        } else {
            let mut tail = BoundedTextTail::new(self.cap);
            tail.push(&text);
            tail.into_string()
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BoundedTextTail {
    text: String,
    cap: usize,
}

impl Default for BoundedTextTail {
    fn default() -> Self {
        Self::new(HARNESS_OUTPUT_TAIL_CAP)
    }
}

impl BoundedTextTail {
    fn new(cap: usize) -> Self {
        Self {
            text: String::new(),
            cap,
        }
    }

    pub(crate) fn push(&mut self, text: &str) {
        if self.cap == 0 {
            self.text.clear();
            return;
        }
        self.text.push_str(text);
        if self.text.len() <= self.cap {
            return;
        }
        let mut start = self.text.len() - self.cap;
        while start < self.text.len() && !self.text.is_char_boundary(start) {
            start += 1;
        }
        self.text.drain(..start);
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    pub(crate) fn into_string(self) -> String {
        self.text
    }
}

pub(crate) async fn append_bytes_lossless(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await?;
    tokio::io::AsyncWriteExt::write_all(&mut file, bytes).await?;
    tokio::io::AsyncWriteExt::flush(&mut file).await?;
    Ok(())
}

pub(crate) fn append_bytes_lossless_blocking(path: &Utf8Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    Ok(())
}

pub(crate) fn read_utf8_lossy_tail(path: &Utf8Path, cap: usize) -> Result<String> {
    if !path.exists() || cap == 0 {
        return Ok(String::new());
    }
    let mut file = fs::File::open(path).with_context(|| format!("opening log tail {path}"))?;
    let len = file
        .metadata()
        .with_context(|| format!("reading log metadata {path}"))?
        .len();
    let start = len.saturating_sub(cap as u64);
    file.seek(SeekFrom::Start(start))
        .with_context(|| format!("seeking log tail {path}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("reading log tail {path}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn bounded_char_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.chars().rev().take(max_chars).collect::<Vec<_>>();
    chars.reverse();
    chars.into_iter().collect()
}

pub(crate) fn format_harness_error_tail(text: &str) -> String {
    let normalized = normalize_diagnostic_text(text);
    format_harness_error_tail_from_normalized(&normalized)
}

pub(crate) fn format_harness_error_tail_from_normalized(text: &str) -> String {
    let tail = bounded_char_tail(text, HARNESS_ERROR_TAIL_CHARS);
    if tail.trim().is_empty() {
        String::new()
    } else {
        format!("; output tail: {}", tail.trim())
    }
}

fn normalize_diagnostic_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' | '\n' => normalized.push('\n'),
            '\t' => normalized.push('\t'),
            ch if ch.is_control() => {}
            ch => normalized.push(ch),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_byte_tail_keeps_last_cap_bytes() {
        let mut tail = BoundedByteTail::new(5);
        tail.push(b"abc");
        tail.push(b"def");
        assert_eq!(tail.as_bytes(), b"bcdef");
        tail.push(b"123456789");
        assert_eq!(tail.as_bytes(), b"56789");
    }

    #[test]
    fn bounded_text_tail_preserves_char_boundary() {
        let mut tail = BoundedTextTail::new(5);
        tail.push("abc");
        tail.push("de");
        assert_eq!(tail.as_str(), "abcde");
        tail.push("éz");
        assert_eq!(tail.as_str(), "deéz");
        assert!(tail.as_str().len() <= 5);
    }

    #[test]
    fn diagnostic_tail_uses_4k_character_limit() {
        let text = format!("prefix-{}tail", "x".repeat(HARNESS_ERROR_TAIL_CHARS + 10));
        let tail = format_harness_error_tail(&text);
        assert!(tail.contains("tail"));
        assert!(!tail.contains("prefix"));
        assert!(tail.len() <= "; output tail: ".len() + HARNESS_ERROR_TAIL_CHARS + 4);
    }
}
