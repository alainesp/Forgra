//! Attempt-local scheduling. Providers drive this from their own receive loop so
//! a timer cannot outlive, interrupt or accidentally address another session.
use std::time::Duration;

use serde::Deserialize;
use tokio::{sync::mpsc::UnboundedSender, time::Instant};
use uuid::Uuid;

use super::{EtaUpdate, HarnessRequest, HarnessStreamEvent};

const INTERVAL: Duration = Duration::from_secs(600);
const CONTINUE: &str = "Continue the original Implement step immediately. Return the required final output, without any more estimates.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    forgra_eta: String,
    remaining_minutes: u64,
}

#[derive(Default)]
pub(crate) struct EtaController {
    target: Option<(String, UnboundedSender<HarnessStreamEvent>)>,
    reached: bool,
    next: Option<Instant>,
    paused: Option<Instant>,
    expires: Option<Instant>,
    pending: Option<String>,
    terminal_eta: bool,
    continued: bool,
    fragment: JsonFragment,
}

impl EtaController {
    pub(crate) fn start(request: &HarnessRequest) -> Self {
        let output = &request.execution.output;
        match (output.eta_threshold_reached, &output.event_sender) {
            (Some(reached), Some(sender)) => {
                Self::new(request.step_id.clone(), sender.clone(), reached)
            }
            _ => Self::default(),
        }
    }

    pub(crate) fn new(
        step: String,
        sender: UnboundedSender<HarnessStreamEvent>,
        reached: bool,
    ) -> Self {
        let now = Instant::now();
        Self {
            target: Some((step, sender)),
            reached,
            next: Some(if reached { now } else { now + INTERVAL }),
            paused: None,
            expires: None,
            pending: None,
            terminal_eta: false,
            continued: false,
            fragment: JsonFragment::default(),
        }
    }

    pub(crate) fn listening(&self) -> bool {
        self.reached
    }

    pub(crate) fn new_turn(&mut self) {
        self.reset_message();
        self.terminal_eta = false;
    }

    fn emit(&self, update: EtaUpdate) {
        if let Some((step_id, sender)) = &self.target {
            let _ = sender.send(HarnessStreamEvent::Eta {
                step_id: step_id.clone(),
                update,
            });
        }
    }

    pub(crate) fn pause(&mut self, paused: bool) {
        if self.target.is_none() || paused == self.paused.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(start) = self.paused.take() {
            let elapsed = now.saturating_duration_since(start);
            self.next = self.next.and_then(|t| t.checked_add(elapsed));
            self.expires = self.expires.and_then(|t| t.checked_add(elapsed));
            if let Some(end) = self.expires {
                self.emit(EtaUpdate::Countdown(end.into_std()));
            }
        } else {
            self.paused = Some(now);
            if self.expires.is_some() {
                self.emit(EtaUpdate::Clear);
            }
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.next.filter(|_| self.paused.is_none())
    }

    // Idle recovery may take priority over sending a steer, or replace the
    // entire provider process. Qualification belongs to the active clock.
    pub(crate) fn record_threshold(&mut self) -> bool {
        if !self.reached && self.deadline().is_some_and(|at| at <= Instant::now()) {
            self.reached = true;
            self.emit(EtaUpdate::ThresholdReached);
            return true;
        }
        false
    }

    pub(crate) fn due(&mut self) -> Option<String> {
        let now = Instant::now();
        if self.deadline()? > now {
            return None;
        }
        self.record_threshold();
        if self.pending.is_some() && self.expires.take().is_some() {
            self.emit(EtaUpdate::Clear);
        }
        let id = Uuid::new_v4().to_string();
        let prompt = format!(
            r#"Estimate whole minutes remaining for the current Implement step, excluding Checks, Review and Git. Send a separate progress message exactly {{"forgra_eta":"{id}","remaining_minutes":12}}, replacing 12 with your estimate. Continue implementing immediately and preserve the original final output requirements."#
        );
        self.pending = Some(id);
        self.next = Some(now + INTERVAL);
        Some(prompt)
    }

    pub(crate) fn disable(&mut self) {
        self.next = None;
        self.pending = None;
        if self.expires.take().is_some() {
            self.emit(EtaUpdate::Clear);
        }
    }

    pub(crate) fn continuation(&mut self, has_result: bool) -> Option<String> {
        if !self.terminal_eta || self.continued || has_result {
            return None;
        }
        self.continued = true;
        self.disable();
        Some(CONTINUE.to_owned())
    }

    pub(crate) fn reset_message(&mut self) {
        self.fragment = JsonFragment::default();
    }

    // Object boundaries are independent of provider chunks and line breaks.
    // Redact even rejected control objects, regardless of key order.
    pub(crate) fn filter(&mut self, chunk: &str) -> String {
        if !self.reached {
            return chunk.to_owned();
        }
        let mut visible = String::new();
        let mut after_control = false;
        for ch in chunk.chars() {
            if self.fragment.depth == 0 && ch != '{' {
                if !ch.is_whitespace() {
                    self.terminal_eta = false;
                }
                if !after_control || !ch.is_whitespace() {
                    visible.push(ch);
                    after_control = false;
                }
                continue;
            }
            let Some(text) = self.fragment.push(ch) else {
                continue;
            };
            after_control = text.contains(r#""forgra_eta""#)
                && serde_json::from_str::<serde_json::Value>(&text)
                    .map_or(true, |value| value.get("forgra_eta").is_some());
            if after_control {
                if let Ok(reply) = serde_json::from_str::<Reply>(&text)
                    && self.pending.as_ref() == Some(&reply.forgra_eta)
                    && let Some(seconds) = reply.remaining_minutes.checked_mul(60)
                    && let Some(end) = self
                        .paused
                        .unwrap_or_else(Instant::now)
                        .checked_add(Duration::from_secs(seconds))
                {
                    self.terminal_eta = true;
                    self.pending = None;
                    self.expires = Some(end);
                    if self.paused.is_none() {
                        self.emit(EtaUpdate::Countdown(end.into_std()));
                    }
                }
            } else {
                self.terminal_eta = false;
                visible.push_str(&text);
            }
        }
        visible
    }
}

#[derive(Default)]
struct JsonFragment {
    text: String,
    depth: usize,
    quoted: bool,
    escaped: bool,
}

impl JsonFragment {
    fn push(&mut self, ch: char) -> Option<String> {
        self.text.push(ch);
        if self.escaped {
            self.escaped = false;
        } else if self.quoted && ch == '\\' {
            self.escaped = true;
        } else if ch == '"' {
            self.quoted = !self.quoted;
        } else if !self.quoted {
            match ch {
                '{' => self.depth += 1,
                '}' => self.depth -= 1,
                _ => {}
            }
        }
        (self.depth == 0).then(|| std::mem::take(&mut self.text))
    }
}

impl Drop for EtaController {
    fn drop(&mut self) {
        self.disable();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::advance;

    fn reply(eta: &EtaController, minutes: &str) -> String {
        format!(
            r#"{{"forgra_eta":"{}","remaining_minutes":{minutes}}}"#,
            eta.pending.as_ref().unwrap()
        )
    }

    #[tokio::test(start_paused = true)]
    async fn eta_active_clock_ignores_traffic_pauses_and_expires_after_two_misses() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx, false);
        for _ in 0..599 {
            advance(Duration::from_secs(1)).await;
            assert!(eta.due().is_none());
            assert_eq!(eta.filter("progress"), "progress");
        }
        eta.pause(true);
        advance(INTERVAL).await;
        assert!(eta.deadline().is_none() && eta.due().is_none());
        eta.pause(false);
        advance(Duration::from_secs(1)).await;
        assert!(eta.due().is_some());
        assert!(matches!(
            rx.try_recv().unwrap(),
            HarnessStreamEvent::Eta {
                update: EtaUpdate::ThresholdReached,
                ..
            }
        ));
        let msg = reply(&eta, "12");
        advance(Duration::from_secs(45)).await;
        for c in msg.chars() {
            assert!(eta.filter(&c.to_string()).is_empty());
        }
        let end = Instant::now() + Duration::from_secs(720);
        assert_eq!(eta.expires, Some(end));
        let mut receive = || match rx.try_recv().unwrap() {
            HarnessStreamEvent::Eta { update, .. } => update,
            _ => panic!("unexpected stream event"),
        };
        assert_eq!(receive(), EtaUpdate::Countdown(end.into_std()));
        eta.pause(true);
        assert_eq!(receive(), EtaUpdate::Clear);
        advance(INTERVAL).await;
        eta.pause(false);
        assert_eq!(receive(), EtaUpdate::Countdown((end + INTERVAL).into_std()));
        advance(Duration::from_secs(555)).await;
        assert!(eta.due().is_some());
        assert!(eta.filter(&msg).is_empty());
        assert!(eta.pending.is_some() && eta.expires.is_some());
        advance(INTERVAL).await;
        assert!(eta.due().is_some());
        assert_eq!(receive(), EtaUpdate::Clear);
        assert!(eta.expires.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn eta_qualification_survives_recovery_before_the_first_send() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut first = EtaController::new("implement".into(), tx.clone(), false);
        advance(INTERVAL).await;
        assert!(first.record_threshold());
        assert!(!first.record_threshold());
        assert_eq!(first.deadline(), Some(Instant::now()));
        assert!(first.pending.is_none());
        drop(first);
        let HarnessStreamEvent::Eta {
            update: EtaUpdate::ThresholdReached,
            ..
        } = rx.try_recv().unwrap()
        else {
            panic!("missing threshold event");
        };
        let mut restarted = EtaController::new("implement".into(), tx, true);
        assert!(restarted.due().is_some());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn eta_separates_adjacent_objects_at_every_fragment_boundary() {
        let result = r#"{"summary":"braces }{\"","nested":{"forgra_eta":"example"}}"#;
        for reverse in [false, true] {
            for cut in 0..=160 {
                let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
                let mut eta = EtaController::new("implement".into(), tx, true);
                eta.due().unwrap();
                let valid = reply(&eta, "8");
                let malformed = valid.replacen('{', "{\"extra\":1,", 1);
                let visible = eta.filter(&malformed[..10]) + &eta.filter(&malformed[10..]);
                assert_eq!(visible, "");
                assert!(eta.expires.is_none());
                let joined = if reverse {
                    format!("{result}{valid}")
                } else {
                    format!("{valid}{result}")
                };
                let (a, b) = joined.split_at(cut.min(joined.len()));
                assert_eq!(eta.filter(a) + &eta.filter(b), result);
                assert_eq!(eta.expires, Some(Instant::now() + Duration::from_secs(480)));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn eta_qualified_attempt_starts_empty_and_only_accepts_one_valid_reply() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx.clone(), true);
        assert!(eta.due().is_some());
        for invalid in [
            "-1",
            "1.1",
            "null",
            r#""1""#,
            "0.0",
            "true",
            "18446744073709551615",
        ] {
            assert!(eta.filter(&reply(&eta, invalid)).is_empty());
        }
        assert!(
            eta.filter(r#"{"forgra_eta":"stale","remaining_minutes":1}"#)
                .is_empty()
        );
        assert!(rx.try_recv().is_err());
        let msg = reply(&eta, "0");
        assert_eq!(
            eta.filter(&format!("{msg}\n{{\"summary\":\"ok\"}}")),
            r#"{"summary":"ok"}"#
        );
        assert!(eta.filter(&msg).is_empty());
        assert!(matches!(
            rx.try_recv().unwrap(),
            HarnessStreamEvent::Eta {
                update: EtaUpdate::Countdown(_),
                ..
            }
        ));
        assert!(rx.try_recv().is_err());
        drop(eta);
        assert!(matches!(
            rx.try_recv().unwrap(),
            HarnessStreamEvent::Eta {
                update: EtaUpdate::Clear,
                ..
            }
        ));
        let mut retry = EtaController::new("implement".into(), tx, true);
        assert!(retry.due().is_some());
        assert!(retry.filter(&msg).is_empty());
        assert!(retry.expires.is_none());
        assert!(retry.filter(&reply(&retry, "2")).is_empty());
        assert!(retry.continuation(false).is_some());
        advance(INTERVAL).await;
        assert!(retry.continuation(false).is_none() && retry.due().is_none());
    }
}
