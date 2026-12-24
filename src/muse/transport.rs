use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_FRAME: usize = 1024 * 1024;

pub(super) struct Connection<R, W> {
    reader: R,
    writer: W,
    next_id: u64,
    frame: Vec<u8>,
    pub(super) events: std::collections::VecDeque<Value>,
    pub(super) execution: bool,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Connection<R, W> {
    pub(super) fn new(reader: R, writer: W) -> Self {
        Self {
            reader,
            writer,
            next_id: 1,
            frame: vec![],
            events: Default::default(),
            execution: false,
        }
    }

    pub(super) async fn finish(mut self) -> std::io::Result<u64> {
        drop(self.writer);
        tokio::io::copy(&mut self.reader, &mut tokio::io::sink()).await
    }

    pub(super) async fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        ensure!(bytes.len() < MAX_FRAME, "MSP request too large");
        bytes.push(b'\n');
        self.writer.write_all(&bytes).await?;
        self.writer.flush().await?;
        Ok(())
    }

    pub(super) async fn initialized(&mut self) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
            .await
    }

    async fn read(&mut self) -> Result<Value> {
        let remaining = MAX_FRAME - self.frame.len();
        let read = (&mut self.reader)
            .take(remaining as u64)
            .read_until(b'\n', &mut self.frame)
            .await;
        if read.is_err() && !self.frame.is_empty() {
            bail!("MSP frame truncated");
        }
        let read = read?;
        if read == 0 && self.frame.is_empty() {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        ensure!(
            self.frame.last() == Some(&b'\n'),
            "MSP frame truncated or too large"
        );
        let msg: Value =
            serde_json::from_slice(&self.frame).map_err(|_| anyhow::anyhow!("invalid MSP JSON"))?;
        self.frame.clear();
        ensure!(msg["jsonrpc"] == "2.0", "invalid MSP envelope");
        if let Some(method) = msg.get("method") {
            ensure!(
                method.is_string()
                    && msg["params"].is_object()
                    && msg.get("error").is_none()
                    && msg.get("result").is_none()
                    && (msg.get("id").is_none()
                        || (self.execution
                            && matches!(
                                method.as_str(),
                                Some("approval/request" | "userInput/request")
                            ))),
                "unexpected MSP request"
            );
        }
        Ok(msg)
    }
    pub(super) async fn event(&mut self) -> Result<Value> {
        if let Some(v) = self.events.pop_front() {
            return Ok(v);
        }
        let v = self.read().await?;
        ensure!(v["method"].is_string(), "unexpected MSP reply");
        Ok(v)
    }
    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.exchange(method, Some(params)),
        )
        .await
        .map_err(|_| anyhow::anyhow!("MSP {method} timed out"))?
    }
    pub(super) async fn call_without_params(&mut self, method: &str) -> Result<Value> {
        self.exchange(method, None).await
    }
    async fn exchange(&mut self, method: &str, params: Option<Value>) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = json!({"jsonrpc":"2.0","method":method,"id":id});
        if let Some(params) = params {
            request["params"] = params;
        }
        self.send(request).await?;
        for _ in 0..128 {
            let msg = self.read().await?;
            if msg.get("method").is_some() {
                if self.execution {
                    ensure!(self.events.len() < 128, "MSP event buffer full");
                    self.events.push_back(msg);
                }
                continue;
            }
            ensure!(msg["id"] == id, "uncorrelated MSP reply");
            ensure!(
                msg.get("error").is_none() && msg["result"].is_object(),
                "MSP {method} failed"
            );
            return Ok(msg["result"].clone());
        }
        bail!("too many MSP notifications during request")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn probe(bytes: &[u8]) -> Result<Value> {
        Connection::new(BufReader::with_capacity(3, bytes), tokio::io::sink())
            .call("initialize", json!({}))
            .await
    }

    #[tokio::test]
    async fn muse_usage_read_rejects_errors_and_stalls() {
        for frame in [
            "",
            r#"{"jsonrpc":"2.0","id":2,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"message":"secret"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":null}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"approval/request","params":{}}"#,
        ] {
            let input = format!("{frame}\n");
            let mut rpc = Connection::new(
                BufReader::with_capacity(2, input.as_bytes()),
                tokio::io::sink(),
            );
            let err = rpc.call_without_params("usage/read").await.unwrap_err();
            assert!(!err.to_string().contains("secret"));
        }
        let (input, _host) = tokio::io::duplex(256);
        let mut rpc = Connection::new(BufReader::new(input), tokio::io::sink());
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                rpc.call_without_params("usage/read")
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn muse_finish_propagates_failed_drain() {
        struct Failed;
        impl tokio::io::AsyncRead for Failed {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
            }
        }
        let error = Connection::new(BufReader::new(Failed), tokio::io::sink())
            .finish()
            .await
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }

    #[tokio::test]
    async fn muse_fragmented_frames_and_interleaved_notifications() {
        let frames = concat!(
            r#"{"jsonrpc":"2.0","method":"session/started","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#,
            "\n"
        );
        assert_eq!(probe(frames.as_bytes()).await.unwrap(), json!({"ok":true}));
    }

    #[tokio::test]
    async fn muse_rejects_invalid_or_uncorrelated_frames() {
        for frame in [
            r#"{"id":1,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"message":"secret"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"approval/request","params":{}}"#,
            "{",
        ] {
            let err = probe(format!("{frame}\n").as_bytes()).await.unwrap_err();
            assert!(!err.to_string().contains("secret"));
        }
        assert!(probe(b"").await.unwrap_err().is::<std::io::Error>());
        assert!(!probe(b"{").await.unwrap_err().is::<std::io::Error>());
        assert!(probe(&vec![b' '; MAX_FRAME + 1]).await.is_err());
    }
}
