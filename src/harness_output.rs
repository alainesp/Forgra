use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};

pub(crate) const HARNESS_OUTPUT_TAIL_CAP: usize = 1024 * 1024;
const HARNESS_ERROR_TAIL_CHARS: usize = 4096;

pub(crate) struct BoundedTextTail {
    text: String,
    cap: usize,
    log_writer: Option<(Utf8PathBuf, BufferedLogWriter)>,
}

impl std::fmt::Debug for BoundedTextTail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundedTextTail")
            .field("text", &self.text)
            .field("cap", &self.cap)
            .finish()
    }
}

impl Clone for BoundedTextTail {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            cap: self.cap,
            log_writer: None,
        }
    }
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
            log_writer: None,
        }
    }

    pub(crate) fn append_log(&mut self, path: &Utf8Path, bytes: &[u8]) -> Result<()> {
        BufferedLogWriter::append_to_slot(&mut self.log_writer, path, bytes)
    }

    #[cfg(test)]
    pub(crate) fn flush_log(&mut self) -> Result<()> {
        if let Some((_, writer)) = &mut self.log_writer {
            writer.flush()?;
        }
        Ok(())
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

const BUFFERED_LOG_CAPACITY: usize = 16 * 1024;
const BUFFERED_LOG_FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(150);

pub(crate) struct BufferedLogWriter {
    writer: std::io::BufWriter<std::fs::File>,
    pending_bytes: usize,
    last_flush: std::time::Instant,
}

impl BufferedLogWriter {
    pub(crate) fn open(path: impl Into<Utf8PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        Ok(Self {
            writer: std::io::BufWriter::with_capacity(BUFFERED_LOG_CAPACITY, file),
            pending_bytes: 0,
            last_flush: std::time::Instant::now(),
        })
    }

    pub(crate) fn append_to_slot(
        slot: &mut Option<(Utf8PathBuf, Self)>,
        path: &Utf8Path,
        bytes: &[u8],
    ) -> Result<()> {
        let needs_open = slot
            .as_ref()
            .is_none_or(|(current_path, _)| current_path != path);
        if needs_open {
            if let Some((_, mut previous)) = slot.take() {
                previous.flush()?;
            }
            *slot = Some((path.to_owned(), Self::open(path.to_owned())?));
        }
        slot.as_mut()
            .expect("buffered log writer slot initialized")
            .1
            .write_all(bytes)
    }

    pub(crate) fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.writer.write_all(bytes)?;
        self.pending_bytes = self.pending_bytes.saturating_add(bytes.len());
        if bytes.contains(&b'\n')
            || self.pending_bytes >= BUFFERED_LOG_CAPACITY
            || self.last_flush.elapsed() >= BUFFERED_LOG_FLUSH_INTERVAL
        {
            self.flush()?;
        }
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> Result<()> {
        if self.pending_bytes == 0 {
            return Ok(());
        }
        self.writer.flush()?;
        self.pending_bytes = 0;
        self.last_flush = std::time::Instant::now();
        Ok(())
    }
}

impl Drop for BufferedLogWriter {
    fn drop(&mut self) {
        let _ = self.writer.flush();
    }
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

    #[test]
    fn buffered_log_writer_flushes_and_closes_handle_on_drop() {
        let dir = crate::test_support::TestTempDir::new().unwrap();
        let path = Utf8PathBuf::from_path_buf(dir.path().join("logs").join("stdout.log")).unwrap();
        {
            let mut tail = BoundedTextTail::new(64);
            tail.append_log(&path, b"first line\n").unwrap();
            tail.append_log(&path, b"partial chunk").unwrap();
            tail.flush_log().unwrap();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "first line\npartial chunk"
            );
        }
        // Dropping the tail closes the handle so immediate deletion succeeds even on Windows.
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists());
    }
}
