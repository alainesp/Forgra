use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_FRAME: usize = 1024 * 1024;

pub(super) struct Connection<R, W> {
    reader: R,
    writer: W,
    next_id: u64,
    steering: std::collections::BTreeMap<u64, uuid::Uuid>,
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
            steering: Default::default(),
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
        let bytes = serde_json::to_vec(&message)?;
        ensure!(bytes.len() < MAX_FRAME, "MSP request too large");
        self.write_frame(bytes).await
    }

    async fn write_frame(&mut self, mut bytes: Vec<u8>) -> Result<()> {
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
    // Steers may complete out of order, including during a dialog RPC.
    // Only outstanding correction IDs can enter the event stream as replies.
    pub(super) async fn begin_steer(
        &mut self,
        session: &str,
        turn: &str,
        command: uuid::Uuid,
        text: &str,
    ) -> Result<bool> {
        let id = self.next_id;
        let bytes = serde_json::to_vec(&json!({
            "jsonrpc":"2.0", "method":"turn/steer", "id":id,
            "params":{"commandId":command, "sessionId":session, "expectedTurnId":turn,
                "input":[{"type":"text","text":text}]}
        }))?;
        if bytes.len() >= MAX_FRAME {
            return Ok(false);
        }
        self.next_id += 1;
        self.write_frame(bytes).await?;
        self.steering.insert(id, command);
        Ok(true)
    }

    fn steering_reply(&self, msg: &Value) -> bool {
        msg.get("method").is_none()
            && msg["id"]
                .as_u64()
                .is_some_and(|id| self.steering.contains_key(&id))
    }

    pub(super) fn take_steer(
        &mut self,
        msg: &Value,
        turn: &str,
    ) -> Option<(uuid::Uuid, crate::acp::Delivery)> {
        use crate::acp::Delivery;
        if !self.steering_reply(msg) {
            return None;
        }
        let command = self.steering.remove(&msg["id"].as_u64()?)?;
        let ack = &msg["result"];
        let status = if msg["error"].is_object() {
            Delivery::rejection(&msg["error"])
        } else if ack["commandId"] != json!(command)
            || (!ack["turnId"].is_null() && ack["turnId"] != turn)
        {
            Delivery::Unconfirmed
        } else {
            match ack["status"].as_str() {
                Some("accepted") if ack["turnId"] == turn && ack["startedNewTurn"] != true => {
                    Delivery::Accepted
                }
                Some("rejected" | "declined") => Delivery::NotSent,
                _ => Delivery::Unconfirmed,
            }
        };
        Some((command, status))
    }

    pub(super) async fn event(&mut self) -> Result<Value> {
        if let Some(v) = self.events.pop_front() {
            return Ok(v);
        }
        let v = self.read().await?;
        ensure!(
            v["method"].is_string() || self.steering_reply(&v),
            "unexpected MSP reply"
        );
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
            if msg.get("method").is_some() || self.steering_reply(&msg) {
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
    async fn workflow_steering_muse_routes_interleaved_replies_and_rejects_oversize() {
        use crate::acp::Delivery;
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let third = uuid::Uuid::new_v4();
        let frames = [
            json!({"jsonrpc":"2.0","id":2,"result":{"commandId":second,"status":"rejected"}}),
            json!({"jsonrpc":"2.0","id":1,"result":{"commandId":first,"status":"accepted","turnId":"t"}}),
            json!({"jsonrpc":"2.0","id":4,"result":{"ok":true}}),
            json!({"jsonrpc":"2.0","id":3,"result":{"commandId":third,"status":"accepted","turnId":"other"}}),
        ].map(|f| format!("{f}\n")).concat();
        let mut rpc = Connection::new(BufReader::new(frames.as_bytes()), tokio::io::sink());
        rpc.execution = true;
        assert!(
            !rpc.begin_steer("s", "t", first, &"x".repeat(MAX_FRAME))
                .await
                .unwrap()
        );
        for command in [first, second, third] {
            assert!(rpc.begin_steer("s", "t", command, "text").await.unwrap());
        }
        assert_eq!(
            rpc.call_without_params("usage/read").await.unwrap()["ok"],
            true
        );
        for (id, state) in [
            (second, Delivery::NotSent),
            (first, Delivery::Accepted),
            (third, Delivery::Unconfirmed),
        ] {
            let event = rpc.event().await.unwrap();
            assert_eq!(rpc.take_steer(&event, "t"), Some((id, state)));
            assert!(rpc.take_steer(&event, "t").is_none());
        }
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
