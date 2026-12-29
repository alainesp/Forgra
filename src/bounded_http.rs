use std::io::Read;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::blocking::{ClientBuilder, RequestBuilder};
use reqwest::header::{HeaderMap, RETRY_AFTER};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const DEFAULT_ATTEMPTS: usize = 3;
const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const DEFAULT_MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;
const DEFAULT_MAX_ERROR_BODY_BYTES: usize = 8 * 1024;
const DEFAULT_MAX_RETRY_AFTER: Duration = Duration::from_secs(30);
const ERROR_BODY_TRUNCATION_MARKER: &str = "[response body truncated";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpRetryPolicy {
    Idempotent,
    Mutation,
}

#[derive(Debug, Clone, Copy)]
struct BoundedHttpConfig {
    connect_timeout: Duration,
    read_timeout: Duration,
    request_timeout: Duration,
    attempts: usize,
    initial_backoff: Duration,
    max_response_bytes: usize,
    max_error_body_bytes: usize,
    max_retry_after: Duration,
}

impl Default for BoundedHttpConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            attempts: DEFAULT_ATTEMPTS,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_error_body_bytes: DEFAULT_MAX_ERROR_BODY_BYTES,
            max_retry_after: DEFAULT_MAX_RETRY_AFTER,
        }
    }
}

pub(crate) struct BoundedHttpResponse {
    pub text: String,
    pub headers: HeaderMap,
}

pub(crate) fn blocking_client_builder() -> ClientBuilder {
    blocking_client_builder_with_config(BoundedHttpConfig::default())
}

fn blocking_client_builder_with_config(config: BoundedHttpConfig) -> ClientBuilder {
    reqwest::blocking::Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
}

pub(crate) fn send_json<T, F>(
    build_request: F,
    label: &str,
    retry_policy: HttpRetryPolicy,
) -> Result<T>
where
    T: for<'de> serde::Deserialize<'de>,
    F: FnMut() -> RequestBuilder,
{
    let text = send_text(build_request, label, retry_policy)?;
    serde_json::from_str(&text).with_context(|| format!("parsing {label} response"))
}

pub(crate) fn send_text<F>(
    build_request: F,
    label: &str,
    retry_policy: HttpRetryPolicy,
) -> Result<String>
where
    F: FnMut() -> RequestBuilder,
{
    send_text_with_config(
        build_request,
        label,
        retry_policy,
        BoundedHttpConfig::default(),
    )
}

fn send_text_with_config<F>(
    build_request: F,
    label: &str,
    retry_policy: HttpRetryPolicy,
    config: BoundedHttpConfig,
) -> Result<String>
where
    F: FnMut() -> RequestBuilder,
{
    send_response_with_config(build_request, label, retry_policy, config)
        .map(|response| response.text)
}

pub(crate) fn send_response<F>(
    build_request: F,
    label: &str,
    retry_policy: HttpRetryPolicy,
) -> Result<BoundedHttpResponse>
where
    F: FnMut() -> RequestBuilder,
{
    send_response_with_config(
        build_request,
        label,
        retry_policy,
        BoundedHttpConfig::default(),
    )
}

fn send_response_with_config<F>(
    mut build_request: F,
    label: &str,
    retry_policy: HttpRetryPolicy,
    config: BoundedHttpConfig,
) -> Result<BoundedHttpResponse>
where
    F: FnMut() -> RequestBuilder,
{
    let attempts = config.attempts.max(1);
    let mut backoff = config.initial_backoff;
    for attempt in 1..=attempts {
        match send_response_once(build_request(), label, config) {
            Ok(response) => return Ok(response),
            Err(error) => {
                if retry_policy != HttpRetryPolicy::Idempotent || attempt == attempts {
                    return Err(error);
                }
                let Some(delay) = retry_delay(&error, &mut backoff) else {
                    return Err(error);
                };
                thread::sleep(delay);
            }
        }
    }
    unreachable!("attempt loop always returns")
}

fn send_response_once(
    request: RequestBuilder,
    label: &str,
    config: BoundedHttpConfig,
) -> Result<BoundedHttpResponse> {
    let deadline = Instant::now() + config.request_timeout;
    let (tx, rx) = mpsc::sync_channel(1);
    let worker_label = label.to_owned();
    thread::spawn(move || run_http_attempt_worker(request, worker_label, config, tx));

    let mut response_head = None;
    let mut body = Vec::new();
    let mut idle_deadline = None;
    let body_truncated = loop {
        let (wait, timeout_kind) = next_attempt_wait(Instant::now(), deadline, idle_deadline);
        if wait.is_zero() {
            return attempt_timeout_error(label, config, timeout_kind);
        }
        match rx.recv_timeout(wait) {
            Ok(Ok(HttpAttemptEvent::Head(head))) => {
                response_head = Some(head);
                idle_deadline = Some(Instant::now() + config.read_timeout);
            }
            Ok(Ok(HttpAttemptEvent::BodyChunk(chunk))) => {
                response_head
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("calling {label} failed"))?;
                body.extend_from_slice(&chunk);
                idle_deadline = Some(Instant::now() + config.read_timeout);
            }
            Ok(Ok(HttpAttemptEvent::Finished {
                body_truncated: truncated,
            })) => {
                break truncated;
            }
            Ok(Err(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => {
                return attempt_timeout_error(label, config, timeout_kind);
            }
            Err(RecvTimeoutError::Disconnected) => {
                bail!("calling {label} failed")
            }
        }
    };

    let response_head = response_head.ok_or_else(|| anyhow::anyhow!("calling {label} failed"))?;
    let text = String::from_utf8_lossy(&body).into_owned();
    if !response_head.status.is_success() {
        bail!(HttpStatusError {
            label: label.to_owned(),
            status: response_head.status,
            text,
            body_truncated,
            retry_after: response_head
                .headers
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| parse_retry_after(value, config.max_retry_after)),
        });
    }
    Ok(BoundedHttpResponse {
        text,
        headers: response_head.headers,
    })
}

enum HttpAttemptEvent {
    Head(HttpResponseHead),
    BodyChunk(Vec<u8>),
    Finished { body_truncated: bool },
}

#[derive(Debug)]
struct HttpResponseHead {
    status: StatusCode,
    content_length: Option<u64>,
    headers: HeaderMap,
}

impl HttpResponseHead {
    fn body_budget(&self, config: BoundedHttpConfig) -> usize {
        if self.status.is_success() {
            config.max_response_bytes
        } else {
            config.max_error_body_bytes
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum AttemptTimeoutKind {
    Request,
    ReadIdle,
}

fn run_http_attempt_worker(
    request: RequestBuilder,
    label: String,
    config: BoundedHttpConfig,
    tx: mpsc::SyncSender<Result<HttpAttemptEvent>>,
) {
    let mut response = match request.send() {
        Ok(response) => response,
        Err(error) => {
            let result: Result<HttpAttemptEvent> =
                Err(error).with_context(|| format!("calling {label}"));
            let _ = tx.send(result);
            return;
        }
    };

    let head = HttpResponseHead {
        status: response.status(),
        content_length: response.content_length(),
        headers: response.headers().clone(),
    };
    let status = head.status;
    let content_length = head.content_length;
    let budget = head.body_budget(config);
    if status.is_success()
        && content_length.is_some_and(|content_length| content_length > budget as u64)
    {
        let result: Result<HttpAttemptEvent> = Err(ResponseBodyTooLarge {
            label,
            limit: budget,
            actual: content_length,
        }
        .into());
        let _ = tx.send(result);
        return;
    }
    let truncate_non_success_from_length =
        !status.is_success() && content_length.is_some_and(|length| length > budget as u64);
    if tx.send(Ok(HttpAttemptEvent::Head(head))).is_err() {
        return;
    }

    let mut buffer = [0_u8; 8192];
    let mut body_read = 0usize;
    loop {
        if truncate_non_success_from_length && body_read >= budget {
            let _ = tx.send(Ok(HttpAttemptEvent::Finished {
                body_truncated: true,
            }));
            return;
        }
        if let Some(content_length) = content_length
            && body_read as u64 >= content_length
        {
            let _ = tx.send(Ok(HttpAttemptEvent::Finished {
                body_truncated: false,
            }));
            return;
        }
        let remaining = budget.saturating_sub(body_read);
        let read_limit = if truncate_non_success_from_length {
            remaining.min(buffer.len()).max(1)
        } else {
            remaining.saturating_add(1).min(buffer.len()).max(1)
        };
        match response.read(&mut buffer[..read_limit]) {
            Ok(0) => {
                let _ = tx.send(Ok(HttpAttemptEvent::Finished {
                    body_truncated: false,
                }));
                return;
            }
            Ok(read) => {
                let next_len = body_read.saturating_add(read);
                if next_len > budget {
                    if status.is_success() {
                        let result: Result<HttpAttemptEvent> = Err(ResponseBodyTooLarge {
                            label,
                            limit: budget,
                            actual: Some(next_len as u64),
                        }
                        .into());
                        let _ = tx.send(result);
                        return;
                    }
                    let remaining = budget.saturating_sub(body_read);
                    if remaining > 0
                        && tx
                            .send(Ok(HttpAttemptEvent::BodyChunk(
                                buffer[..remaining].to_vec(),
                            )))
                            .is_err()
                    {
                        return;
                    }
                    let _ = tx.send(Ok(HttpAttemptEvent::Finished {
                        body_truncated: true,
                    }));
                    return;
                }
                body_read = next_len;
                if tx
                    .send(Ok(HttpAttemptEvent::BodyChunk(buffer[..read].to_vec())))
                    .is_err()
                {
                    return;
                }
            }
            Err(error) => {
                let result: Result<HttpAttemptEvent> =
                    Err(error).with_context(|| format!("reading {label} response"));
                let _ = tx.send(result);
                return;
            }
        }
    }
}

fn next_attempt_wait(
    now: Instant,
    deadline: Instant,
    idle_deadline: Option<Instant>,
) -> (Duration, AttemptTimeoutKind) {
    let (timeout_at, kind) = match idle_deadline {
        Some(idle_deadline) if idle_deadline < deadline => {
            (idle_deadline, AttemptTimeoutKind::ReadIdle)
        }
        _ => (deadline, AttemptTimeoutKind::Request),
    };
    (timeout_at.saturating_duration_since(now), kind)
}

fn attempt_timeout_error<T>(
    label: &str,
    config: BoundedHttpConfig,
    timeout_kind: AttemptTimeoutKind,
) -> Result<T> {
    match timeout_kind {
        AttemptTimeoutKind::Request => bail!(RequestTimeout {
            label: label.to_owned(),
            timeout: config.request_timeout,
        }),
        AttemptTimeoutKind::ReadIdle => bail!(ReadIdleTimeout {
            label: label.to_owned(),
            timeout: config.read_timeout,
        }),
    }
}

fn retry_delay(error: &anyhow::Error, backoff: &mut Duration) -> Option<Duration> {
    if let Some(response) = error.downcast_ref::<HttpStatusError>() {
        if !matches!(
            response.status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
        ) && !response.status.is_server_error()
        {
            return None;
        }
        if let Some(delay) = response.retry_after {
            return Some(delay);
        }
    } else {
        let transient = error.is::<ReadIdleTimeout>()
            || error.is::<RequestTimeout>()
            || error
                .downcast_ref::<reqwest::Error>()
                .is_some_and(|error| error.is_connect() || error.is_timeout());
        if !transient {
            return None;
        }
    }

    let delay = *backoff;
    *backoff = delay.saturating_mul(2);
    Some(delay)
}

fn parse_retry_after(value: &str, max_retry_after: Duration) -> Option<Duration> {
    parse_retry_after_with_now(value, max_retry_after, SystemTime::now())
}

fn parse_retry_after_with_now(
    value: &str,
    max_retry_after: Duration,
    now: SystemTime,
) -> Option<Duration> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(seconds) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(seconds).min(max_retry_after));
    }
    let target = httpdate::parse_http_date(trimmed).ok()?;
    let delay = target.duration_since(now).ok()?;
    if delay.is_zero() {
        return None;
    }
    Some(delay.min(max_retry_after))
}

#[derive(Debug)]
struct HttpStatusError {
    label: String,
    status: StatusCode,
    text: String,
    body_truncated: bool,
    retry_after: Option<Duration>,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = self.text.trim();
        let truncated = if self.body_truncated {
            format!(
                " {ERROR_BODY_TRUNCATION_MARKER} after {} bytes]",
                self.text.len()
            )
        } else {
            String::new()
        };
        write!(
            f,
            "{} failed with {}: {}{}",
            self.label, self.status, text, truncated
        )
    }
}

impl std::error::Error for HttpStatusError {}

#[derive(Debug)]
struct ResponseBodyTooLarge {
    label: String,
    limit: usize,
    actual: Option<u64>,
}

impl std::fmt::Display for ResponseBodyTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.actual {
            Some(actual) => write!(
                f,
                "reading {} response exceeded {} byte limit ({} bytes reported)",
                self.label, self.limit, actual
            ),
            None => write!(
                f,
                "reading {} response exceeded {} byte limit",
                self.label, self.limit
            ),
        }
    }
}

impl std::error::Error for ResponseBodyTooLarge {}

#[derive(Debug)]
struct RequestTimeout {
    label: String,
    timeout: Duration,
}

impl std::fmt::Display for RequestTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "calling {} timed out after {} seconds",
            self.label,
            self.timeout.as_secs()
        )
    }
}

impl std::error::Error for RequestTimeout {}

#[derive(Debug)]
struct ReadIdleTimeout {
    label: String,
    timeout: Duration,
}

impl std::fmt::Display for ReadIdleTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "reading {} response timed out after {} seconds",
            self.label,
            self.timeout.as_secs()
        )
    }
}

impl std::error::Error for ReadIdleTimeout {}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::thread;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    struct TestResponse {
        ok: bool,
    }

    #[test]
    fn stalled_read_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
                .unwrap();
            thread::sleep(Duration::from_millis(500));
        });

        let config = test_http_config();
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let error = send_text_with_config(
            || client.get(&url),
            "test stalled read",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("reading test stalled read response"));
    }

    #[test]
    fn stalled_before_headers_uses_request_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            thread::sleep(Duration::from_millis(500));
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });

        let config = BoundedHttpConfig {
            connect_timeout: Duration::from_millis(100),
            read_timeout: Duration::from_millis(500),
            request_timeout: Duration::from_millis(150),
            attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_error_body_bytes: DEFAULT_MAX_ERROR_BODY_BYTES,
            max_retry_after: DEFAULT_MAX_RETRY_AFTER,
        };
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let started = Instant::now();
        let error = send_text_with_config(
            || client.get(&url),
            "test pre-header stall",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap_err();
        let elapsed = started.elapsed();

        assert!(format!("{error:#}").contains("calling test pre-header stall timed out"));
        assert!(
            elapsed < config.read_timeout,
            "pre-header stall elapsed {elapsed:?}, expected less than read timeout {:?}",
            config.read_timeout
        );
    }

    #[test]
    fn read_idle_timeout_resets_after_body_chunks() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n")
                .unwrap();
            for chunk in [b"{\"ok\"".as_slice(), b":", b"true", b"}"] {
                stream.write_all(chunk).unwrap();
                thread::sleep(Duration::from_millis(100));
            }
        });

        let config = BoundedHttpConfig {
            connect_timeout: Duration::from_millis(100),
            read_timeout: Duration::from_millis(250),
            request_timeout: Duration::from_secs(1),
            attempts: 1,
            initial_backoff: Duration::from_millis(1),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_error_body_bytes: DEFAULT_MAX_ERROR_BODY_BYTES,
            max_retry_after: DEFAULT_MAX_RETRY_AFTER,
        };
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let started = Instant::now();
        let text = send_text_with_config(
            || client.get(&url),
            "test chunked read",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap();

        assert_eq!(text, "{\"ok\":true}");
        assert!(started.elapsed() > config.read_timeout);
    }

    #[test]
    fn content_length_larger_than_budget_fails_before_body_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n")
                .unwrap();
            thread::sleep(Duration::from_millis(250));
        });

        let config = BoundedHttpConfig {
            max_response_bytes: 3,
            ..test_http_config()
        };
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let started = Instant::now();
        let error = send_text_with_config(
            || client.get(&url),
            "test oversized content length",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("exceeded 3 byte limit"));
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "Content-Length precheck waited for body"
        );
    }

    #[test]
    fn streaming_body_without_content_length_fails_at_read_cutoff() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabcd")
                .unwrap();
        });

        let config = BoundedHttpConfig {
            max_response_bytes: 3,
            ..test_http_config()
        };
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let error = send_text_with_config(
            || client.get(&url),
            "test oversized stream",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("exceeded 3 byte limit"));
    }

    #[test]
    fn large_error_bodies_are_truncated_in_error_message() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream
                .write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello world",
                )
                .unwrap();
        });

        let config = BoundedHttpConfig {
            max_error_body_bytes: 5,
            ..test_http_config()
        };
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let error = send_text_with_config(
            || client.get(&url),
            "test oversized error",
            HttpRetryPolicy::Mutation,
            config,
        )
        .unwrap_err();
        let error = format!("{error:#}");

        assert!(error.contains("hello"));
        assert!(!error.contains("world"));
        assert!(error.contains("response body truncated after 5 bytes"));
    }

    #[test]
    fn idempotent_transient_failure_retries_then_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = Arc::clone(&attempts);
        thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                read_request(&mut stream);
                let attempt = server_attempts.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    stream
                        .write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\nConnection: close\r\n\r\nretry",
                        )
                        .unwrap();
                } else {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}")
                        .unwrap();
                }
            }
        });

        let config = test_http_config();
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let response: TestResponse = send_json(
            || client.get(&url),
            "test retry",
            HttpRetryPolicy::Idempotent,
        )
        .unwrap();

        assert!(response.ok);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn retry_after_delays_idempotent_429_retry_then_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = Arc::clone(&attempts);
        thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                read_request(&mut stream);
                let attempt = server_attempts.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    stream
                        .write_all(
                            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 5\r\nConnection: close\r\n\r\nretry",
                        )
                        .unwrap();
                } else {
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .unwrap();
                }
            }
        });

        let config = BoundedHttpConfig {
            attempts: 2,
            initial_backoff: Duration::from_millis(1),
            max_retry_after: Duration::from_millis(25),
            ..test_http_config()
        };
        let client = blocking_client_builder_with_config(config).build().unwrap();
        let started = Instant::now();
        let text = send_text_with_config(
            || client.get(&url),
            "test retry after",
            HttpRetryPolicy::Idempotent,
            config,
        )
        .unwrap();

        assert_eq!(text, "ok");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert!(started.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn retry_after_applies_only_to_retryable_statuses_and_preserves_backoff() {
        let delay = Duration::from_secs(7);
        let mut backoff = DEFAULT_INITIAL_BACKOFF;
        let error = |status, retry_after| {
            anyhow::Error::new(HttpStatusError {
                label: "test".to_owned(),
                status,
                text: String::new(),
                body_truncated: false,
                retry_after,
            })
        };
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let response = error(status, Some(delay));
            assert_eq!(
                retry_delay(&response, &mut backoff),
                Some(delay),
                "{status}"
            );
        }
        let invalid = error(StatusCode::BAD_REQUEST, Some(delay));
        assert_eq!(retry_delay(&invalid, &mut backoff), None);
        let fallback = error(StatusCode::SERVICE_UNAVAILABLE, None);
        assert_eq!(
            retry_delay(&fallback, &mut backoff),
            Some(DEFAULT_INITIAL_BACKOFF)
        );
        assert_eq!(backoff, DEFAULT_INITIAL_BACKOFF * 2);
    }

    #[test]
    fn retry_after_http_date_parses_future_date() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(784_111_776);

        for value in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(
                parse_retry_after_with_now(value, Duration::from_secs(30), now),
                Some(Duration::from_secs(1)),
                "failed to parse {value}",
            );
        }

        assert_eq!(
            parse_retry_after_with_now(
                "Sun, 06 Nov 1994 08:49:35 GMT",
                Duration::from_secs(30),
                now,
            ),
            None
        );
        assert_eq!(
            parse_retry_after_with_now(
                "Sun, 06 Nov 1994 08:49:36 GMT",
                Duration::from_secs(30),
                now,
            ),
            None
        );
        assert_eq!(
            parse_retry_after_with_now(
                "Mon, 06 Nov 1994 08:49:37 GMT",
                Duration::from_secs(30),
                now,
            ),
            None
        );
    }

    #[test]
    fn mutation_is_not_retried_on_server_error_or_rate_limit() {
        let config = test_http_config();
        let client = blocking_client_builder_with_config(config)
            .no_proxy()
            .build()
            .unwrap();
        for status in [
            "500 Internal Server Error",
            "429 Too Many Requests\r\nRetry-After: 1",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = thread::spawn(move || {
                listener.set_nonblocking(true).unwrap();
                let timeout = Duration::from_secs(2);
                let deadline = Instant::now() + timeout;
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "no POST received for {status}");
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("accept failed for {status}: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(timeout)).unwrap();
                stream.set_write_timeout(Some(timeout)).unwrap();
                read_request(&mut stream);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 5\r\nConnection: close\r\n\r\nretry"
                );
                stream.write_all(response.as_bytes()).unwrap();
            });

            let mut attempts = 0;
            let error = send_text_with_config(
                || {
                    attempts += 1;
                    client.post(&url)
                },
                "test create",
                HttpRetryPolicy::Mutation,
                config,
            )
            .unwrap_err();
            server.join().unwrap();
            assert_eq!(attempts, 1, "{status}");
            let response = error
                .downcast_ref::<HttpStatusError>()
                .unwrap_or_else(|| panic!("{status}: {error:#}"));
            assert_eq!(response.label, "test create", "{status}");
            assert!(status.starts_with(response.status.as_str()), "{status}");
        }
    }

    fn test_http_config() -> BoundedHttpConfig {
        BoundedHttpConfig {
            connect_timeout: Duration::from_millis(100),
            read_timeout: Duration::from_millis(100),
            request_timeout: Duration::from_millis(200),
            attempts: 2,
            initial_backoff: Duration::from_millis(1),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_error_body_bytes: DEFAULT_MAX_ERROR_BODY_BYTES,
            max_retry_after: DEFAULT_MAX_RETRY_AFTER,
        }
    }

    fn read_request(stream: &mut std::net::TcpStream) {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            if stream.read(&mut buffer).unwrap() == 0 {
                break;
            }
            request.push(buffer[0]);
        }
    }
}
