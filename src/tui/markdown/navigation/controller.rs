#[cfg(test)]
use crate::tui::guarded_fs as fs;
use std::collections::HashMap;
#[cfg(not(test))]
use std::fs;

use anyhow::{Context, Result, anyhow, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use url::Url;
use uuid::Uuid;

use crate::path_containment::ContainmentRoots;
use crate::tui::image_history::display::OriginalRef;

use super::launch;
use super::resolve;

pub(in crate::tui) use super::launch::{Action, Request};
#[allow(unused_imports)]
pub(in crate::tui) use super::resolve::ImageScope;
pub(in crate::tui) use super::resolve::{ChatLinkOrigin, ResolveContext, Scope, Target};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum LinkSurface {
    Chat,
    Document,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct LinkHit {
    pub(in crate::tui) surface: LinkSurface,
    pub(in crate::tui) origin: u64,
    pub(in crate::tui) destination: String,
    pub(in crate::tui) anchor_row: Option<usize>,
    pub(in crate::tui) task: Option<(Uuid, String)>,
}

#[derive(Debug, Clone)]
pub(in crate::tui) enum LinkNavigationCommand {
    OpenLocalFile {
        target: Target,
        line: Option<usize>,
        end: Option<usize>,
        anchor: String,
        allow_reveal_fallback: bool,
    },
    OpenDocumentSnapshot {
        line: Option<usize>,
        end: Option<usize>,
        anchor: String,
    },
    ScrollToAnchor {
        row: usize,
    },
    OpenExternalUrl(String),
    LaunchBackground {
        request: Request,
        target: Option<Target>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum LinkNavigationOutcome {
    Status(String),
    Error(String),
    CurrentImageChanged(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalDestination {
    pub(super) path: Utf8PathBuf,
    pub(super) anchor: String,
    pub(super) line: Option<usize>,
    pub(super) end: Option<usize>,
}

pub(super) fn parse_local_destination(dest: &str) -> Result<LocalDestination> {
    let (raw, fragment) = dest.split_once('#').unwrap_or((dest, ""));
    let decoded = resolve::decoded_local_path(raw)?;
    let anchor = resolve::decode(fragment)?;
    let drive = decoded.as_bytes().get(1) == Some(&b':');
    let (path, line, end) = crate::tui::markdown::reference::location(&decoded, &anchor)?;
    ensure!(
        !(path[if drive { 2 } else { 0 }..].contains(':')
            || line.is_some()
                && matches!(
                    path.to_ascii_lowercase().as_str(),
                    "javascript"
                        | "data"
                        | "mailto"
                        | "tel"
                        | "sms"
                        | "urn"
                        | "http"
                        | "https"
                        | "file"
                )),
        "Unsupported link scheme or location"
    );
    let path = Utf8PathBuf::from(path);
    ensure!(
        !path.as_str().is_empty() || !anchor.is_empty(),
        "Empty link"
    );
    Ok(LocalDestination {
        path,
        line: line.map(str::parse).transpose()?,
        anchor,
        end,
    })
}

pub(in crate::tui) fn parse_external_web_url(raw: &str) -> Result<String> {
    ensure!(!raw.contains(char::is_control), "Invalid link character");
    let Some((scheme, tail)) = raw.split_once(':') else {
        bail!("Invalid web link");
    };
    ensure!(
        matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") && tail.starts_with("//"),
        "Invalid web link"
    );
    let url = Url::parse(raw)?;
    ensure!(url.host().is_some(), "Invalid web link");
    Ok(url.into())
}

pub(in crate::tui) fn heading(lines: &[String], anchor: &str) -> Option<usize> {
    headings(lines).get(anchor).copied()
}

pub(in crate::tui) fn headings(lines: &[String]) -> HashMap<String, usize> {
    let text = lines.join("\n");
    let mut title = String::new();
    let mut slugs = HashMap::new();
    let mut suffixes = HashMap::new();
    let mut line = 0;
    let mut offset = 0;
    for (event, range) in
        Parser::new_ext(&text, Options::ENABLE_HEADING_ATTRIBUTES).into_offset_iter()
    {
        match event {
            Event::Start(Tag::Heading { id, .. }) => {
                line += text[offset..range.start]
                    .bytes()
                    .filter(|b| *b == b'\n')
                    .count();
                offset = range.start;
                if let Some(id) = id {
                    slugs.entry(id.to_string()).or_insert(line);
                }
                title.clear();
            }
            Event::Text(t) | Event::Code(t) => title.push_str(&t),
            Event::End(TagEnd::Heading(_)) => {
                let slug = title
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
                    .collect::<String>()
                    .replace(' ', "-");
                let mut unique = slug.clone();
                while slugs.contains_key(&unique) {
                    let suffix = suffixes.entry(slug.clone()).or_insert(0usize);
                    *suffix += 1;
                    unique = format!("{slug}-{suffix}");
                }
                slugs.insert(unique, line);
            }
            _ => {}
        }
    }
    slugs
}

pub(in crate::tui) fn plan_external_url(raw_url: &str) -> Result<LinkNavigationCommand> {
    let url = parse_external_web_url(raw_url)?;
    Ok(LinkNavigationCommand::OpenExternalUrl(url))
}

pub(in crate::tui) fn plan_navigation(
    hit: &LinkHit,
    ctx: &ResolveContext<'_>,
    can_open_document_snapshot: bool,
) -> Result<LinkNavigationCommand> {
    ensure!(
        !hit.destination.contains(char::is_control),
        "Invalid link character"
    );
    if let Some((scheme, _)) = hit.destination.split_once(':')
        && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
    {
        return plan_external_url(&hit.destination);
    }
    let LocalDestination {
        path,
        anchor,
        line,
        end,
    } = parse_local_destination(&hit.destination)?;
    if path.as_str().is_empty() {
        if can_open_document_snapshot {
            return Ok(LinkNavigationCommand::OpenDocumentSnapshot { line, end, anchor });
        }
        let row = hit
            .anchor_row
            .ok_or_else(|| anyhow!("Heading unavailable"))?;
        return Ok(LinkNavigationCommand::ScrollToAnchor { row });
    }
    let target = resolve::resolve_link(ctx, &path)?;
    match launch::select(&target, line, &anchor)? {
        Action::External(request) => Ok(LinkNavigationCommand::LaunchBackground {
            request,
            target: Some(target),
        }),
        Action::Preview => {
            let allow_reveal_fallback = anchor.is_empty() && !target.privileged;
            Ok(LinkNavigationCommand::OpenLocalFile {
                target,
                line: None,
                end,
                anchor,
                allow_reveal_fallback,
            })
        }
        Action::Source(n) => Ok(LinkNavigationCommand::OpenLocalFile {
            target,
            line: Some(n),
            end,
            anchor,
            allow_reveal_fallback: false,
        }),
    }
}

pub(in crate::tui) fn reveal_fallback_command(target: Target) -> Result<LinkNavigationCommand> {
    let request = launch::reveal(&target)?;
    Ok(LinkNavigationCommand::LaunchBackground {
        request,
        target: Some(target),
    })
}

pub(in crate::tui) fn verify_backlog_attachment(
    state_dir: &Utf8Path,
    item_id: Uuid,
    path: &Utf8Path,
) -> Result<Utf8PathBuf> {
    let forgra_root = crate::artifacts::forgra_root(state_dir);
    let root = crate::tui::backlog::backlog_attachment_dir(state_dir, item_id);
    let root_meta = fs::symlink_metadata(&root)
        .with_context(|| format!("reading backlog attachment directory {root}"))?;
    ensure!(
        !crate::path_containment::redirected(&root_meta),
        "redirected backlog attachment directory"
    );
    let forgra_roots =
        ContainmentRoots::from_existing_dirs([(forgra_root.as_path(), "forgra root")])?;
    let canonical_root =
        forgra_roots.resolve_existing_dir(&root, "backlog attachment directory")?;
    let roots =
        ContainmentRoots::from_existing_dirs([(canonical_root.as_path(), "backlog attachments")])?;
    let normalized = crate::path_containment::normalize_untrusted_path_allowing_absolute(path)
        .with_context(|| format!("invalid backlog attachment path: {path}"))?;
    let candidate = if normalized.is_absolute() {
        normalized
    } else {
        root.join(normalized)
    };
    let meta = fs::symlink_metadata(&candidate)
        .with_context(|| format!("reading backlog attachment {candidate}"))?;
    ensure!(
        !crate::path_containment::redirected(&meta),
        "redirected backlog attachment"
    );
    let canonical = roots.resolve_existing_file(&root, path, "backlog attachment")?;
    let extension = canonical
        .extension()
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(
            extension.as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "avif"
                | "ico"
                | "tif"
                | "tiff"
                | "heic"
                | "heif"
        ),
        "unsupported attachment type"
    );
    ensure!(
        !launch::unsafe_format(&canonical)?,
        "unsafe attachment format"
    );
    Ok(canonical)
}

pub(in crate::tui) fn launch_background(
    request: Request,
    target: Option<Target>,
    open: impl Fn(&Request) -> Result<()> + Send + 'static,
    on_outcome: impl FnOnce(LinkNavigationOutcome) + Send + 'static,
) -> Result<()> {
    launch::background(request, target, open, move |result| {
        let outcome = match result {
            Err(error) => LinkNavigationOutcome::Error(format!("Cannot open link: {error:#}")),
            Ok(Some(status)) => LinkNavigationOutcome::Status(status),
            Ok(None) => return,
        };
        on_outcome(outcome);
    })
}

pub(in crate::tui) fn launch_registered_image(
    source: OriginalRef,
    expected: Option<String>,
    open: impl Fn(&Request) -> Result<()> + Send + 'static,
    on_outcome: impl FnOnce(LinkNavigationOutcome) + Send + 'static,
) -> Result<()> {
    std::thread::Builder::new()
        .name("forgra-image-viewer".into())
        .spawn(move || {
            let outcome = match source.viewer_path(expected.as_deref()) {
                Ok(Some(path)) => match open(&Request::Registered(path)) {
                    Ok(()) => return,
                    Err(error) => {
                        LinkNavigationOutcome::Error(format!("Cannot open image: {error}"))
                    }
                },
                Ok(None) => LinkNavigationOutcome::CurrentImageChanged(None),
                Err(error) if source.current_file() => {
                    LinkNavigationOutcome::CurrentImageChanged(Some(error.to_string()))
                }
                Err(error) => LinkNavigationOutcome::Status(format!("Image unavailable: {error}")),
            };
            on_outcome(outcome);
        })?;
    Ok(())
}

pub(in crate::tui) fn launch_backlog_attachment(
    state_dir: Utf8PathBuf,
    item_id: Uuid,
    path: Utf8PathBuf,
    open: impl Fn(&Request) -> Result<()> + Send + 'static,
    on_outcome: impl FnOnce(LinkNavigationOutcome) + Send + 'static,
) -> Result<()> {
    std::thread::Builder::new()
        .name("forgra-link".into())
        .spawn(move || {
            let outcome = match verify_backlog_attachment(&state_dir, item_id, &path) {
                Err(error) => LinkNavigationOutcome::Error(format!("Cannot open image: {error:#}")),
                Ok(canonical) => match open(&Request::Registered(canonical)) {
                    Ok(()) => return,
                    Err(error) => {
                        LinkNavigationOutcome::Error(format!("Cannot open image: {error:#}"))
                    }
                },
            };
            on_outcome(outcome);
        })?;
    Ok(())
}

pub(in crate::tui) fn system_open(request: &Request) -> Result<()> {
    launch::system(request)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    use anyhow::bail;
    use camino::{Utf8Path, Utf8PathBuf};
    use uuid::Uuid;

    use super::{
        LinkHit, LinkNavigationCommand, LinkNavigationOutcome, LinkSurface, Request,
        ResolveContext, heading, headings, launch_background, launch_backlog_attachment,
        launch_registered_image, parse_local_destination, plan_external_url, plan_navigation,
        reveal_fallback_command, verify_backlog_attachment,
    };
    use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata};
    use crate::tui::backlog::backlog_attachment_dir;
    use crate::tui::guarded_fs as fs;
    use crate::tui::image_history::display::OriginalRef;
    use crate::tui::tasks::canonical_file_manager_dir;

    fn sample_hit(destination: &str, anchor_row: Option<usize>) -> LinkHit {
        LinkHit {
            surface: LinkSurface::Other,
            origin: 7,
            destination: destination.to_owned(),
            anchor_row,
            task: None,
        }
    }

    fn root_context(root: &Utf8Path) -> ResolveContext<'_> {
        ResolveContext {
            workspace: root,
            checkout: root,
            base_dir: root,
            document: None,
            link_scope: None,
            chat: None,
            task: None,
        }
    }

    #[test]
    fn plan_external_url_validates_without_io() {
        let _guard = crate::tui::guarded_fs::forbid_io();
        assert!(matches!(
            plan_external_url("https://example.org/docs?q=1#top").unwrap(),
            LinkNavigationCommand::OpenExternalUrl(url) if url == "https://example.org/docs?q=1#top"
        ));
        assert!(matches!(
            plan_external_url("HTTP://example.com").unwrap(),
            LinkNavigationCommand::OpenExternalUrl(url) if url == "http://example.com/"
        ));
        for bad in [
            "",
            "https://example.com/\nfoo",
            "https:example.com/path",
            "https://",
            "ftp://example.com/file",
            "javascript:alert(1)",
        ] {
            assert!(plan_external_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plan_navigation_external_and_fragments_without_io() {
        let _guard = crate::tui::guarded_fs::forbid_io();
        let dummy_root = Utf8Path::new("nonexistent-root");
        let ctx = root_context(dummy_root);

        let web =
            plan_navigation(&sample_hit("https://example.com/docs", None), &ctx, false).unwrap();
        assert!(matches!(
            web,
            LinkNavigationCommand::OpenExternalUrl(url) if url == "https://example.com/docs"
        ));

        let snapshot = plan_navigation(&sample_hit("#overview", None), &ctx, true).unwrap();
        assert!(matches!(
            snapshot,
            LinkNavigationCommand::OpenDocumentSnapshot {
                line: None,
                end: None,
                ref anchor
            } if anchor == "overview"
        ));

        let snapshot_lines = plan_navigation(&sample_hit("#L4-L8", None), &ctx, true).unwrap();
        assert!(matches!(
            snapshot_lines,
            LinkNavigationCommand::OpenDocumentSnapshot {
                line: Some(4),
                end: Some(8),
                ref anchor
            } if anchor == "L4-L8"
        ));

        let scroll = plan_navigation(&sample_hit("#overview", Some(19)), &ctx, false).unwrap();
        assert!(matches!(
            scroll,
            LinkNavigationCommand::ScrollToAnchor { row: 19 }
        ));

        let missing = plan_navigation(&sample_hit("#overview", None), &ctx, false).unwrap_err();
        assert!(
            missing.to_string().contains("Heading unavailable"),
            "{missing:#}"
        );

        let ctrl = plan_navigation(&sample_hit("docs/a.md\n", None), &ctx, false).unwrap_err();
        assert!(
            ctrl.to_string().contains("Invalid link character"),
            "{ctrl:#}"
        );
    }

    #[test]
    fn plan_navigation_local_files_binaries_html_and_reveal_fallback() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let docs = root.join("docs");
        let src = root.join("src");
        let sub = root.join("sub");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::write(docs.join("guide.md"), "# Intro\nBody\n").unwrap();
        fs::write(src.join("lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        fs::write(root.join("archive.zip"), b"PK\0\0").unwrap();
        fs::write(root.join("page.html"), b"<html><body>hi</body></html>").unwrap();
        fs::write(root.join("fake.png"), b"MZ\x90\x00not-an-image").unwrap();
        fs::write(root.join("blob.bin"), b"\x00\x01\x02\x03").unwrap();

        let ctx = root_context(&root);
        let canonical_root = canonical_file_manager_dir(&root).unwrap();

        let md = plan_navigation(&sample_hit("docs/guide.md", None), &ctx, false).unwrap();
        assert!(matches!(
            md,
            LinkNavigationCommand::OpenLocalFile {
                line: None,
                end: None,
                ref anchor,
                allow_reveal_fallback: true,
                ..
            } if anchor.is_empty()
        ));

        let md_anchor =
            plan_navigation(&sample_hit("docs/guide.md#intro", None), &ctx, false).unwrap();
        assert!(matches!(
            md_anchor,
            LinkNavigationCommand::OpenLocalFile {
                line: None,
                end: None,
                ref anchor,
                allow_reveal_fallback: false,
                ..
            } if anchor == "intro"
        ));

        let source = plan_navigation(&sample_hit("src/lib.rs#L1-L2", None), &ctx, false).unwrap();
        assert!(matches!(
            source,
            LinkNavigationCommand::OpenLocalFile {
                line: Some(1),
                end: Some(2),
                ref anchor,
                allow_reveal_fallback: false,
                ..
            } if anchor == "L1-L2"
        ));

        let dir = plan_navigation(&sample_hit("sub", None), &ctx, false).unwrap();
        assert!(matches!(
            dir,
            LinkNavigationCommand::LaunchBackground {
                request: Request::Directory(ref path),
                target: Some(_),
            } if path == &canonical_file_manager_dir(&sub).unwrap()
        ));

        let zip = plan_navigation(&sample_hit("archive.zip", None), &ctx, false).unwrap();
        assert!(matches!(
            zip,
            LinkNavigationCommand::LaunchBackground {
                request: Request::Registered(ref path),
                target: Some(_),
            } if path == &canonical_root.join("archive.zip")
        ));

        let html = plan_navigation(&sample_hit("page.html#top%251", None), &ctx, false).unwrap();
        assert!(matches!(
            html,
            LinkNavigationCommand::LaunchBackground {
                request: Request::Html(ref url),
                target: Some(_),
            } if url.ends_with("#top%251")
        ));

        let fake_png = plan_navigation(&sample_hit("fake.png", None), &ctx, false).unwrap();
        assert!(matches!(
            fake_png,
            LinkNavigationCommand::LaunchBackground {
                request: Request::Reveal(ref dir),
                target: Some(_),
            } if dir == &canonical_root
        ));

        let blob = plan_navigation(&sample_hit("blob.bin", None), &ctx, false).unwrap();
        let LinkNavigationCommand::OpenLocalFile {
            target,
            allow_reveal_fallback: true,
            ..
        } = blob
        else {
            panic!("expected OpenLocalFile with allow_reveal_fallback");
        };
        let reveal_cmd = reveal_fallback_command(target).unwrap();
        assert!(matches!(
            reveal_cmd,
            LinkNavigationCommand::LaunchBackground {
                request: Request::Reveal(ref dir),
                target: Some(_),
            } if dir == &canonical_root
        ));
    }

    #[test]
    fn parse_local_destination_and_headings() {
        for bad in [
            "javascript:alert(1)",
            "file://server/a",
            "file:////server/share",
            "%5C%5Cserver%5Cshare",
            "file:///%FF",
            "main.rs:2:0",
            "main.rs#L3-L2",
            "main.rs:2#L3",
            "C:foo",
            "a.md#L0",
            "a%GG",
            "a%00",
            "a.md#L1-L0",
            "a.md:9999999999999999999999999",
        ] {
            assert!(parse_local_destination(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_local_destination("src/main.rs:32:2").unwrap().line,
            Some(32)
        );
        let encoded = parse_local_destination("docs/a%2523%23b.md#topic%2520").unwrap();
        assert_eq!(encoded.path, Utf8Path::new("docs/a%23#b.md"));
        assert_eq!(encoded.anchor, "topic%20");
        #[cfg(windows)]
        for raw in [
            r"C:\docs\a.md:2",
            "C:/docs/a.md#l2",
            "file:///C:/docs/a.md#L2",
        ] {
            let link = parse_local_destination(raw).unwrap();
            assert_eq!(link.path, Utf8Path::new("C:/docs/a.md"));
            assert_eq!(link.line, Some(2));
        }
        #[cfg(windows)]
        {
            for (raw, path, line) in [
                ("/C:/docs/a.md#L2", "C:/docs/a.md", Some(2)),
                ("/c:/docs/a.md:2", "c:/docs/a.md", Some(2)),
                ("/C:/docs/a%20b.md", "C:/docs/a b.md", None),
            ] {
                let link = parse_local_destination(raw).unwrap();
                assert_eq!(link.path, Utf8Path::new(path), "{raw}");
                assert_eq!(link.line, line, "{raw}");
            }
            for raw in [
                "/etc/passwd",
                "/ui-diff/a.png",
                "/C:relative.md",
                r"\C:\docs\a.md",
                r"/C:\docs\a.md",
                "%2FC:/docs/a.md",
                "/C%3A/docs/a.md",
                "/%43:/docs/a.md",
                "/C:%2Fdocs/a.md",
                "//C:/docs/a.md",
                "/C:/docs/a.md:ads",
            ] {
                assert!(parse_local_destination(raw).is_err(), "{raw}");
            }
        }
        #[cfg(unix)]
        {
            assert!(!super::resolve::is_rooted_windows_drive_path(
                "/C:/docs/a.md"
            ));
            assert_eq!(
                super::resolve::decoded_local_path("/C:/docs/a.md").unwrap(),
                "/C:/docs/a.md"
            );
        }
        assert_eq!(
            heading(&["# Title".into(), "## Title".into()], "title-1"),
            Some(1)
        );
        let mut repeated = vec!["# Title".to_owned(); 1000];
        repeated[1] = "# Other {#title-1}".into();
        let rows = headings(&repeated);
        assert_eq!(rows["title-1"], 1);
        assert_eq!(rows["title-2"], 2);
        assert_eq!(rows["title-999"], 999);
        assert_eq!(
            heading(&["# Hello **World**".into()], "hello-world"),
            Some(0)
        );
    }

    #[test]
    fn launch_background_invokes_callbacks_off_calling_thread() {
        let caller = std::thread::current().id();
        let (tx, rx) = mpsc::channel();
        launch_background(
            Request::Web("https://example.org".into()),
            None,
            move |req| {
                assert_ne!(caller, std::thread::current().id());
                assert_eq!(req, &Request::Web("https://example.org".into()));
                bail!("handler failed")
            },
            move |outcome| {
                let _ = tx.send(outcome);
            },
        )
        .unwrap();
        let outcome = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(outcome, LinkNavigationOutcome::Error(ref msg) if msg.contains("Cannot open link:") && msg.contains("handler failed")),
            "{outcome:?}"
        );

        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        fs::write(root.join("doc.pdf"), b"%PDF-1.4\n").unwrap();
        let ctx = root_context(&root);
        let LinkNavigationCommand::LaunchBackground { request, target } =
            plan_navigation(&sample_hit("doc.pdf", None), &ctx, false).unwrap()
        else {
            panic!("expected LaunchBackground");
        };
        let (status_tx, status_rx) = mpsc::channel();
        launch_background(
            request,
            target,
            |req| match req {
                Request::Registered(_) => bail!("no pdf handler"),
                Request::Reveal(_) => Ok(()),
                other => panic!("unexpected request: {other:?}"),
            },
            move |outcome| {
                let _ = status_tx.send(outcome);
            },
        )
        .unwrap();
        let fallback_outcome = status_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(fallback_outcome, LinkNavigationOutcome::Status(ref msg) if msg.contains("Opened containing folder")),
            "{fallback_outcome:?}"
        );

        let (done_tx, done_rx) = mpsc::channel();
        let (silent_tx, silent_rx) = mpsc::channel();
        launch_background(
            Request::Web("https://example.org/ok".into()),
            None,
            move |_| {
                done_tx.send(()).unwrap();
                Ok(())
            },
            move |outcome| {
                let _ = silent_tx.send(outcome);
            },
        )
        .unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            silent_rx.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn verify_and_launch_backlog_attachment_enforces_containment_and_type() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let state_dir = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let item_id = Uuid::new_v4();
        let att_dir = backlog_attachment_dir(&state_dir, item_id);
        fs::create_dir_all(&att_dir).unwrap();
        let valid_png = att_dir.join("shot.png");
        let bad_ext = att_dir.join("notes.txt");
        let bad_hdr = att_dir.join("exec.png");
        let outside = state_dir.join("outside.png");
        fs::write(&valid_png, b"\x89PNG\r\n\x1a\nfake-png-body").unwrap();
        fs::write(&bad_ext, b"plain text").unwrap();
        fs::write(&bad_hdr, b"MZ\x90\x00exe-payload").unwrap();
        fs::write(&outside, b"\x89PNG\r\n\x1a\noutside").unwrap();

        let canonical = verify_backlog_attachment(&state_dir, item_id, &valid_png).unwrap();
        assert_eq!(
            canonical,
            canonical_file_manager_dir(&att_dir)
                .unwrap()
                .join("shot.png")
        );
        assert!(verify_backlog_attachment(&state_dir, item_id, &bad_ext).is_err());
        assert!(verify_backlog_attachment(&state_dir, item_id, &bad_hdr).is_err());
        assert!(verify_backlog_attachment(&state_dir, item_id, &outside).is_err());

        let (open_tx, open_rx) = mpsc::channel();
        let (ok_outcome_tx, ok_outcome_rx) = mpsc::channel();
        launch_backlog_attachment(
            state_dir.clone(),
            item_id,
            valid_png,
            move |req| {
                open_tx.send(req.clone()).unwrap();
                Ok(())
            },
            move |outcome| {
                let _ = ok_outcome_tx.send(outcome);
            },
        )
        .unwrap();
        assert_eq!(
            open_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Registered(canonical)
        );
        assert_eq!(
            ok_outcome_rx.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected)
        );

        let (err_tx, err_rx) = mpsc::channel();
        launch_backlog_attachment(
            state_dir,
            item_id,
            bad_ext,
            |_| unreachable!("unsupported attachment must not open"),
            move |outcome| {
                let _ = err_tx.send(outcome);
            },
        )
        .unwrap();
        let err_outcome = err_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(err_outcome, LinkNavigationOutcome::Error(ref msg) if msg.contains("Cannot open image:")),
            "{err_outcome:?}"
        );
    }

    #[test]
    fn launch_registered_image_reports_outcomes_off_calling_thread() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let preview_id = Uuid::new_v4();
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let digest = crate::hashing::sha256_hex(&bytes);
        let filename = format!("{digest}.png");
        let dir = crate::ui_preview_store::preview_images_dir(&root, preview_id);
        fs::create_dir_all(&dir).unwrap();
        let image_path = dir.join(&filename);
        fs::write(&image_path, &bytes).unwrap();
        let source = OriginalRef::ui_preview(&root, preview_id, &filename, &digest);

        let caller = std::thread::current().id();
        let (open_tx, open_rx) = mpsc::channel();
        let (ok_tx, ok_rx) = mpsc::channel();
        launch_registered_image(
            source.clone(),
            Some(digest.clone()),
            move |req| {
                assert_ne!(caller, std::thread::current().id());
                open_tx.send(req.clone()).unwrap();
                Ok(())
            },
            move |outcome| {
                let _ = ok_tx.send(outcome);
            },
        )
        .unwrap();
        assert_eq!(
            open_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Registered(image_path)
        );
        assert_eq!(
            ok_rx.recv_timeout(Duration::from_secs(5)),
            Err(RecvTimeoutError::Disconnected)
        );

        let (err_tx, err_rx) = mpsc::channel();
        launch_registered_image(
            source.clone(),
            Some(digest),
            |_| bail!("viewer unavailable"),
            move |outcome| {
                let _ = err_tx.send(outcome);
            },
        )
        .unwrap();
        let err_outcome = err_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(err_outcome, LinkNavigationOutcome::Error(ref msg) if msg.contains("Cannot open image:") && msg.contains("viewer unavailable")),
            "{err_outcome:?}"
        );

        let (changed_tx, changed_rx) = mpsc::channel();
        launch_registered_image(
            source,
            Some("0".repeat(64)),
            |_| unreachable!("digest mismatch must not open viewer"),
            move |outcome| {
                let _ = changed_tx.send(outcome);
            },
        )
        .unwrap();
        assert_eq!(
            changed_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            LinkNavigationOutcome::CurrentImageChanged(None)
        );

        let missing = OriginalRef::ui_preview(
            &root,
            Uuid::new_v4(),
            &format!("{}.png", "1".repeat(64)),
            &"1".repeat(64),
        );
        let (status_tx, status_rx) = mpsc::channel();
        launch_registered_image(
            missing,
            None,
            |_| unreachable!("missing image must not open viewer"),
            move |outcome| {
                let _ = status_tx.send(outcome);
            },
        )
        .unwrap();
        let status_outcome = status_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            matches!(status_outcome, LinkNavigationOutcome::Status(ref msg) if msg.contains("Image unavailable:")),
            "{status_outcome:?}"
        );
    }

    #[test]
    fn plan_navigation_resolves_document_relative_and_privileged_artifacts() {
        let temp = crate::test_support::TestTempDir::new().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        let docs = root.join("docs");
        let nested = docs.join("nested");
        let reports = root.join(".forgra").join("reports");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&reports).unwrap();
        let guide = nested.join("guide.md");
        let other = docs.join("other.md");
        let report = reports.join("summary.md");
        fs::write(&guide, "# Guide\n").unwrap();
        fs::write(&other, "# Other\n").unwrap();
        fs::write(&report, "# Report\n").unwrap();

        let mut doc_ctx = root_context(&root);
        doc_ctx.document = Some(guide.as_path());
        let relative = plan_navigation(&sample_hit("../other.md", None), &doc_ctx, false).unwrap();
        assert!(matches!(
            relative,
            LinkNavigationCommand::OpenLocalFile { ref target, .. }
                if target.path == canonical_file_manager_dir(&docs).unwrap().join("other.md")
        ));

        let mut parentless_ctx = root_context(&root);
        parentless_ctx.document = Some(Utf8Path::new(""));
        let parentless_err =
            plan_navigation(&sample_hit("other.md", None), &parentless_ctx, false).unwrap_err();
        assert!(
            parentless_err.to_string().contains("Invalid document path"),
            "{parentless_err:#}"
        );

        let metadata = TaskMetadata::new("test", root.clone(), None, TaskKind::Workflow, 1);
        ArtifactStore::create(&root, &metadata).unwrap();
        let task_link = format!(".forgra/tasks/{}/task.json", metadata.id);
        let unprivileged_err =
            plan_navigation(&sample_hit(&task_link, None), &root_context(&root), false)
                .unwrap_err();
        assert!(
            unprivileged_err
                .to_string()
                .contains("Task files require a report"),
            "{unprivileged_err:#}"
        );

        let mut report_ctx = root_context(&root);
        report_ctx.document = Some(report.as_path());
        let rel_task_link = format!("../tasks/{}/task.json", metadata.id);
        let privileged =
            plan_navigation(&sample_hit(&rel_task_link, None), &report_ctx, false).unwrap();
        let LinkNavigationCommand::OpenLocalFile {
            target,
            line: None,
            allow_reveal_fallback: false,
            ..
        } = privileged
        else {
            panic!("expected privileged OpenLocalFile without reveal fallback");
        };
        assert!(target.privileged);
        let reveal_err = reveal_fallback_command(target).unwrap_err();
        assert!(
            reveal_err
                .to_string()
                .contains("Cannot reveal protected files"),
            "{reveal_err:#}"
        );
    }
}
