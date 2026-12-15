//! Attempt-local scheduling. Providers drive this from their own receive loop so
//! a timer cannot outlive, interrupt or accidentally address another session.
use std::{collections::HashSet, time::Duration};

use serde::Deserialize;
use tokio::{sync::mpsc::UnboundedSender, time::Instant};
use uuid::Uuid;

use super::{EtaUpdate, HarnessRequest, HarnessStreamEvent};

const TEN_MINUTES: Duration = Duration::from_secs(600);
const CONTINUE: &str = "Continue the original Implement step immediately. Return the required final output, without any more estimates.";

fn refresh_interval(remaining_minutes: u64, accelerated_last: bool) -> Duration {
    let minutes = if remaining_minutes < 10 {
        (remaining_minutes + 1).max(5)
    } else {
        remaining_minutes.div_ceil(3).clamp(10, 30)
    };
    let interval = Duration::from_secs(minutes * 60);
    if accelerated_last {
        interval.max(TEN_MINUTES)
    } else {
        interval
    }
}

fn estimate_prompt(elapsed: Duration, id: &str) -> String {
    let elapsed = match elapsed.as_secs() / 60 {
        0 => "less than a minute".to_owned(),
        1 => "1 minute".to_owned(),
        minutes => format!("{minutes} minutes"),
    };
    format!(
        r#"You have spent {elapsed} of active time on this Implement run. Estimate the whole minutes remaining to complete implementation, including focused validation and expected fixes. Exclude the separate Checks, Review and Git steps.

Send a separate progress message containing exactly `{{"forgra_eta":"{id}","remaining_minutes":N}}`. Replace N with an unquoted nonnegative whole number.

Continue implementing immediately and preserve the original final output requirements."#
    )
}

// Store all deadlines as active time since origin. Moving the origin on
// resume also shifts deadlines created by a reply received while paused.
struct ActiveClock {
    origin: Instant,
    paused: Option<Instant>,
}

impl Default for ActiveClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            paused: None,
        }
    }
}

impl ActiveClock {
    fn elapsed(&self) -> Duration {
        self.paused.unwrap_or_else(Instant::now) - self.origin
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attempt {
    Initial,
    ImmediateRetry,
    AfterCooldown,
}

#[derive(Default)]
enum Polling {
    Scheduled(Duration),
    Awaiting {
        id: String,
        deadline: Duration,
        attempt: Attempt,
    },
    Cooldown(Duration),
    #[default]
    Disabled,
}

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
    clock: ActiveClock,
    polling: Polling,
    accelerated_last: bool,
    expires: Option<Duration>,
    expired_ids: HashSet<String>,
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
        Self {
            target: Some((step, sender)),
            reached,
            clock: ActiveClock::default(),
            polling: Polling::Scheduled(if reached { Duration::ZERO } else { TEN_MINUTES }),
            accelerated_last: false,
            expires: None,
            expired_ids: HashSet::new(),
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
        if self.target.is_none() || paused == self.clock.paused.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(start) = self.clock.paused.take() {
            self.clock.origin += now - start;
            if let Some(end) = self
                .expires
                .and_then(|at| self.clock.origin.checked_add(at))
            {
                self.emit(EtaUpdate::Countdown(end.into_std()));
            }
        } else {
            self.clock.paused = Some(now);
            if self.expires.is_some() {
                self.emit(EtaUpdate::Clear);
            }
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        if self.clock.paused.is_some() {
            return None;
        }
        let at = match self.polling {
            Polling::Scheduled(at) | Polling::Cooldown(at) => at,
            Polling::Awaiting { deadline, .. } => deadline,
            Polling::Disabled => return None,
        };
        self.clock.origin.checked_add(at)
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
        if self.deadline()? > Instant::now() {
            return None;
        }
        self.record_threshold();
        let attempt = match std::mem::take(&mut self.polling) {
            Polling::Scheduled(_) => Attempt::Initial,
            Polling::Cooldown(_) => Attempt::AfterCooldown,
            Polling::Awaiting {
                id,
                deadline,
                attempt,
            } => {
                self.expired_ids.insert(id);
                match attempt {
                    Attempt::Initial => Attempt::ImmediateRetry,
                    Attempt::ImmediateRetry => {
                        self.clear_countdown();
                        self.polling = Polling::Cooldown(deadline + TEN_MINUTES);
                        return None;
                    }
                    Attempt::AfterCooldown => {
                        self.disable();
                        return None;
                    }
                }
            }
            Polling::Disabled => return None,
        };
        let elapsed = self.clock.elapsed();
        let id = Uuid::new_v4().to_string();
        let prompt = estimate_prompt(elapsed, &id);
        self.polling = Polling::Awaiting {
            id,
            deadline: elapsed + TEN_MINUTES,
            attempt,
        };
        Some(prompt)
    }

    pub(crate) fn disable(&mut self) {
        self.polling = Polling::Disabled;
        self.clear_countdown();
    }

    fn clear_countdown(&mut self) {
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

    fn handle_reply(&mut self, reply: Reply) {
        let elapsed = self.clock.elapsed();
        let Some(seconds) = reply.remaining_minutes.checked_mul(60) else {
            return;
        };
        let Some(expires) = elapsed.checked_add(Duration::from_secs(seconds)) else {
            return;
        };
        let Some(end) = self.clock.origin.checked_add(expires) else {
            return;
        };
        if self.expired_ids.contains(&reply.forgra_eta) {
            self.terminal_eta = true;
            return;
        }
        let Polling::Awaiting {
            ref id,
            deadline,
            attempt,
        } = self.polling
        else {
            return;
        };
        if id != &reply.forgra_eta {
            return;
        }
        // A complete but late reply can still end the turn. The receive
        // loop may not have serviced the timeout yet.
        self.terminal_eta = true;
        if elapsed >= deadline {
            return;
        }
        let limit_acceleration = attempt == Attempt::Initial && self.accelerated_last;
        let interval = refresh_interval(reply.remaining_minutes, limit_acceleration);
        self.accelerated_last = interval < TEN_MINUTES;
        self.polling = Polling::Scheduled(elapsed + interval);
        self.expires = Some(expires);
        if self.clock.paused.is_none() {
            self.emit(EtaUpdate::Countdown(end.into_std()));
        }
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
                if let Ok(reply) = serde_json::from_str::<Reply>(&text) {
                    self.handle_reply(reply);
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
        let Polling::Awaiting { id, .. } = &eta.polling else {
            panic!("expected an outstanding ETA request");
        };
        format!(r#"{{"forgra_eta":"{id}","remaining_minutes":{minutes}}}"#)
    }

    fn minutes(n: u64) -> Duration {
        Duration::from_secs(n * 60)
    }

    #[test]
    fn eta_refresh_rounds_up_and_bounds_intervals() {
        for (remaining, expected) in [
            (0, 5),
            (4, 5),
            (5, 6),
            (8, 9),
            (9, 10),
            (10, 10),
            (30, 10),
            (31, 11),
            (45, 15),
            (60, 20),
            (90, 30),
            (u64::MAX, 30),
        ] {
            assert_eq!(refresh_interval(remaining, false), minutes(expected));
            assert_eq!(refresh_interval(remaining, true), minutes(expected.max(10)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn eta_short_refreshes_alternate_and_retry_success_resets_backoff() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx, true);
        for interval in [5, 10, 5, 10, 5] {
            eta.due().unwrap();
            eta.filter(&reply(&eta, "2"));
            assert_eq!(eta.deadline(), Some(Instant::now() + minutes(interval)));
            advance(minutes(interval)).await;
        }
        eta.due().unwrap();
        advance(TEN_MINUTES).await;
        eta.due().unwrap();
        eta.filter(&reply(&eta, "2"));
        assert_eq!(eta.deadline(), Some(Instant::now() + minutes(5)));
        advance(minutes(5)).await;
        eta.due().unwrap();
        advance(TEN_MINUTES).await;
        assert!(eta.due().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn eta_active_clock_ignores_traffic_and_pauses_during_backoff() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx, false);
        for _ in 0..599 {
            advance(Duration::from_secs(1)).await;
            assert!(eta.due().is_none());
            assert_eq!(eta.filter("progress"), "progress");
        }
        eta.pause(true);
        advance(TEN_MINUTES).await;
        assert!(eta.deadline().is_none() && eta.due().is_none());
        eta.pause(false);
        advance(Duration::from_secs(1)).await;
        assert!(
            eta.due()
                .unwrap()
                .contains("spent 10 minutes of active time")
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            HarnessStreamEvent::Eta {
                update: EtaUpdate::ThresholdReached,
                ..
            }
        ));
        let msg = reply(&eta, "60");
        advance(Duration::from_secs(45)).await;
        for c in msg.chars() {
            assert!(eta.filter(&c.to_string()).is_empty());
        }
        let end = Instant::now() + minutes(60);
        assert_eq!(eta.deadline(), Some(Instant::now() + minutes(20)));
        let mut receive = || match rx.try_recv().unwrap() {
            HarnessStreamEvent::Eta { update, .. } => update,
            _ => panic!("unexpected stream event"),
        };
        assert_eq!(receive(), EtaUpdate::Countdown(end.into_std()));
        eta.pause(true);
        assert_eq!(receive(), EtaUpdate::Clear);
        advance(TEN_MINUTES).await;
        eta.pause(false);
        assert_eq!(
            receive(),
            EtaUpdate::Countdown((end + TEN_MINUTES).into_std())
        );
        advance(minutes(20)).await;
        assert!(
            eta.due()
                .unwrap()
                .contains("spent 30 minutes of active time")
        );
        assert!(eta.filter(&msg).is_empty());
        assert!(eta.expires.is_some());
        advance(TEN_MINUTES).await;
        assert!(eta.due().is_some());
        assert!(eta.expires.is_some());
        advance(TEN_MINUTES).await;
        assert!(eta.due().is_none());
        assert_eq!(receive(), EtaUpdate::Clear);
        assert!(eta.expires.is_none());
        eta.pause(true);
        advance(minutes(30)).await;
        assert!(eta.deadline().is_none());
        eta.pause(false);
        assert_eq!(eta.deadline(), Some(Instant::now() + TEN_MINUTES));
        advance(TEN_MINUTES).await;
        assert!(
            eta.due()
                .unwrap()
                .contains("spent 60 minutes of active time")
        );
        advance(TEN_MINUTES).await;
        assert!(eta.due().is_none());
        eta.new_turn();
        assert!(eta.deadline().is_none());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn eta_reply_during_pause_uses_frozen_clock_and_publishes_on_resume() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx, true);
        eta.due().unwrap();
        advance(minutes(9)).await;
        eta.pause(true);
        advance(minutes(30)).await;
        eta.pause(false);
        assert_eq!(eta.deadline(), Some(Instant::now() + minutes(1)));
        eta.pause(true);
        advance(minutes(30)).await;
        eta.filter(&reply(&eta, "5"));
        advance(minutes(30)).await;
        assert!(rx.try_recv().is_err());
        assert!(eta.deadline().is_none());
        eta.pause(false);
        assert!(matches!(
            rx.try_recv().unwrap(),
            HarnessStreamEvent::Eta {
                update: EtaUpdate::Countdown(end),
                ..
            } if end == (Instant::now() + minutes(5)).into_std()
        ));
        assert_eq!(eta.deadline(), Some(Instant::now() + minutes(6)));
        advance(minutes(6)).await;
        assert!(
            eta.due()
                .unwrap()
                .contains("spent 15 minutes of active time")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn eta_deadline_applies_to_last_fragment_even_before_timer_runs() {
        let tick = Duration::from_millis(1);
        for delay in [TEN_MINUTES - tick, TEN_MINUTES, TEN_MINUTES + tick] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let mut eta = EtaController::new("implement".into(), tx, true);
            eta.due().unwrap();
            let deadline = eta.deadline();
            let msg = reply(&eta, "45");
            assert!(eta.filter(&msg[..msg.len() - 1]).is_empty());
            advance(delay).await;
            assert!(eta.filter("}").is_empty());
            if delay < TEN_MINUTES {
                assert_eq!(eta.deadline(), Some(Instant::now() + minutes(15)));
                assert_eq!(eta.expires, Some(delay + minutes(45)));
            } else {
                assert_eq!(eta.deadline(), deadline);
                assert!(rx.try_recv().is_err());
                assert!(eta.continuation(false).is_some());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn eta_expired_ids_allow_only_one_recovery_without_changing_polling() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut eta = EtaController::new("implement".into(), tx, true);
        eta.due().unwrap();
        let expired = reply(&eta, "3");
        advance(TEN_MINUTES).await;
        eta.due().unwrap();
        let deadline = eta.deadline();
        advance(minutes(1)).await;
        assert!(eta.filter(&expired).is_empty());
        assert_eq!(eta.deadline(), deadline);
        assert!(eta.continuation(true).is_none());
        advance(minutes(9)).await;
        assert!(eta.due().is_none());
        advance(TEN_MINUTES).await;
        eta.due().unwrap();
        advance(TEN_MINUTES).await;
        assert!(eta.due().is_none());
        eta.new_turn();
        eta.filter(r#"{"forgra_eta":"unknown","remaining_minutes":3}"#);
        eta.filter(&expired.replace(":3", ":-1"));
        assert!(eta.continuation(false).is_none());
        eta.filter(&expired);
        assert!(eta.deadline().is_none());
        assert!(eta.continuation(false).is_some());
        eta.new_turn();
        eta.filter(&expired);
        assert!(eta.continuation(false).is_none());
        assert!(eta.deadline().is_none());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn eta_qualification_survives_recovery_before_the_first_send() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut first = EtaController::new("implement".into(), tx.clone(), false);
        advance(TEN_MINUTES).await;
        assert!(first.record_threshold());
        assert!(!first.record_threshold());
        assert_eq!(first.deadline(), Some(Instant::now()));
        assert!(matches!(first.polling, Polling::Scheduled(_)));
        drop(first);
        let HarnessStreamEvent::Eta {
            update: EtaUpdate::ThresholdReached,
            ..
        } = rx.try_recv().unwrap()
        else {
            panic!("missing threshold event");
        };
        let mut restarted = EtaController::new("implement".into(), tx, true);
        let prompt = restarted.due().unwrap();
        assert!(prompt.contains("spent less than a minute of active time"));
        assert!(prompt.contains("including focused validation and expected fixes"));
        assert!(prompt.contains("Exclude the separate Checks, Review and Git steps"));
        assert!(prompt.contains(&reply(&restarted, "N")));
        assert_eq!(prompt.matches("remaining_minutes").count(), 1);
        assert!(prompt.contains("unquoted nonnegative whole number"));
        assert!(prompt.contains("preserve the original final output requirements"));
        assert!(estimate_prompt(Duration::from_secs(119), "id").contains("spent 1 minute of"));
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
                assert_eq!(eta.expires, Some(minutes(8)));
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
        advance(TEN_MINUTES).await;
        assert!(retry.continuation(false).is_none() && retry.due().is_none());
    }
}
