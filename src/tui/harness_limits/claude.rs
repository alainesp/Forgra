use super::*;
use acp_adapter::usage::{UsageLimit, Window as QuotaWindow};

#[derive(Default)]
pub(in crate::tui) struct ClaudeLimits {
    generation: u64,
    pending: bool,
    failed: bool,
    sample: Option<(i64, Vec<UsageLimit>)>,
    pub(in crate::tui) next: Option<Instant>,
}

async fn read() -> Option<Vec<UsageLimit>> {
    let program = crate::commands::resolve_command("claude").ok()?;
    let report =
        acp_adapter::claude::process::read_usage(&program, None, &[], Duration::from_secs(15))
            .await
            .ok()?;
    Some(report.limits)
}

impl ClaudeLimits {
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = false;
        self.next = None;
    }
    pub(in crate::tui) fn service(
        &mut self,
        tx: &mpsc::UnboundedSender<TuiMessage>,
        now: Instant,
    ) -> bool {
        if self.pending || self.next.is_some_and(|next| next > now) {
            return false;
        }
        self.pending = true;
        self.next = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let tx = tx.clone();
        tokio::spawn(async move {
            let result = read().await;
            let _ = tx.send(TuiMessage::Refresh(TuiRefreshMessage::ClaudeLimits(
                generation, result,
            )));
        });
        true
    }

    pub(in crate::tui) fn finish(
        &mut self,
        generation: u64,
        result: Option<Vec<UsageLimit>>,
    ) -> bool {
        if !self.pending || generation != self.generation {
            return false;
        }
        self.pending = false;
        self.next = Some(Instant::now() + HARNESS_LIMITS_REFRESH_INTERVAL);
        self.failed = result.is_none();
        if let Some(windows) = result {
            self.sample = Some((current_epoch_secs(), windows));
        }
        true
    }

    pub(super) fn resets(&self) -> impl Iterator<Item = i64> + '_ {
        self.sample.iter().flat_map(|(_, windows)| {
            windows
                .iter()
                .filter_map(|window| window.resets_at.map(|reset| (reset / 1000) as i64))
        })
    }

    fn windows(&self, now: i64) -> impl Iterator<Item = (&str, WindowValue, Option<i64>)> {
        self.sample.iter().flat_map(move |(at, windows)| {
            windows.iter().map(move |w| {
                let reset = w.resets_at.map(|t| (t / 1000) as i64);
                let duration = match w.window {
                    QuotaWindow::Rolling { minutes } => minutes,
                    _ => 0,
                };
                (
                    w.label.as_str(),
                    WindowValue::new(w.percent.clamp(0., 100.), duration, reset, false, *at, now),
                    reset,
                )
            })
        })
    }

    fn status(&self) -> &'static str {
        match &self.sample {
            Some(_) if self.failed => "stale",
            Some((_, windows)) if windows.is_empty() => "no subscription windows",
            Some(_) => "",
            None if self.failed => "unavailable",
            None => "loading",
        }
    }

    pub(in crate::tui) fn footer(&self, palette: ThemePalette) -> Vec<Span<'static>> {
        let muted = palette.footer_style(FooterTone::Muted);
        let mut spans = vec![Span::styled("Claude", muted)];
        for (label, value, _) in self.windows(current_epoch_secs()) {
            spans.push(Span::styled(format!(" {label} "), muted));
            spans.push(Span::styled(value.text, palette.footer_style(value.tone)));
        }
        if !self.status().is_empty() {
            spans.push(Span::styled(format!(" {}", self.status()), muted));
        }
        spans
    }

    pub(in crate::tui) fn rows(&self, now: i64) -> Vec<HarnessLimitsDetailRow> {
        let mut rows: Vec<_> = self
            .windows(now)
            .map(|(label, value, reset)| window_detail_row(label, &value, reset, now))
            .collect();
        if !self.status().is_empty() {
            rows.push(HarnessLimitsDetailRow::Text(format!("  {}", self.status())));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_limits_retain_last_sample_and_ignore_old_workers() {
        let mut limits = ClaudeLimits {
            pending: true,
            ..Default::default()
        };
        let sample = acp_adapter::claude::usage::limits(
            &serde_json::json!({"rate_limits":{"limits":[{"kind":"session","percent":22},{"kind":"weekly_all","percent":13}]}}),
        );
        limits.finish(0, Some(sample));
        limits.invalidate();
        limits.pending = true;
        limits.finish(0, Some(vec![]));
        limits.finish(1, None);
        assert_eq!(limits.status(), "stale");
        assert_eq!(
            limits
                .windows(0)
                .map(|(l, v, _)| (l, v.text))
                .collect::<Vec<_>>(),
            [("5h", "78%".into()), ("Weekly", "87%".into())]
        );
    }
}
