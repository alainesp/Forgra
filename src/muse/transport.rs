use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};

/// Correlate one `turn/steer` reply with its command and expected turn.
/// A mismatched acknowledgement is unconfirmed, never accepted.
pub(super) fn steer_delivery(msg: &Value, command: uuid::Uuid, turn: &str) -> crate::acp::Delivery {
    use crate::acp::Delivery;
    let ack = &msg["result"];
    if msg["error"].is_object() {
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
    }
}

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
            if self.execution {
                super::usage::observe_msp_frame(&msg);
            }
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
        if !self.steering_reply(msg) {
            return None;
        }
        let command = self.steering.remove(&msg["id"].as_u64()?)?;
        Some((command, steer_delivery(msg, command, turn)))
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
            self.exchange(method, Some(params), false),
        )
        .await
        .map_err(|_| anyhow::anyhow!("MSP {method} timed out"))?
    }
    pub(super) async fn call_raw(&mut self, method: &str, params: Value) -> Result<Value> {
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.exchange(method, Some(params), true),
        )
        .await
        .map_err(|_| anyhow::anyhow!("MSP {method} timed out"))?
    }
    async fn exchange(&mut self, method: &str, params: Option<Value>, raw: bool) -> Result<Value> {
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
            if raw {
                ensure!(
                    msg["result"].is_object() || msg["error"].is_object(),
                    "MSP {method} failed"
                );
                return Ok(msg);
            }
            ensure!(
                msg.get("error").is_none() && msg["result"].is_object(),
                "MSP {method} failed"
            );
            return Ok(msg["result"].clone());
        }
        bail!("too many MSP notifications during request")
    }
}

const EVENT_CAPACITY: usize = 4096;
const BUFFER_CAPACITY: usize = 4096;

type PendingMap = Arc<Mutex<HashMap<u64, (String, oneshot::Sender<Result<Value>>, bool)>>>;

/// Persistent-host connection: a reader task routes responses to the
/// waiting caller, notifications and provider requests to the event
/// stream, and steer replies to the event stream. A writer task
/// serializes every outbound frame. Unknown or uncorrelated frames
/// fail the host instead of being discarded.
pub(super) struct RoutedConnection {
    writer_tx: Option<mpsc::UnboundedSender<Vec<u8>>>,
    events_rx: mpsc::Receiver<Value>,
    pending: PendingMap,
    steering: Arc<Mutex<BTreeMap<u64, uuid::Uuid>>>,
    failure: Arc<Mutex<Option<String>>>,
    next_id: u64,
    buffer: VecDeque<Value>,
}

fn fail_host(failure: &Arc<Mutex<Option<String>>>, pending: &PendingMap, message: &str) {
    let mut slot = failure.lock().expect("host failure lock");
    if slot.is_none() {
        *slot = Some(message.to_owned());
    }
    drop(slot);
    let mut map = pending.lock().expect("pending lock");
    for (_, (_, tx, _)) in map.drain() {
        let _ = tx.send(Err(anyhow::anyhow!("{message}")));
    }
}

fn validate_routed_frame(msg: &Value) -> Result<()> {
    ensure!(msg["jsonrpc"] == "2.0", "invalid MSP envelope");
    if let Some(method) = msg.get("method") {
        ensure!(
            method.is_string()
                && msg["params"].is_object()
                && msg.get("error").is_none()
                && msg.get("result").is_none(),
            "unexpected MSP request"
        );
        if msg.get("id").is_some() {
            ensure!(
                matches!(
                    method.as_str(),
                    Some("approval/request" | "userInput/request")
                ),
                "unexpected MSP request"
            );
        } else {
            ensure!(
                method
                    .as_str()
                    .is_some_and(super::history::is_known_notification),
                "unexpected MSP event"
            );
        }
    } else {
        ensure!(
            msg["id"].as_u64().is_some() && (msg["result"].is_object() ^ msg["error"].is_object()),
            "unexpected MSP reply"
        );
    }
    Ok(())
}

fn route_event(
    events_tx: &mpsc::Sender<Value>,
    pending: &PendingMap,
    failure: &Arc<Mutex<Option<String>>>,
    msg: Value,
) -> bool {
    match events_tx.try_send(msg) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            fail_host(failure, pending, "MSP event buffer full");
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    }
}

async fn reader_loop<R: AsyncBufRead + Unpin>(
    mut reader: R,
    events_tx: mpsc::Sender<Value>,
    pending: PendingMap,
    steering: Arc<Mutex<BTreeMap<u64, uuid::Uuid>>>,
    failure: Arc<Mutex<Option<String>>>,
) {
    let mut frame = Vec::new();
    loop {
        frame.clear();
        let remaining = (MAX_FRAME - frame.len()).min(MAX_FRAME) as u64;
        let read = (&mut reader)
            .take(remaining)
            .read_until(b'\n', &mut frame)
            .await;
        let read = match read {
            Ok(read) => read,
            Err(_) => {
                fail_host(&failure, &pending, "Muse host disconnected");
                return;
            }
        };
        if read == 0 && frame.is_empty() {
            fail_host(&failure, &pending, "Muse host disconnected");
            return;
        }
        if frame.last() != Some(&b'\n') {
            fail_host(&failure, &pending, "MSP frame truncated");
            return;
        }
        let msg: Value = match serde_json::from_slice(&frame) {
            Ok(msg) => msg,
            Err(_) => {
                fail_host(&failure, &pending, "invalid MSP JSON");
                return;
            }
        };
        if validate_routed_frame(&msg).is_err() {
            fail_host(&failure, &pending, "unexpected MSP frame");
            return;
        }
        super::usage::observe_msp_frame(&msg);
        if msg.get("method").is_some() {
            if !route_event(&events_tx, &pending, &failure, msg) {
                return;
            }
            continue;
        }
        let Some(id) = msg["id"].as_u64() else {
            fail_host(&failure, &pending, "uncorrelated MSP reply");
            return;
        };
        let is_steer = steering.lock().expect("steering lock").contains_key(&id);
        if is_steer {
            if !route_event(&events_tx, &pending, &failure, msg) {
                return;
            }
            continue;
        }
        let waiter = pending.lock().expect("pending lock").remove(&id);
        let Some((method, tx, raw)) = waiter else {
            fail_host(&failure, &pending, "uncorrelated MSP reply");
            return;
        };
        let reply = if raw {
            Ok(msg)
        } else if msg.get("error").is_some() {
            Err(anyhow::anyhow!("MSP {method} failed"))
        } else if msg["result"].is_object() {
            Ok(msg["result"].clone())
        } else {
            fail_host(&failure, &pending, "unexpected MSP reply");
            return;
        };
        if !tx.is_closed() {
            let _ = tx.send(reply);
        }
    }
}

impl RoutedConnection {
    #[cfg(test)]
    fn from_parts<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::from_parts_with(reader, writer, None)
    }

    fn from_parts_with<R, W>(reader: R, writer: W, handle: Option<&tokio::runtime::Handle>) -> Self
    where
        R: AsyncBufRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let pending: PendingMap = Default::default();
        let steering: Arc<Mutex<BTreeMap<u64, uuid::Uuid>>> = Default::default();
        let failure: Arc<Mutex<Option<String>>> = Default::default();
        let (events_tx, events_rx) = mpsc::channel(EVENT_CAPACITY);
        let reader_task = reader_loop(
            reader,
            events_tx,
            pending.clone(),
            steering.clone(),
            failure.clone(),
        );
        if let Some(handle) = handle {
            handle.spawn(reader_task);
        } else {
            tokio::spawn(reader_task);
        }
        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let writer_pending = pending.clone();
        let writer_failure = failure.clone();
        let writer_task = async move {
            let mut writer = writer;
            while let Some(bytes) = writer_rx.recv().await {
                if writer.write_all(&bytes).await.is_err() || writer.flush().await.is_err() {
                    fail_host(&writer_failure, &writer_pending, "Muse host write failed");
                    break;
                }
            }
        };
        if let Some(handle) = handle {
            handle.spawn(writer_task);
        } else {
            tokio::spawn(writer_task);
        }
        Self {
            writer_tx: Some(writer_tx),
            events_rx,
            pending,
            steering,
            failure,
            next_id: 1,
            buffer: Default::default(),
        }
    }

    pub(super) fn spawn_on(
        handle: &tokio::runtime::Handle,
        reader: tokio::io::BufReader<ChildStdout>,
        writer: ChildStdin,
    ) -> Self {
        Self::from_parts_with(reader, writer, Some(handle))
    }

    fn failure_message(&self) -> String {
        self.failure
            .lock()
            .expect("host failure lock")
            .clone()
            .unwrap_or_else(|| "Muse host disconnected".to_owned())
    }

    pub(super) fn failed(&self) -> bool {
        self.failure.lock().expect("host failure lock").is_some()
    }

    pub(super) async fn send(&mut self, message: Value) -> Result<()> {
        if self.failed() {
            bail!("{}", self.failure_message());
        }
        let mut bytes = serde_json::to_vec(&message)?;
        ensure!(bytes.len() < MAX_FRAME, "MSP request too large");
        bytes.push(b'\n');
        let tx = self.writer_tx.as_ref().context("Muse host closed")?;
        tx.send(bytes)
            .map_err(|_| anyhow::anyhow!("Muse host closed"))
    }

    pub(super) async fn initialized(&mut self) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
            .await
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.exchange(method, Some(params), false).await
    }

    pub(super) async fn call_raw(&mut self, method: &str, params: Value) -> Result<Value> {
        self.exchange(method, Some(params), true).await
    }

    async fn exchange(&mut self, method: &str, params: Option<Value>, raw: bool) -> Result<Value> {
        if self.failed() {
            bail!("{}", self.failure_message());
        }
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .expect("pending lock")
            .insert(id, (method.to_owned(), tx, raw));
        let mut request = json!({"jsonrpc":"2.0","method":method,"id":id});
        if let Some(params) = params {
            request["params"] = params;
        }
        if let Err(error) = self.send(request).await {
            self.pending.lock().expect("pending lock").remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(anyhow::anyhow!("{}", self.failure_message())),
            Err(_) => {
                self.pending.lock().expect("pending lock").remove(&id);
                Err(anyhow::anyhow!("MSP {method} timed out"))
            }
        }
    }

    pub(super) async fn event(&mut self) -> Result<Value> {
        if let Some(v) = self.buffer.pop_front() {
            return Ok(v);
        }
        if self.failed() {
            bail!("{}", self.failure_message());
        }
        match self.events_rx.recv().await {
            Some(v) => Ok(v),
            None => Err(anyhow::anyhow!("{}", self.failure_message())),
        }
    }

    /// Idle-pump read: buffered frames first, then one channel frame
    /// bounded by `wait`. Returns `None` on timeout with no traffic.
    pub(super) async fn next_event(&mut self, wait: Duration) -> Option<Result<Value>> {
        if let Some(v) = self.buffer.pop_front() {
            return Some(Ok(v));
        }
        if self.failed() {
            return Some(Err(anyhow::anyhow!("{}", self.failure_message())));
        }
        match tokio::time::timeout(wait, self.events_rx.recv()).await {
            Ok(Some(v)) => Some(Ok(v)),
            Ok(None) => Some(Err(anyhow::anyhow!("{}", self.failure_message()))),
            Err(_) => None,
        }
    }

    pub(super) async fn respond(&mut self, id: &Value, result: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }

    pub(super) async fn begin_steer(
        &mut self,
        session: &str,
        turn: &str,
        command: uuid::Uuid,
        text: &str,
    ) -> Result<bool> {
        let id = self.next_id;
        let mut bytes = serde_json::to_vec(&json!({
            "jsonrpc":"2.0", "method":"turn/steer", "id":id,
            "params":{"commandId":command, "sessionId":session, "expectedTurnId":turn,
                "input":[{"type":"text","text":text}]}
        }))?;
        if bytes.len() >= MAX_FRAME {
            return Ok(false);
        }
        self.next_id += 1;
        self.steering
            .lock()
            .expect("steering lock")
            .insert(id, command);
        bytes.push(b'\n');
        let tx = self.writer_tx.as_ref().context("Muse host closed")?;
        match tx.send(bytes) {
            Ok(()) => Ok(true),
            Err(_) => {
                self.steering.lock().expect("steering lock").remove(&id);
                Err(anyhow::anyhow!("Muse host closed"))
            }
        }
    }

    pub(super) fn take_steer(
        &mut self,
        msg: &Value,
        turn: &str,
    ) -> Option<(uuid::Uuid, crate::acp::Delivery)> {
        if msg.get("method").is_some() {
            return None;
        }
        let id = msg["id"].as_u64()?;
        let command = self.steering.lock().expect("steering lock").remove(&id)?;
        Some((command, steer_delivery(msg, command, turn)))
    }

    /// Move immediately available routed frames into the local buffer
    /// so buffered searches observe the same order as `event()`.
    #[allow(dead_code)]
    pub(super) fn sync_buffer(&mut self) -> Result<()> {
        loop {
            match self.events_rx.try_recv() {
                Ok(v) => {
                    ensure!(self.buffer.len() < BUFFER_CAPACITY, "MSP event buffer full");
                    self.buffer.push_back(v);
                }
                Err(mpsc::error::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    if self.buffer.is_empty() {
                        bail!("{}", self.failure_message());
                    }
                    return Ok(());
                }
            }
        }
    }

    pub(super) fn buffered_empty(&mut self) -> bool {
        let _ = self.sync_buffer();
        self.buffer.is_empty()
    }

    pub(super) fn push_front_event(&mut self, v: Value) {
        self.buffer.push_front(v);
    }

    pub(super) fn buffered_len(&mut self) -> usize {
        let _ = self.sync_buffer();
        self.buffer.len()
    }

    pub(super) fn buffered_rev_find_from(
        &mut self,
        start: usize,
        f: impl Fn(&Value) -> bool,
    ) -> Option<Value> {
        let _ = self.sync_buffer();
        self.buffer.iter().skip(start).rev().find(|e| f(e)).cloned()
    }

    pub(super) fn buffered_position(
        &mut self,
        method: &str,
        key: &str,
        val: &Value,
    ) -> Option<usize> {
        let _ = self.sync_buffer();
        self.buffer
            .iter()
            .position(|e| e["method"] == method && &e["params"][key] == val)
    }

    pub(super) fn take_buffered_at(&mut self, index: usize) -> Option<Value> {
        self.buffer.remove(index)
    }

    /// Close the writer side; the reader drains until host exit.
    pub(super) fn close_input(&mut self) {
        self.writer_tx.take();
    }
}

/// Turn transport shared by ephemeral (workflow/probe) hosts and the
/// persistent routed host. Ephemeral hosts keep the original
/// request/response loop; persistent hosts route concurrently.
pub(super) enum Wire<'a> {
    Ephemeral(&'a mut Connection<tokio::io::BufReader<ChildStdout>, ChildStdin>),
    Persistent(&'a mut RoutedConnection),
}

impl Wire<'_> {
    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        match self {
            Wire::Ephemeral(rpc) => rpc.call(method, params).await,
            Wire::Persistent(rpc) => rpc.call(method, params).await,
        }
    }

    pub(super) async fn call_raw(&mut self, method: &str, params: Value) -> Result<Value> {
        match self {
            Wire::Ephemeral(rpc) => rpc.call_raw(method, params).await,
            Wire::Persistent(rpc) => rpc.call_raw(method, params).await,
        }
    }

    pub(super) async fn send(&mut self, message: Value) -> Result<()> {
        match self {
            Wire::Ephemeral(rpc) => rpc.send(message).await,
            Wire::Persistent(rpc) => rpc.send(message).await,
        }
    }

    pub(super) async fn initialized(&mut self) -> Result<()> {
        match self {
            Wire::Ephemeral(rpc) => rpc.initialized().await,
            Wire::Persistent(rpc) => rpc.initialized().await,
        }
    }

    pub(super) async fn event(&mut self) -> Result<Value> {
        match self {
            Wire::Ephemeral(rpc) => rpc.event().await,
            Wire::Persistent(rpc) => rpc.event().await,
        }
    }

    /// Idle-pump read on a persistent host. Ephemeral hosts have no
    /// idle traffic between turns and always time out.
    pub(super) async fn next_event(&mut self, wait: Duration) -> Option<Result<Value>> {
        match self {
            Wire::Ephemeral(_) => None,
            Wire::Persistent(rpc) => rpc.next_event(wait).await,
        }
    }

    pub(super) async fn begin_steer(
        &mut self,
        session: &str,
        turn: &str,
        command: uuid::Uuid,
        text: &str,
    ) -> Result<bool> {
        match self {
            Wire::Ephemeral(rpc) => rpc.begin_steer(session, turn, command, text).await,
            Wire::Persistent(rpc) => rpc.begin_steer(session, turn, command, text).await,
        }
    }

    pub(super) fn take_steer(
        &mut self,
        msg: &Value,
        turn: &str,
    ) -> Option<(uuid::Uuid, crate::acp::Delivery)> {
        match self {
            Wire::Ephemeral(rpc) => rpc.take_steer(msg, turn),
            Wire::Persistent(rpc) => rpc.take_steer(msg, turn),
        }
    }

    #[allow(dead_code)]
    pub(super) fn sync_buffer(&mut self) -> Result<()> {
        match self {
            Wire::Ephemeral(_) => Ok(()),
            Wire::Persistent(rpc) => rpc.sync_buffer(),
        }
    }

    pub(super) fn buffered_empty(&mut self) -> bool {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.is_empty(),
            Wire::Persistent(rpc) => rpc.buffered_empty(),
        }
    }

    pub(super) fn push_front_event(&mut self, v: Value) {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.push_front(v),
            Wire::Persistent(rpc) => rpc.push_front_event(v),
        }
    }

    pub(super) fn clear_buffered(&mut self) {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.clear(),
            // Persistent readers keep receiving live notifications. Events
            // queued during attach are reconciled from the snapshot and
            // handled by the idle/prompt paths rather than discarded.
            Wire::Persistent(_) => {}
        }
    }

    pub(super) fn buffered_len(&mut self) -> usize {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.len(),
            Wire::Persistent(rpc) => rpc.buffered_len(),
        }
    }

    pub(super) fn buffered_rev_find_from(
        &mut self,
        start: usize,
        f: impl Fn(&Value) -> bool,
    ) -> Option<Value> {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.iter().skip(start).rev().find(|e| f(e)).cloned(),
            Wire::Persistent(rpc) => rpc.buffered_rev_find_from(start, f),
        }
    }

    pub(super) fn buffered_position(
        &mut self,
        method: &str,
        key: &str,
        val: &Value,
    ) -> Option<usize> {
        match self {
            Wire::Ephemeral(rpc) => rpc
                .events
                .iter()
                .position(|e| e["method"] == method && &e["params"][key] == val),
            Wire::Persistent(rpc) => rpc.buffered_position(method, key, val),
        }
    }

    pub(super) fn take_buffered_at(&mut self, index: usize) -> Option<Value> {
        match self {
            Wire::Ephemeral(rpc) => rpc.events.remove(index),
            Wire::Persistent(rpc) => rpc.take_buffered_at(index),
        }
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
        assert_eq!(rpc.call("usage/read", json!({})).await.unwrap()["ok"], true);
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

    #[tokio::test]
    async fn routed_connection_keeps_receiving_while_call_awaits() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let (client_in, mut host_out) = tokio::io::duplex(4096);
        let (mut host_in, client_out) = tokio::io::duplex(4096);
        let mut client =
            RoutedConnection::from_parts(tokio::io::BufReader::new(client_in), client_out);
        let host = tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(&mut host_in);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("\"method\":\"initialize\""), "{line}");
            host_out
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"method\":\"session/tokenUsage\",\"params\":{}}\n",
                )
                .await
                .unwrap();
            host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"userInput/request\",\"params\":{}}\n")
                .await
                .unwrap();
            host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n")
                .await
                .unwrap();
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("\"id\":99"), "receipt: {line}");
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("approval/decide"), "{line}");
            host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"status\":\"accepted\"}}\n")
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
        });
        let result = client.call("initialize", json!({})).await.unwrap();
        assert_eq!(result, json!({"ok": true}));
        let first = client.event().await.unwrap();
        assert_eq!(first["method"], "session/tokenUsage");
        let second = client.event().await.unwrap();
        assert_eq!(second["method"], "userInput/request");
        assert_eq!(second["id"], 99);
        client
            .respond(&second["id"].clone(), json!({}))
            .await
            .unwrap();
        let ack = client.call("approval/decide", json!({})).await.unwrap();
        assert_eq!(ack["status"], "accepted");
        assert!(client.next_event(Duration::from_millis(50)).await.is_none());
        host.await.unwrap();
    }

    #[tokio::test]
    async fn routed_connection_fails_host_on_uncorrelated_reply() {
        use tokio::io::AsyncWriteExt;
        let (client_in, mut host_out) = tokio::io::duplex(4096);
        let (_host_in, client_out) = tokio::io::duplex(4096);
        let mut client =
            RoutedConnection::from_parts(tokio::io::BufReader::new(client_in), client_out);
        tokio::spawn(async move {
            let _ = host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":777,\"result\":{}}\n")
                .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        });
        let error =
            tokio::time::timeout(Duration::from_secs(2), client.call("initialize", json!({})))
                .await
                .expect("call settled")
                .unwrap_err();
        assert!(error.to_string().contains("uncorrelated"), "{error:#}");
        assert!(client.failed());
        assert!(client.event().await.is_err());
    }

    fn usage_changed_params(now: i64, used: f64, tier: &str) -> Value {
        json!({
            "observedAtMs": now,
            "tier": tier,
            "window": {
                "windowDurationMins": 300,
                "usedPercent": used,
                "resetsAtMs": now + 3_600_000
            },
            "weekly": {"usedPercent": 42, "resetsAtMs": now + 604_800_000}
        })
    }

    #[tokio::test]
    async fn muse_usage_changed_notification_is_observed_on_execution_connection() {
        let _guard = crate::muse::usage::test_live_usage_guard().await;
        let live = crate::muse::usage::subscribe_live_usage();
        let now = crate::muse::usage::now();
        let params = usage_changed_params(now, 25.0, "execution-tier");
        let frames = format!(
            "{}\n{}\n",
            json!({"jsonrpc":"2.0","method":"usage/changed","params":params}),
            json!({"jsonrpc":"2.0","id":1,"result":{"ok":true}})
        );
        let mut rpc = Connection::new(BufReader::new(frames.as_bytes()), tokio::io::sink());
        rpc.execution = true;
        assert_eq!(
            rpc.call("initialize", json!({})).await.unwrap(),
            json!({"ok": true})
        );
        let broadcast = live.borrow().clone().expect("observed live usage");
        assert!(broadcast.from_live_msp);
        assert_eq!(
            broadcast.observed.tier_id.as_deref(),
            Some("execution-tier")
        );
        assert_eq!(
            broadcast
                .observed
                .allowance
                .five_hour()
                .unwrap()
                .used_percent(),
            25.0
        );

        let ignored_params = usage_changed_params(now, 75.0, "ignored-tier");
        let ignored = format!(
            "{}\n{}\n",
            json!({"jsonrpc":"2.0","method":"usage/changed","params":ignored_params}),
            json!({"jsonrpc":"2.0","id":1,"result":{"ok":true}})
        );
        let mut probe = Connection::new(BufReader::new(ignored.as_bytes()), tokio::io::sink());
        assert_eq!(
            probe.call("initialize", json!({})).await.unwrap(),
            json!({"ok": true})
        );
        let broadcast = live.borrow().clone().expect("observed live usage");
        assert!(broadcast.from_live_msp);
        assert_eq!(
            broadcast.observed.tier_id.as_deref(),
            Some("execution-tier")
        );
    }

    #[tokio::test]
    async fn muse_usage_changed_notification_is_observed_on_routed_connection() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let _guard = crate::muse::usage::test_live_usage_guard().await;
        let live = crate::muse::usage::subscribe_live_usage();
        let now = crate::muse::usage::now();
        let params = usage_changed_params(now, 42.0, "chat-tier");
        let (client_in, mut host_out) = tokio::io::duplex(4096);
        let (mut host_in, client_out) = tokio::io::duplex(4096);
        let mut client =
            RoutedConnection::from_parts(tokio::io::BufReader::new(client_in), client_out);
        let event = json!({"jsonrpc":"2.0","method":"usage/changed","params":params}).to_string();
        let host = tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(&mut host_in);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.contains("\"method\":\"initialize\""), "{line}");
            host_out
                .write_all(format!("{event}\n").as_bytes())
                .await
                .unwrap();
            host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n")
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let result = client.call("initialize", json!({})).await.unwrap();
        assert_eq!(result, json!({"ok": true}));
        let broadcast = live.borrow().clone().expect("observed live usage");
        assert!(broadcast.from_live_msp);
        assert_eq!(broadcast.observed.tier_id.as_deref(), Some("chat-tier"));
        assert_eq!(
            broadcast
                .observed
                .allowance
                .five_hour()
                .unwrap()
                .used_percent(),
            42.0
        );
        let routed = client.event().await.unwrap();
        assert_eq!(routed["method"], "usage/changed");
        host.await.unwrap();
    }

    #[tokio::test]
    async fn buffered_search_from_ignores_earlier_events() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let (client_in, mut host_out) = tokio::io::duplex(4096);
        let (mut host_in, client_out) = tokio::io::duplex(4096);
        let mut client =
            RoutedConnection::from_parts(tokio::io::BufReader::new(client_in), client_out);
        client
            .buffer
            .push_back(json!({"method":"session/reasoningEffortChanged","params":{"value":0}}));
        let start = client.buffered_len();
        assert_eq!(start, 1);

        let host = tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(&mut host_in);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            host_out
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"method\":\"session/reasoningEffortChanged\",\"params\":{\"value\":1}}\n",
                )
                .await
                .unwrap();
            host_out
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"method\":\"session/reasoningEffortChanged\",\"params\":{\"value\":2}}\n",
                )
                .await
                .unwrap();
            host_out
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n")
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        });
        assert_eq!(
            client.call("session/read", json!({})).await.unwrap(),
            json!({"ok": true})
        );
        assert_eq!(client.buffered_len(), 3);
        assert!(
            client
                .buffered_rev_find_from(start, |e| e["params"]["value"] == 0)
                .is_none()
        );
        assert_eq!(
            client
                .buffered_rev_find_from(start, |e| e["method"] == "session/reasoningEffortChanged")
                .unwrap()["params"]["value"],
            2
        );

        let mut wire = Wire::Persistent(&mut client);
        assert_eq!(wire.buffered_len(), 3);
        assert!(
            wire.buffered_rev_find_from(start, |e| e["params"]["value"] == 0)
                .is_none()
        );
        assert_eq!(
            wire.buffered_rev_find_from(start, |e| e["method"] == "session/reasoningEffortChanged")
                .unwrap()["params"]["value"],
            2
        );
        host.await.unwrap();
    }
}
