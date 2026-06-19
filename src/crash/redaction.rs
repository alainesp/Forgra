use std::env;
use std::fmt;

use camino::{Utf8Path, Utf8PathBuf};
use tracing::{Event, Subscriber};
use tracing_subscriber::fmt::FmtContext;
use tracing_subscriber::fmt::format::{FormatEvent, FormatFields, Writer};
use tracing_subscriber::registry::LookupSpan;

use crate::log_redaction::redact_secrets;

#[derive(Debug, Clone)]
pub(crate) struct RedactionContext {
    pub(crate) base_dir: Utf8PathBuf,
    pub(crate) home_dir: Option<Utf8PathBuf>,
}

impl RedactionContext {
    pub(crate) fn new(base_dir: Utf8PathBuf) -> Self {
        Self {
            base_dir,
            home_dir: home_dir(),
        }
    }

    pub(crate) fn redact_text(&self, text: &str) -> String {
        let mut redacted = redact_secrets(text);
        redacted = replace_path_variants(&redacted, &self.base_dir, ".");
        if let Some(home) = &self.home_dir {
            redacted = replace_path_variants(&redacted, home, "~");
        }
        redacted
    }

    pub(crate) fn redact_path(&self, path: &Utf8Path) -> String {
        if let Ok(relative) = path.strip_prefix(&self.base_dir) {
            if relative.as_str().is_empty() {
                return ".".to_owned();
            }
            return relative.as_str().replace('\\', "/");
        }
        if let Some(home) = &self.home_dir
            && let Ok(relative) = path.strip_prefix(home)
        {
            if relative.as_str().is_empty() {
                return "~".to_owned();
            }
            return format!("~/{}", relative.as_str().replace('\\', "/"));
        }
        path.as_str().to_owned()
    }
}

pub(crate) struct RedactingEventFormat<E> {
    pub(crate) inner: E,
    pub(crate) redactor: RedactionContext,
}

impl<S, N, E> FormatEvent<S, N> for RedactingEventFormat<E>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
    E: FormatEvent<S, N>,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut rendered = String::new();
        self.inner
            .format_event(ctx, Writer::new(&mut rendered), event)?;
        writer.write_str(&self.redactor.redact_text(&rendered))
    }
}

fn replace_path_variants(text: &str, path: &Utf8Path, replacement: &str) -> String {
    let mut redacted = text.replace(path.as_str(), replacement);
    let forward = path.as_str().replace('\\', "/");
    if forward != path.as_str() {
        redacted = redacted.replace(&forward, replacement);
    }
    redacted
}

fn home_dir() -> Option<Utf8PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .and_then(|value| Utf8PathBuf::from_os_string(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor(base_dir: &str, home_dir: Option<&str>) -> RedactionContext {
        RedactionContext {
            base_dir: Utf8PathBuf::from(base_dir),
            home_dir: home_dir.map(Utf8PathBuf::from),
        }
    }

    #[test]
    fn redact_path_formats_base_and_home_paths() {
        let redactor = redactor("/home/alice/repo", Some("/home/alice"));

        assert_eq!(redactor.redact_path(Utf8Path::new("/home/alice/repo")), ".");
        assert_eq!(
            redactor.redact_path(Utf8Path::new("/home/alice/repo/src/main.rs")),
            "src/main.rs"
        );
        assert_eq!(redactor.redact_path(Utf8Path::new("/home/alice")), "~");
        assert_eq!(
            redactor.redact_path(Utf8Path::new("/home/alice/.config/settings.json")),
            "~/.config/settings.json"
        );
    }

    #[test]
    fn base_redaction_takes_precedence_over_home_redaction() {
        let redactor = redactor("/home/alice/repo", Some("/home/alice"));

        assert_eq!(
            redactor.redact_path(Utf8Path::new("/home/alice/repo/src/main.rs")),
            "src/main.rs"
        );
        assert_eq!(
            redactor.redact_text("/home/alice/repo/src/main.rs /home/alice/.config/settings.json"),
            "./src/main.rs ~/.config/settings.json"
        );
    }

    #[test]
    fn redact_text_replaces_native_and_forward_slash_variants() {
        let redactor = redactor(r"C:\Users\alice\repo", Some(r"C:\Users\alice"));

        assert_eq!(
            redactor.redact_text(
                r"C:\Users\alice\repo\src C:/Users/alice/repo/src C:\Users\alice\.config C:/Users/alice/.config"
            ),
            r".\src ./src ~\.config ~/.config"
        );
    }

    #[test]
    fn external_paths_remain_unchanged() {
        let redactor = redactor("/home/alice/repo", Some("/home/alice"));

        assert_eq!(
            redactor.redact_path(Utf8Path::new("/opt/shared/file.txt")),
            "/opt/shared/file.txt"
        );
        assert_eq!(
            redactor.redact_text("external: /opt/shared/file.txt"),
            "external: /opt/shared/file.txt"
        );
    }

    #[test]
    fn absent_home_only_redacts_base_paths() {
        let redactor = redactor("/workspace/repo", None);

        assert_eq!(
            redactor.redact_text("/workspace/repo/src /home/alice/.config"),
            "./src /home/alice/.config"
        );
        assert_eq!(
            redactor.redact_path(Utf8Path::new("/home/alice/.config")),
            "/home/alice/.config"
        );
    }

    #[test]
    fn secrets_are_redacted_before_paths() {
        let redactor = redactor("/workspace/repo", None);

        assert_eq!(
            redactor.redact_text("TOKEN=/workspace/repo/private /workspace/repo/public"),
            "TOKEN=[REDACTED] ./public"
        );
    }

    #[test]
    fn path_and_text_redaction_intentionally_format_base_descendants_differently() {
        let redactor = redactor("/workspace/repo", None);

        assert_eq!(
            redactor.redact_path(Utf8Path::new("/workspace/repo/src/main.rs")),
            "src/main.rs"
        );
        assert_eq!(
            redactor.redact_text("/workspace/repo/src/main.rs"),
            "./src/main.rs"
        );
    }
}
