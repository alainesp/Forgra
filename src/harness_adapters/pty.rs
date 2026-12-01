use anyhow::{Context, Result};

const HEADLESS_CURSOR_POSITION_QUERY: &[u8] = b"\x1b[6n";
const HEADLESS_CURSOR_POSITION_RESPONSE: &[u8] = b"\x1b[1;1R";

#[derive(Debug, Default)]
pub(crate) struct HeadlessTerminalQueryHandler {
    pending: Vec<u8>,
}

impl HeadlessTerminalQueryHandler {
    pub(crate) fn handle_chunk<W: std::io::Write>(
        &mut self,
        chunk: &[u8],
        writer: &mut W,
    ) -> Result<Vec<u8>> {
        self.pending.extend_from_slice(chunk);
        let mut visible = Vec::with_capacity(self.pending.len());
        let mut consumed = 0;

        while consumed < self.pending.len() {
            let remaining = &self.pending[consumed..];
            if remaining.starts_with(HEADLESS_CURSOR_POSITION_QUERY) {
                writer
                    .write_all(HEADLESS_CURSOR_POSITION_RESPONSE)
                    .with_context(|| "answering terminal cursor position query")?;
                writer
                    .flush()
                    .with_context(|| "flushing terminal cursor position response")?;
                consumed += HEADLESS_CURSOR_POSITION_QUERY.len();
            } else if HEADLESS_CURSOR_POSITION_QUERY.starts_with(remaining) {
                break;
            } else {
                visible.push(self.pending[consumed]);
                consumed += 1;
            }
        }

        if consumed > 0 {
            self.pending.drain(..consumed);
        }
        Ok(visible)
    }

    #[cfg(test)]
    pub(super) fn flush_pending(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}
