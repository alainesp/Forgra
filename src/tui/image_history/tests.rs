#[cfg(windows)]
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use camino::Utf8Path;
use image::{DynamicImage, ImageFormat};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::artifacts::{ArtifactStore, TaskKind, TaskMetadata, TranscriptEvent};
use crate::hashing::sha256_hex;
use crate::tui::interactive::InteractiveHarness;
use crate::tui::interactive_sessions::{
    InteractiveSessionRecord, cleanup_interactive_session, interactive_session_dir,
    save_interactive_session,
};

use super::{
    DirectImages, ImageStore, MAX_BYTES, Outcome, Owner, Provenance, Source, codec, display,
    reference, revision,
};
#[cfg(windows)]
use super::{Entry, Revision, image_link};

pub(in crate::tui) fn sample(format: ImageFormat) -> Vec<u8> {
    let mut data = Cursor::new(vec![]);
    DynamicImage::new_rgb8(3, 2)
        .write_to(&mut data, format)
        .unwrap();
    data.into_inner()
}
pub(crate) fn execution(root: &Utf8Path, step: &str) -> (ImageStore, String) {
    let mut task = TaskMetadata::new("test", root.to_owned(), None, TaskKind::Workflow, 1);
    let sequence = task.record_artifact_execution_start(
        step,
        1,
        None,
        None,
        vec![],
        time::OffsetDateTime::now_utc(),
    );
    let store = ArtifactStore::create(root, &task).unwrap();
    let images = ImageStore::execution(&store, step, sequence).unwrap();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    (images, format!("![chart](data:image/png;base64,{data})"))
}

pub(crate) fn session() -> (crate::test_support::TestTempDir, ImageStore) {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let mut record = InteractiveSessionRecord::new(
        InteractiveHarness::Codex,
        "images".into(),
        base.to_owned(),
        None,
        vec![],
        vec![],
        1,
    );
    let index = record.push_running_turn(None, None);
    record.mark_turn_running(Some(index), 7);
    save_interactive_session(base, &record).unwrap();
    let store = ImageStore::turn(base, record.id, index, 7, None);
    (temp, store)
}
#[cfg(windows)]
pub(in crate::tui) fn seed_ambiguous_rooted_entry(
    store: &ImageStore,
    message: &str,
    dest: &str,
) -> Uuid {
    let entry = Entry::new(message.into(), Source::Local(dest.into()));
    let id = entry.id;
    let saved = store
        .publish(
            [(entry, Some(Err(anyhow::anyhow!("Ambiguous rooted path"))))],
            |manifest, _| {
                manifest.current.insert(
                    message.into(),
                    Revision {
                        number: 0,
                        ids: vec![id],
                        moved: HashMap::new(),
                    },
                );
            },
        )
        .unwrap();
    assert_eq!(saved.len(), 1);
    id
}
fn id(event: &TranscriptEvent) -> Uuid {
    event.item_id().unwrap().parse().unwrap()
}

#[test]
fn redirected_sources_and_manifest_directories_are_rejected() {
    let (_temp, store) = session();
    let real = store.base.join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("image"), sample(ImageFormat::Png)).unwrap();
    let link = |path: &Utf8Path| {
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, path).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J", path.as_str(), real.as_str()])
                .status()
                .unwrap()
                .success()
        );
    };
    link(&store.base.join("redirect"));
    assert!(store.legacy("redirect/image".into()).is_err());
    let outside = crate::test_support::TestTempDir::new().unwrap();
    let redirected = Utf8Path::from_path(outside.path())
        .unwrap()
        .join("redirect");
    link(&redirected);
    fs::write(real.join("image.png"), sample(ImageFormat::Png)).unwrap();
    assert!(store.legacy(redirected.join("image.png").into()).is_err());
    let dir = store.directory().unwrap();
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    link(&dir);
    assert!(
        store
            .markdown("test".into(), "![x](real/image)")
            .events
            .is_empty()
    );
    assert!(!real.join("manifest.json").exists());

    let (execution, _) = execution(&store.base, "plan");
    let dir = execution.directory().unwrap();
    fs::write(real.join("output.json"), "invalid JSON outside owner").unwrap();
    link(dir.parent().unwrap());
    let error = execution.directory().unwrap_err().to_string();
    assert!(error.contains("Redirected"), "{error}");
}

#[test]
fn model_images_keep_healthy_turns_when_a_manifest_is_damaged() {
    let (_temp, first) = session();
    let mut record = first.session().unwrap();
    let index = record.push_running_turn(None, None);
    record.mark_turn_running(Some(index), 8);
    save_interactive_session(&first.base, &record).unwrap();
    let next = ImageStore::turn(&first.base, record.id, index, 8, None);
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let text = format!("![chart](data:image/png;base64,{data})");
    first.markdown("a".into(), &text);
    let captured = next.markdown("b".into(), &text);
    fs::write(first.directory().unwrap().join("manifest.json"), b"{").unwrap();

    let scope = display::Scope::Session(record.id, None);
    let catalog = scope.load(&first.base).unwrap();
    assert!(catalog.failure.is_some());
    assert_eq!(catalog.entries.len(), 1);
    assert_eq!(catalog.entries[0].id, id(&captured.events[0]));
    let original = catalog.entries[0].original_ref();
    assert!(original.decode().is_ok());
    record.turns.last_mut().unwrap().turn_generation = Some(9);
    save_interactive_session(&first.base, &record).unwrap();
    assert!(original.viewer_path(None).is_err());
}

#[test]
fn legacy_generation_is_optional_only_for_current_file_reads() {
    let (_temp, store) = session();
    let mut record = store.session().unwrap();
    record.turns[0].turn_generation = None;
    save_interactive_session(&store.base, &record).unwrap();
    fs::write(store.base.join("photo"), sample(ImageFormat::Png)).unwrap();
    assert_eq!(
        store.legacy("photo".into()).unwrap().provenance,
        Provenance::LegacyCurrentFile
    );
    assert!(
        store
            .markdown("new".into(), "![photo](photo)")
            .events
            .is_empty()
    );
    assert!(
        !interactive_session_dir(&store.base, record.id)
            .join("images")
            .exists()
    );
    record.turns[0].turn_generation = Some(8);
    save_interactive_session(&store.base, &record).unwrap();
    assert!(store.legacy("photo".into()).is_err());
}

#[test]
fn hard_links_cannot_expose_another_owners_original() {
    let (_temp, store) = session();
    let protected = store.base.join(".forgra/private.png");
    fs::write(&protected, sample(ImageFormat::Png)).unwrap();
    fs::hard_link(&protected, store.base.join("alias.png")).unwrap();
    assert!(store.legacy("alias.png".into()).is_err());
    let capture = store.markdown("link".into(), "![private](alias.png)");
    assert!(store.resolve(id(&capture.events[0])).is_err());
    fs::remove_file(protected).unwrap();
    assert!(store.legacy("alias.png".into()).is_ok());
}

#[test]
fn webp_checks_embedded_frame_before_decoding() {
    fn chunk(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = name.to_vec();
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(data);
        if data.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }
    let valid = sample(ImageFormat::WebP);
    let oversized = chunk(b"VP8 ", &[0, 0, 0, 0x9d, 1, 0x2a, 255, 63, 255, 63]);
    for animated in [false, true] {
        for (data, valid_frame) in [(&valid[12..], true), (&oversized[..], false)] {
            let mut webp = b"WEBP".to_vec();
            webp.extend(chunk(
                b"VP8X",
                &[if animated { 2 } else { 0 }, 0, 0, 0, 2, 0, 0, 1, 0, 0],
            ));
            if animated {
                webp.extend(chunk(b"ANIM", &[0; 6]));
                let mut frame = vec![0; 16];
                frame[6] = 2;
                frame[9] = 1;
                frame.extend(data);
                webp.extend(chunk(b"ANMF", &frame));
            } else {
                webp.extend(data);
            }
            let result = codec::inspect(&chunk(b"RIFF", &webp));
            if valid_frame {
                assert!(result.unwrap().preview);
            } else {
                assert!(result.unwrap_err().to_string().contains("Mismatched WebP"));
            }
        }
    }
}

#[test]
fn formats_limits_and_first_frame() {
    for (format, ext) in [
        (ImageFormat::Png, "png"),
        (ImageFormat::Jpeg, "jpg"),
        (ImageFormat::Gif, "gif"),
        (ImageFormat::WebP, "webp"),
        (ImageFormat::Bmp, "bmp"),
    ] {
        let bytes = sample(format);
        let meta = codec::inspect(&bytes).unwrap();
        assert_eq!(meta.extension, ext);
        assert!(meta.preview);
        assert_eq!((meta.width, meta.height), (3, 2));
        assert!(codec::inspect(&bytes[..8]).is_err());
    }
    let mut gif = vec![];
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
    for color in [0, 255] {
        encoder
            .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                3,
                2,
                image::Rgba([color; 4]),
            )))
            .unwrap();
    }
    drop(encoder);
    gif.truncate(gif.len() - 5);
    assert!(codec::inspect(&gif).unwrap().preview);
    // A lossless opaque WebP needs both RGB output and RGBA scratch.
    let mut webp = sample(ImageFormat::WebP);
    assert_eq!(&webp[12..16], b"VP8L");
    webp[21..25].copy_from_slice(&(4095u32 | (4095 << 14)).to_le_bytes());
    let large = codec::inspect(&webp).unwrap();
    assert_eq!((large.width, large.height), (4096, 4096));
    assert!(!large.preview);
    let mut jpeg = sample(ImageFormat::Jpeg);
    let sof = jpeg.windows(2).position(|p| p == [0xff, 0xc0]).unwrap();
    jpeg[sof + 1] = 0xc2;
    jpeg[sof + 5..sof + 9].copy_from_slice(&[16, 0, 16, 0]);
    assert!(!codec::inspect(&jpeg).unwrap().preview);
    let mut bmp = sample(ImageFormat::Bmp);
    for (w, h) in [(16385u32, 2u32), (4097, 4096)] {
        bmp[18..22].copy_from_slice(&w.to_le_bytes());
        bmp[22..26].copy_from_slice(&h.to_le_bytes());
        assert!(!codec::inspect(&bmp).unwrap().preview);
    }
    assert!(codec::inspect(&vec![0; MAX_BYTES as usize + 1]).is_err());
}

#[test]
fn markdown_v3_and_fallback() {
    let (_temp, store) = session();
    let bytes = sample(ImageFormat::Png);
    let file = store.base.join("picture.txt");
    fs::write(&file, &bytes).unwrap();
    let dir = store.directory().unwrap();
    assert_eq!(
        store.legacy("picture.txt".into()).unwrap().provenance,
        Provenance::LegacyCurrentFile
    );
    assert!(!dir.exists());
    let data = STANDARD.encode(&bytes);
    let text = format!(
        "Hi [![a *picture*](picture.txt)](outer) [normal](picture.txt) \x60![code](picture.txt)\x60\n\n![alt][X]\n\n[x]: data:image/png;base64,{data}\n"
    );
    let capture = store.markdown("msg".into(), &text);
    assert!(!capture.text.contains(&data));
    assert!(capture.text.contains("forgra:image/"));
    assert_eq!(capture.events.len(), 2);
    let manifest = store.manifest(&dir).unwrap();
    let first = &manifest.entries[0];
    assert_eq!(first.link.as_deref(), Some("outer"));
    assert_eq!(first.alt, "a picture");
    assert_eq!(&text[first.start..first.end], "![a *picture*](picture.txt)");
    let log = capture
        .events
        .iter()
        .map(|e| crate::artifacts::encode_transcript_event(e).unwrap())
        .collect::<String>();
    assert!(!log.contains("picture"));
    assert_eq!(
        crate::artifacts::decode_transcript_events(&log)
            .unwrap()
            .unwrap(),
        capture.events
    );
    let reference = id(&capture.events[0]);
    let Owner::Chat {
        session,
        turn,
        generation,
    } = store.owner
    else {
        unreachable!()
    };
    let restored = ImageStore::turn(&store.base, session, turn, generation, None);
    let path = dir.join(format!("{}.png", sha256_hex(&bytes)));
    assert_eq!(restored.resolve(reference).unwrap().bytes, bytes);
    fs::write(path, b"bad").unwrap();
    assert_eq!(
        restored.resolve(reference).unwrap().provenance,
        Provenance::MatchingSource
    );
    fs::write(&file, sample(ImageFormat::Gif)).unwrap();
    assert!(restored.resolve(reference).is_err());
    assert!(restored.resolve(id(&capture.events[1])).is_err());
    assert!(
        ImageStore::turn(&store.base, session, turn, generation + 1, None)
            .resolve(reference)
            .is_err()
    );
}

#[test]
fn normalized_destinations_and_redacted_offsets() {
    let (_temp, store) = session();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let body = format!(
        "token=secretvalue123456789\n\n[![one](<data\\:image/png;base64,{data}> \"title\")](link) ![two][k]\n\n[k]: data&#58;image/png;base64,{data} \"label\""
    );
    let capture = store.capture_markdown(
        "message".into(),
        &body,
        Some(crate::log_redaction::redact_secrets),
    );
    assert_eq!(capture.events.len(), 2);
    assert_eq!(capture.text.matches("forgra:image/").count(), 2);
    assert!(!capture.text.contains(&data));
    assert!(capture.text.contains("\"title\")](link)") && capture.text.contains("\"label\""));
    let text = crate::log_redaction::redact_secrets(&capture.text);
    assert!(!text.contains("secretvalue"));
    for entry in store.manifest(&store.directory().unwrap()).unwrap().entries {
        assert!(text[entry.start..entry.end].starts_with(&format!("![{}]", entry.alt)));
        assert!(store.resolve(entry.id).is_ok());
    }
}

#[test]
fn offsets_address_retained_markdown_after_multiple_replacements() {
    let (_temp, store) = session();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let text = format!(
        "[a]: data:image/png;base64,{data}\n\n![first][a] ![inline](data:image/png;base64,{data}) [![second][a]](outer) ![missing](missing)"
    );
    let capture = store.markdown("message".into(), &text);
    assert_eq!(capture.events.len(), 4);
    assert!(!capture.text.contains(&data));
    let manifest = store.manifest(&store.directory().unwrap()).unwrap();
    for (entry, event) in manifest.entries.iter().zip(&capture.events) {
        assert_eq!(id(event), entry.id);
        let span = &capture.text[entry.start..entry.end];
        assert!(span.starts_with(&format!("![{}]", entry.alt)), "{span}");
    }
    assert_eq!(manifest.entries[2].link.as_deref(), Some("outer"));
    assert!(matches!(
        manifest.entries[3].outcome,
        Outcome::Unavailable(_)
    ));
    assert!(store.resolve(id(&capture.events[2])).is_ok());
}

#[test]
fn provider_requires_completed_record_and_local_thread_path() {
    let (_temp, store) = session();
    let bytes = sample(ImageFormat::Jpeg);
    let encoded = STANDARD.encode(&bytes);
    let thread = Uuid::new_v4();
    let dir = store.base.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.jpg");
    fs::write(&path, &bytes).unwrap();
    let mut params = json!({"threadId":thread,"turnId":"turn","item":{"type":"imageGeneration","status":"completed","id":"item","fileId":"f","savedPathDisplay":path}});
    // Use the same thread binding and inline/file precedence as live capture.
    // Each case is a fresh turn, so a previous success cannot mask a failure.
    let save = |p: &Value| {
        let mut direct = DirectImages::default();
        direct.bind(&thread.to_string(), "turn", Some(store.base.clone()));
        let event = direct.codex_item(&store, p, &p["item"], false)?;
        let manifest = store.manifest(&store.directory().unwrap()).unwrap();
        let entry = manifest.entries.iter().find(|e| e.id == id(&event))?;
        let saved = store.resolve(entry.id).ok()?;
        Some((entry.id, entry.source.clone(), saved.bytes))
    };
    assert!(save(&params).is_none());
    params["item"]["savedPath"] = json!(path);
    let (reference, source, original) = save(&params).unwrap();
    assert!(matches!(source, Source::CompletedGeneration { .. }));
    assert_eq!(original, bytes);
    let outside = store.base.join("other.jpg");
    fs::write(&outside, &bytes).unwrap();
    params["item"]["savedPath"] = json!(outside);
    assert!(save(&params).is_none());
    params["item"]["savedPath"] = json!(path);
    let different = sample(ImageFormat::Png);
    params["item"]["result"] = json!(STANDARD.encode(&different));
    let (_, source, original) = save(&params).unwrap();
    assert!(matches!(source, Source::Provider(_)));
    assert_eq!(original, different);
    params["item"]["result"] = json!("");
    assert!(save(&params).is_some());
    params["item"]["fileId"] = Value::Null;
    assert!(save(&params).is_none());
    params["item"]["result"] = json!(encoded);
    assert!(matches!(
        save(&params),
        Some((_, Source::CompletedGeneration { .. }, _))
    ));
    params["item"]["status"] = json!("running");
    assert!(save(&params).is_none());
    params["item"]["status"] = json!("completed");
    params["threadId"] = json!(Uuid::new_v4());
    assert!(save(&params).is_none());
    let blob = store
        .directory()
        .unwrap()
        .join(format!("{}.jpg", sha256_hex(&bytes)));
    fs::write(blob, b"corrupt").unwrap();
    // The manifest alone cannot authorize a fresh external provider read,
    // even when a substituted thread has exactly the same bytes.
    assert!(store.resolve(reference).is_err());
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    assert!(store.resolve(reference).is_err());
}

#[test]
fn oversized_provider_images_keep_the_size_error() {
    let (_temp, store) = session();
    let mut provider = DirectImages::default();
    provider.bind("thread", "turn", None);
    let mut item = json!({"type":"imageGeneration","status":"completed","id":"a"});
    item["result"] = Value::String("a".repeat((MAX_BYTES as usize).div_ceil(3) * 4 + 1));
    let codex = provider
        .codex_item(
            &store,
            &json!({"threadId":"thread","turnId":"turn"}),
            &item,
            false,
        )
        .unwrap();
    let mut content = json!({"type":"image","mimeType":"image/png"});
    content["data"] = item["result"].take();
    let acp = provider.acp(&store, "OpenCode", &content, 0).unwrap();
    let entries = store.metadata(vec![id(&codex), id(&acp)]).unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert_eq!(entry.failure.as_deref(), Some("Image exceeds 20 MiB"));
    }
}

#[test]
fn unsafe_sources_and_failed_persistence_preserve_text() {
    let (_temp, store) = session();
    for dest in [
        "../a",
        "https://example.com/x",
        "file:///etc/passwd",
        "//network/x",
        r"\\?\C:\a",
        "C:relative",
        "%2e%2e/foo",
        "NUL.png",
        ".git/config",
        ".forgra/tui.json",
        "CON",
        "a.png:ads",
        "../.forgra/tasks/x",
    ] {
        assert!(store.legacy(dest.into()).is_err(), "{dest}");
    }
    let dir = store.directory().unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(dir.join("manifest.json")).unwrap();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let capture = store.markdown(
        "msg".into(),
        &format!("before ![failed](data:image/png;base64,{data}) after"),
    );
    assert!(
        capture.text.starts_with("before")
            && capture.text.ends_with("after")
            && !capture.text.contains(&data)
    );
    assert!(capture.events.is_empty());
    let mut direct = DirectImages::default();
    let warning = direct
        .acp(
            &store,
            "OpenCode",
            &json!({"mimeType":"image/png","data":data}),
            0,
        )
        .unwrap();
    assert!(warning.body().contains("Image unavailable"));
    assert!(reference(&warning).is_none());
    assert_eq!(direct.answer().as_deref(), Some("Image unavailable"));
}

#[test]
fn fragmented_progress_survives_revision_and_fork() {
    let (_temp, store) = session();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    let file = store.base.join("x");
    let first = sample(ImageFormat::Png);
    let data = STANDARD.encode(&first);
    let body = format!("![file](x) ![inline](data:image/png;base64,{data}) done");
    let mut log = String::new();
    for c in body.chars() {
        for event in messages.observe_images(
            "item/agentMessage/delta",
            &json!({"itemId":"one","delta":c}),
            Some(&store),
        ) {
            log.push_str(event.body());
        }
    }
    assert!(!log.contains(&data));
    fs::write(&file, &first).unwrap();
    let notice =
        json!({"item":{"id":"one","type":"agentMessage","phase":"commentary","text":body}});
    let events = messages.observe_images("item/completed", &notice, Some(&store));
    assert!(events[0].body().contains("forgra:image/"));
    assert!(
        messages
            .observe_images(
                "turn/completed",
                &json!({"turn":{"items":[notice["item"]]}}),
                Some(&store)
            )
            .is_empty()
    );
    let reference = id(&events[1]);
    let second = sample(ImageFormat::Gif);
    fs::write(&file, &second).unwrap();
    let revision = messages.observe_images(
        "item/completed",
        &json!({"item":{"id":"two","type":"agentMessage","text":"![changed](x)"}}),
        Some(&store),
    );
    assert_eq!(store.resolve(id(&revision[1])).unwrap().bytes, second);
    assert_eq!(store.resolve(reference).unwrap().bytes, first);
    let parent = store.session().unwrap().id;
    let mut record = store.session().unwrap();
    record.id = Uuid::new_v4();
    record.turns.clear();
    let child = record.id;
    ImageStore::fork(&store.base, parent, child, &events).unwrap();
    save_interactive_session(&store.base, &record).unwrap();
    cleanup_interactive_session(&store.base, parent).unwrap();
    assert_eq!(
        ImageStore::resolve_inherited(&store.base, child, reference)
            .unwrap()
            .bytes,
        first
    );
    assert!(ImageStore::resolve_inherited(&store.base, child, id(&revision[1])).is_err());
}

#[test]
fn interleaved_fragments_and_nested_diagnostics_never_retain_payloads() {
    use crate::codex_semantic::{ImageStreams, codex_notification_transcript_event};
    use crate::log_redaction::{ImageStream, provider_log};
    let method = "item/commandExecution/outputDelta";
    let a = json!({"itemId":"a"});
    let b = json!({"itemId":"b"});
    let mut streams = ImageStreams::default();
    for part in ["da", "TA:image", r"\/png;", "base64,", "private", "payload"] {
        assert!(!streams.filter(method, &a, part).contains("private"));
        assert_eq!(streams.filter(method, &b, "unrelated "), "unrelated ");
        assert_eq!(streams.filter("item/plan/delta", &a, "plan "), "plan ");
    }
    assert_eq!(streams.filter(method, &a, "more) after"), ") after");
    let raw = json!({"method":method,"params":{"output":"privatepayload"}});
    assert!(!provider_log(&raw.to_string()).contains("privatepayload"));
    let raw = json!({"method":"item/imageGeneration/progress","params":{"parts":[{"data":"privatepayload"}]}});
    assert!(!provider_log(&raw.to_string()).contains("privatepayload"));
    let error = json!({"error":{"details":[{"type":"imageGeneration","result":"privatepayload"}]}});
    let event = codex_notification_transcript_event("error", &error, "").unwrap();
    assert!(!event.body().contains("privatepayload"));
    let failure = json!({"item":{"type":"tool","failure":{"details":[
        {"type":"image","bytes":[123,234,111]}, {"imageBase64":"privatepayload"}
    ],"reason":"bad request"}}});
    let event = codex_notification_transcript_event("item/completed", &failure, "").unwrap();
    assert!(event.body().contains("bad request"));
    assert!(!event.body().contains("privatepayload") && !event.body().contains("234"));
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Bmp,
        ImageFormat::Gif,
    ] {
        let encoded = STANDARD.encode(sample(format));
        let mut stream = ImageStream::default();
        let mut log = String::new();
        for c in encoded.chars() {
            log += &stream.filter(&c.to_string());
        }
        log += &stream.filter(" done");
        assert_eq!(log, "[image omitted] done", "{format:?}");
    }
    let mut stream = ImageStream::default();
    assert_eq!(stream.filter("plain 🦀 iV"), "plain 🦀 ");
    assert_eq!(stream.filter("y Qk"), "iVy ");
    assert_eq!(stream.finish(), "Qk");
    let mut event = TranscriptEvent::tool_output(Some(method.into()), None, "path/")
        .with_item_id(Some("b".into()));
    streams.filter_event(method, &b, &mut event);
    assert_eq!(event.body(), "path");
    let (tail, metadata) = streams.finish("item/completed", &b).pop().unwrap();
    let tail = metadata.unwrap().into_event(tail);
    assert_eq!(tail.item_id(), Some("b"));
    assert_eq!(tail.body(), "/");
}

#[test]
fn summary_references_follow_each_message_in_order() {
    let (_temp, store) = session();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    let summary = json!({"turn":{"status":"completed","items":[
        {"type":"agentMessage","text":"First ![a](one)"},
        {"type":"agentMessage","text":"Second ![b](two)"}
    ]}});
    let events = messages.observe_images("turn/completed", &summary, Some(&store));
    assert_eq!(events.len(), 4);
    for (pair, entry) in events
        .as_chunks::<2>()
        .0
        .iter()
        .zip(store.manifest(&store.directory().unwrap()).unwrap().entries)
    {
        assert_eq!(pair[0].item_id(), Some(entry.message.as_str()));
        assert_eq!(reference(&pair[1]), Some(entry.id));
    }
}

#[test]
fn unphased_structured_progress_is_captured_before_final_json() {
    let (_temp, store) = session();
    let bytes = sample(ImageFormat::Png);
    fs::write(store.base.join("plot"), &bytes).unwrap();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    messages.structured = true;
    let progress = json!({"item":{"id":"1","type":"agentMessage","text":"See ![chart](plot)"}});
    let events = messages.observe_images("item/completed", &progress, Some(&store));
    fs::write(store.base.join("plot"), sample(ImageFormat::Gif)).unwrap();
    assert_eq!(store.resolve(id(&events[1])).unwrap().bytes, bytes);
    let output = json!({"summary":"![chart](plot)"});
    let final_item = json!({"item":{"id":"2","type":"agentMessage","text":output.to_string()}});
    let events = messages.observe_images("item/completed", &final_item, Some(&store));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].body(), output.to_string());
}

#[test]
fn diagnostics_and_structured_prose() {
    let (_temp, store) = session();
    let payload = STANDARD.encode(sample(ImageFormat::Gif));
    let raw = json!({"list":[{"type":"imageGeneration","result":payload},{"mimeType":"image/png","data":payload}],"delta":payload,"text":format!("data:image/gif;base64,{payload}")});
    assert!(!crate::log_redaction::provider_log(&raw.to_string()).contains(&payload));
    let call = TranscriptEvent::tool_call("nested", None, raw, format!("failure {payload}"))
        .with_command(Some(format!("image data:image/png;base64,{payload}")));
    let saved = crate::artifacts::encode_transcript_event(&call).unwrap();
    assert!(!saved.contains(&payload));
    assert!(
        crate::artifacts::decode_transcript_events(&saved)
            .unwrap()
            .is_some()
    );
    let body = format!("ok ![img](data:image/gif;base64,{payload})");
    let mut output = json!({"summary":body,"blocker":{"question":body},"changed_files":[body],"url":body,"commands":[{"stdout":body}]});
    let mut events = vec![];
    store.prose(&mut output, &mut events);
    assert_eq!(events.len(), 4);
    for pair in events.as_chunks::<2>().0 {
        let meta = store.manifest(&store.directory().unwrap()).unwrap();
        let entry = meta.entries.iter().find(|e| e.id == id(&pair[1])).unwrap();
        assert_eq!(pair[0].item_id(), Some(entry.message.as_str()));
        assert!(pair[0].body().contains(&entry.id.to_string()));
    }
    assert!(
        output["blocker"]["question"]
            .as_str()
            .unwrap()
            .contains("forgra:image/")
    );
    assert!(
        output["summary"]
            .as_str()
            .unwrap()
            .contains("forgra:image/")
    );
    assert_eq!(output["changed_files"][0], body);
    assert_eq!(output["commands"][0]["stdout"], body);
    assert_eq!(output["url"], body);
}

#[test]
fn omitted_summary_uses_complete_deltas_and_checks_final_digest() {
    use sha2::{Digest, Sha256};
    let (_temp, store) = session();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    let payload = STANDARD.encode(sample(ImageFormat::Png));
    let body = format!("before ![alt](data:image/png;base64,{payload}) after");
    for chunk in body.as_bytes().chunks(7) {
        messages.observe_images(
            "item/agentMessage/delta",
            &json!({"delta":std::str::from_utf8(chunk).unwrap(),"itemId":"a"}),
            Some(&store),
        );
    }
    let events = messages.observe_images(
        "turn/completed",
        &json!({"turn":{"status":"completed","items":[]}}),
        Some(&store),
    );
    let (_, _, len, digest) = messages.final_reply().unwrap();
    assert!(events[0].body().contains("forgra:image/"));
    assert_eq!(events[0].body().len(), len);
    assert_eq!(Sha256::digest(events[0].body()).as_slice(), digest);
    assert!(store.resolve(id(&events[1])).is_ok());
}

#[test]
fn codex_direct_and_summary_only_replay_use_verified_evidence() {
    use crate::codex_semantic::AssistantMessages;
    let (_temp, store) = session();
    let thread = Uuid::new_v4();
    let mut tracker = AssistantMessages::default();
    tracker
        .direct
        .bind(&thread.to_string(), "turn", Some(store.base.clone()));
    let bytes = sample(ImageFormat::Png);
    let encoded = STANDARD.encode(&bytes);
    let dir = store.base.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("generated.png");
    let other = sample(ImageFormat::Gif);
    fs::write(&file, &other).unwrap();
    let item = json!({"type":"imageGeneration","id":"direct","status":"completed",
        "savedPath":file,"result":encoded,"fileId":"file"});
    let params = json!({"threadId":thread,"turnId":"turn","item":item});
    for (key, value) in [
        ("threadId", json!("other")),
        ("turnId", json!("other")),
        ("itemId", json!("other")),
    ] {
        let mut stale = params.clone();
        stale[key] = value;
        assert!(
            tracker
                .observe_images("item/completed", &stale, Some(&store))
                .is_empty()
        );
    }
    for kind in ["imageView", "userMessage", "dynamicToolCall", "mcpToolCall"] {
        let mut ignored = params.clone();
        ignored["item"]["type"] = json!(kind);
        assert!(
            tracker
                .observe_images("item/completed", &ignored, Some(&store))
                .is_empty()
        );
    }
    assert!(
        tracker
            .observe_images("item/started", &params, Some(&store))
            .is_empty()
    );
    assert!(tracker.image_answer().is_none());
    let events = tracker.observe_images("item/completed", &params, Some(&store));
    assert_eq!(events.len(), 1);
    let first = id(&events[0]);
    assert_eq!(store.resolve(first).unwrap().bytes, bytes);
    let summary = json!({"threadId":thread,"turn":{"status":"completed","id":"turn","items":[
        item,
        {"type":"imageGeneration","status":"completed","id":"file","fileId":"f","savedPath":file},
        {"type":"imageGeneration","status":"completed","id":"bad","result":"broken","savedPathDisplay":file},
        {"type":"imageGeneration","status":"failed","id":"failed","result":encoded}
    ]}});
    let events = tracker.observe_images("turn/completed", &summary, Some(&store));
    assert_eq!(events.len(), 2);
    let second = id(&events[0]);
    assert_eq!(store.resolve(second).unwrap().bytes, other);
    assert!(store.resolve(id(&events[1])).is_err());
    assert!(
        tracker
            .observe_images("turn/completed", &summary, Some(&store))
            .is_empty()
    );
    let answer = tracker.image_answer().unwrap();
    assert_eq!(
        answer,
        format!(
            "![Image](forgra:image/{first})\n\n![Image](forgra:image/{second})\n\nImage unavailable"
        )
    );
    assert!(!answer.contains(&encoded));
}

#[test]
fn codex_async_question_retires_images_published_before_classification() {
    let (_temp, store) = session();
    let mut messages = crate::codex_semantic::AssistantMessages::default();
    let image = STANDARD.encode(sample(ImageFormat::Png));
    let delta = format!("Which one? ![example](data:image/png;base64,{image})\n\n");
    let events = messages.observe_images(
        "item/agentMessage/delta",
        &json!({"itemId":"q","delta":delta}),
        Some(&store),
    );
    let receipt = events.iter().find_map(reference).unwrap();
    assert_eq!(store.metadata(vec![receipt]).unwrap().len(), 1);
    let summary = json!({"turn":{"status":"completed","items":[{
        "id":"q","type":"agentMessage","delivery":"async","questions":[{"title":"Which one?"}]
    }]}});
    let events = messages.observe_images("turn/completed", &summary, Some(&store));
    assert!(events.is_empty());
    assert!(messages.final_reply().is_none());
    assert!(store.metadata(vec![receipt]).unwrap().is_empty());
    assert!(store.resolve(receipt).is_ok());
}

#[test]
fn completed_paragraph_transfers_placement_and_revisions_preserve_originals() {
    let (_temp, store) = session();
    let data = sample(ImageFormat::Png);
    let encoded = STANDARD.encode(&data);
    let file = store.base.join("plot");
    fs::write(&file, &data).unwrap();
    let mut direct = DirectImages::default();
    let mut ids = vec![];
    for _ in 0..2 {
        let event = direct
            .acp(
                &store,
                "OpenCode",
                &json!({"mimeType":"image/png","data":encoded}),
                4,
            )
            .unwrap();
        ids.push(id(&event));
    }
    assert_eq!(store.metadata(ids.clone()).unwrap().len(), 1);
    let mut tracker = crate::codex_semantic::AssistantMessages::default();
    let body = format!(
        "See [![one](plot)](a) [![again](plot)](a) [![other][p]](b)\n\n[p]: data:image/png;base64,{encoded}\n\n"
    );
    for chunk in body.as_bytes().chunks(3) {
        let params = json!({"itemId":"m","delta":std::str::from_utf8(chunk).unwrap()});
        let events = tracker.observe_images("item/agentMessage/delta", &params, Some(&store));
        ids.extend(events.iter().filter_map(reference));
    }
    let live = store.metadata(ids.clone()).unwrap();
    assert_eq!(live.len(), 2);
    assert_eq!(live[0].link.as_deref(), Some("a"));
    assert_eq!(live[1].link.as_deref(), Some("b"));
    assert!(
        live.iter()
            .all(|e| !e.direct && e.available && e.block.is_some())
    );
    assert!(store.metadata(vec![ids[0]]).unwrap().is_empty());
    fs::remove_file(file).unwrap();
    let completed = |text: &str| json!({"item":{"type":"agentMessage","id":"m","text":text}});
    let events = tracker.observe_images("item/completed", &completed(&body), Some(&store));
    assert!(!events.iter().any(|e| reference(e).is_some()));
    let correction = format!("Updated\n\n{body}");
    let corrected = tracker.observe_images("item/completed", &completed(&correction), Some(&store));
    ids.extend(corrected.iter().filter_map(reference));
    assert!(corrected.iter().all(|e| reference(e).is_none()));
    let current = store.metadata(ids.clone()).unwrap();
    assert_eq!(current.len(), 2);
    assert_eq!(current[0].id, live[0].id);
    assert_eq!(
        current[0].placement.start,
        live[0].placement.start + "Updated\n\n".len()
    );
    assert!(current.iter().all(|e| e.available && e.revision > 0));
    assert_eq!(store.resolve(live[0].id).unwrap().bytes, data);
    let _ = tracker.observe_images("item/completed", &completed("Only text"), Some(&store));
    let latest = store.metadata(ids.clone()).unwrap();
    assert_eq!(latest.len(), 1);
    assert!(latest[0].direct);
    assert_eq!(
        store
            .clipboard("Only text".into(), ids)
            .unwrap()
            .matches("file:///")
            .count(),
        1
    );
}

#[test]
fn clipboard_escapes_markdown_and_never_links_a_missing_original() {
    let (_temp, mut store) = session();
    let nested = store.base.join("saved (100%) #1");
    fs::create_dir(&nested).unwrap();
    let mut record = store.session().unwrap();
    record.cwd = nested.clone();
    save_interactive_session(&nested, &record).unwrap();
    store.base = nested;
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let mut direct = DirectImages::default();
    let event = direct
        .acp(
            &store,
            "Antigravity",
            &json!({"mimeType":"image/png","data":data}),
            0,
        )
        .unwrap();
    let raw = format!(
        "**Answer** [![a][x]](https://example.test)\n\n[x]: <data:image/png;base64,{data}> \"title\""
    );
    let capture = store.markdown("m".into(), &raw);
    let ids = vec![id(&event), id(&capture.events[0])];
    let copied = store.clipboard(capture.text.clone(), ids.clone()).unwrap();
    assert_eq!(copied.matches("file:///").count(), 1);
    assert!(copied.contains("saved%20%28100%25%29%20%231"), "{copied}");
    assert!(copied.contains("**Answer** [![a][x]](https://example.test)"));
    assert!(copied.ends_with("> \"title\""));
    assert!(!copied.contains("forgra:image/") && !copied.contains(&data));
    let answer = direct.answer().unwrap();
    let path = url::Url::parse(copied.split('<').nth(1).unwrap().split('>').next().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(
        store.clipboard(answer.clone(), ids.clone()).unwrap(),
        "Image unavailable"
    );
    assert!(answer.starts_with("![Image](forgra:image/"));
    assert!(
        !store
            .clipboard(capture.text, ids)
            .unwrap()
            .contains("file:///")
    );
}

#[test]
fn corrected_order_uses_current_markdown_without_duplicate_receipts() {
    let (_temp, store) = session();
    let first = STANDARD.encode(sample(ImageFormat::Png));
    let next = STANDARD.encode(sample(ImageFormat::Gif));
    let first = format!("![first](data:image/png;base64,{first})");
    let next = format!("![next](data:image/gif;base64,{next})");
    let draft = store.markdown("m".into(), &first);
    let corrected = store.markdown("m".into(), &format!("{next} {first}"));
    assert_eq!(corrected.events.len(), 1);
    let ids = vec![id(&draft.events[0]), id(&corrected.events[0])];
    let placements = store.metadata(ids.clone()).unwrap();
    assert_eq!(placements[0].id, ids[1]);
    assert_eq!(placements[1].id, ids[0]);
    let copied = store.clipboard(corrected.text, ids).unwrap();
    assert!(copied.find(".gif)").unwrap() < copied.find(".png)").unwrap());
}

#[test]
fn failed_data_url_keeps_following_placements_in_retained_text() {
    let (_temp, store) = session();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let raw = format!(
        "[bad]: data:image/png;base64,invalid\n\n![bad][bad] then ![chart](data:image/png;base64,{data})"
    );
    let mut ids = vec![];
    for prefix in ["", "Changed ✨\n\n", "Changed ✨\n\n"] {
        let capture = store.markdown("message".into(), &format!("{prefix}{raw}"));
        ids.extend(capture.events.iter().filter_map(reference));
        assert_eq!(ids.len(), 2);
        assert!(capture.text.contains("![bad][bad] then ![chart]"));
        assert!(!capture.text.contains("base64"));
        let entries = store.metadata(ids.clone()).unwrap();
        let bad = entries.iter().find(|e| !e.available).unwrap();
        assert_eq!(bad.failure.as_deref(), Some("Corrupt base64 image"));
        assert_eq!(&capture.text[bad.placement.clone()], "![bad][bad]");
        let chart = entries.iter().find(|e| e.available).unwrap();
        assert_eq!(
            &capture.text[chart.placement.clone()],
            format!("![chart](forgra:image/{})", chart.id)
        );
        assert!(capture.text[chart.block.clone().unwrap()].starts_with("![bad][bad]"));
        let copied = store.clipboard(capture.text, ids.clone()).unwrap();
        assert!(copied.contains("Image unavailable then ![chart](file:///"));
        assert!(!copied.contains("forgra:image/"));
    }
}

#[test]
fn codex_summary_binds_late_path_only_for_the_same_inline_result() {
    let (_temp, store) = session();
    let home = crate::test_support::TestTempDir::new().unwrap();
    let home = Utf8Path::from_path(home.path()).unwrap();
    let thread = Uuid::new_v4();
    let dir = home.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("chart.png");
    let png = sample(ImageFormat::Png);
    let mut direct = DirectImages::default();
    direct.bind(&thread.to_string(), "t", Some(home.to_owned()));
    let params = json!({"threadId":thread,"turnId":"t","turn":{"id":"t"}});
    let mut item = json!({"type":"imageGeneration","id":"a","status":"completed",
        "result":STANDARD.encode(&png)});
    let event = direct.codex_item(&store, &params, &item, false).unwrap();
    let text = format!(
        "See [![plot]({})](report)",
        file.as_str().replace('\\', "/")
    );
    let capture = store.markdown("reply".into(), &text);
    let ids = vec![id(&event), id(&capture.events[0])];
    item["result"] = Value::Null;
    item["fileId"] = json!("file");
    item["savedPath"] = json!(file);
    fs::write(&file, sample(ImageFormat::Gif)).unwrap();
    assert!(direct.codex_item(&store, &params, &item, true).is_none());
    assert_eq!(store.metadata(ids.clone()).unwrap().len(), 2);
    let previous = revision();
    fs::write(&file, png).unwrap();
    assert!(direct.codex_item(&store, &params, &item, true).is_none());
    assert_ne!(revision(), previous);
    let placements = store.metadata(ids.clone()).unwrap();
    assert_eq!(placements.len(), 1);
    assert!(placements[0].available && !placements[0].direct);
    assert_eq!(store.clipboard(text.clone(), ids).unwrap(), text);
}

#[test]
fn codex_summary_repair_keeps_provider_order_and_verified_markdown_path() {
    let (_temp, store) = session();
    let home = crate::test_support::TestTempDir::new().unwrap();
    let home_path = Utf8Path::from_path(home.path()).unwrap();
    let thread = Uuid::new_v4();
    let dir = home_path.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("first plot.png");
    let bytes = sample(ImageFormat::Png);
    fs::write(&path, &bytes).unwrap();
    let mut direct = DirectImages::default();
    direct.bind(&thread.to_string(), "t", Some(home_path.to_owned()));
    let params = json!({"threadId":thread,"turnId":"t","turn":{"id":"t"}});
    let mut first = json!({"type":"imageGeneration","id":"a","status":"completed",
        "result":STANDARD.encode(b"invalid")});
    let second = json!({"type":"imageGeneration","id":"b","status":"completed",
        "result":STANDARD.encode(sample(ImageFormat::Gif))});
    let mut ids = vec![id(&direct
        .codex_item(&store, &params, &first, false)
        .unwrap())];
    assert!(direct.codex_item(&store, &params, &first, false).is_none());
    ids.push(id(&direct
        .codex_item(&store, &params, &second, false)
        .unwrap()));
    first["result"] = json!(STANDARD.encode(&bytes));
    first["savedPath"] = json!(path);
    ids.push(id(&direct
        .codex_item(&store, &params, &first, true)
        .unwrap()));
    let placements = store.metadata(ids.clone()).unwrap();
    assert_eq!(placements[0].id, ids[2]);
    assert_eq!(placements[1].id, ids[1]);
    let copied = store.clipboard("Answer".into(), ids.clone()).unwrap();
    assert!(copied.find(".png)").unwrap() < copied.find(".gif)").unwrap());
    assert!(!copied.contains("unavailable"));
    let dest = path.as_str().replace('\\', "/").replace(' ', "%20");
    let url = url::Url::from_file_path(&path).unwrap();
    for target in [&dest, url.as_str()] {
        let download = format!("See [the plot]({target})");
        let copied = store.clipboard(download.clone(), ids.clone()).unwrap();
        assert!(copied.starts_with(&download) && copied.ends_with(".gif)"));
        assert_eq!(copied.matches("![Image](").count(), 1);
    }
    fs::remove_file(&path).unwrap();
    let text = format!("Here is [![plot]({dest})](report)");
    let capture = store.markdown("reply".into(), &text);
    ids.extend(capture.current);
    let images = store.metadata(ids.clone()).unwrap();
    assert_eq!(images.len(), 2);
    assert!(
        images
            .iter()
            .any(|e| e.available && e.link.as_deref() == Some("report"))
    );
    let copied = store.clipboard(text.clone(), ids).unwrap();
    assert!(copied.starts_with(&text) && copied.ends_with(".gif)"));
    assert_eq!(copied.matches("file:///").count(), 1);
}

#[test]
fn ordinary_image_names_survive_handoffs_transcripts_and_copy() {
    let (_temp, store) = session();
    let text =
        r#"{ "image": "postgres:16", "images": ["redis", {"source":"chart.png","size":[32,48]}] }"#;
    assert_eq!(store.handoff(text).text, text);
    assert_eq!(store.clipboard(text.into(), vec![]).unwrap(), text);
    let saved = crate::artifacts::encode_transcript_event(&TranscriptEvent::agent(text)).unwrap();
    let events = crate::artifacts::decode_transcript_events(&saved)
        .unwrap()
        .unwrap();
    assert_eq!(events[0].body(), text);

    let encoded = STANDARD.encode(sample(ImageFormat::Png));
    let mixed = json!({"image":"postgres:16","images":[
        encoded, [241,242], {"bytes":[241,242]}, {"data":"privatepayload"}
    ]});
    let clean = crate::log_redaction::scrub_images(&mixed.to_string()).into_owned();
    assert!(clean.contains("postgres:16"));
    assert!(
        !clean.contains("241") && !clean.contains("privatepayload") && !clean.contains(&encoded)
    );
}

#[test]
fn oversized_diagnostic_limit_does_not_replace_delta_only_assistant_json() {
    use sha2::{Digest, Sha256};
    let text = "a".repeat(crate::harness_output::HARNESS_OUTPUT_TAIL_CAP);
    for tail in ["", r#","image":{"bytes":[241,242]}"#] {
        let body = format!(r#"{{"summary":"{text}"{tail}}}"#);
        let mut messages = crate::codex_semantic::AssistantMessages::default();
        let mut diagnostic = crate::log_redaction::ImageStream::default();
        for bytes in body.as_bytes().chunks(4096) {
            let delta = std::str::from_utf8(bytes).unwrap();
            assert!(diagnostic.filter(delta).is_empty());
            assert!(
                messages
                    .observe("item/agentMessage/delta", &json!({"delta":delta}))
                    .is_empty()
            );
        }
        assert_eq!(diagnostic.finish(), "[oversized diagnostic omitted]");
        let events = messages.observe("turn/completed", &json!({"turn":{"status":"completed"}}));
        let retained = events[0].body();
        assert!(retained.contains(&text) && !retained.contains("241"));
        if tail.is_empty() {
            assert_eq!(retained, body);
        }
        let (_, _, len, hash) = messages.final_reply().unwrap();
        assert_eq!(len, retained.len());
        assert_eq!(hash, <[u8; 32]>::from(Sha256::digest(retained)));
    }
}

#[test]
fn structured_assistant_payloads_and_literal_mime_examples() {
    let (_temp, store) = session();
    let example = "Use `data:image/png` or `data:image/png;base64,` as a prefix.";
    assert_eq!(store.handoff(example).text, example);
    let mut stream = crate::log_redaction::ImageStream::default();
    let mut text = String::new();
    for ch in example.chars() {
        text += &stream.filter(&ch.to_string());
    }
    text += &stream.finish();
    assert_eq!(text, example);
    let nested = json!({"examples":[{"type":"image","bytes":[234,235,236]}, {"imageBase64":"privatepayload"}],"summary":"keep me"}).to_string();
    let raw = json!({"item":{"type":"agentMessage","text":nested}});
    let mut stream = crate::log_redaction::ImageStream::default();
    for part in nested.as_bytes().chunks(3) {
        assert!(stream.filter(std::str::from_utf8(part).unwrap()).is_empty());
    }
    for log in [
        stream.finish(),
        crate::log_redaction::provider_log(&raw.to_string()),
        crate::artifacts::encode_transcript_event(&TranscriptEvent::agent(nested)).unwrap(),
    ] {
        assert!(
            !log.contains("234") && !log.contains("privatepayload") && log.contains("keep me"),
            "{log}"
        );
    }
}

#[test]
fn fragmented_resource_arrays_strip_image_blobs_but_keep_text_and_links() {
    use crate::log_redaction::ImageStream;
    let blocks = json!([
        {"type":"resource","resource":{"mimeType":"image/webp","blob":"privatepayload"}},
        {"type":"image","mimeType":"image/png","data":"otherpayload"},
        {"type":"text","text":"keep this"}
    ]);
    let text = serde_json::to_string_pretty(&blocks).unwrap();
    for split in 0..=text.len() {
        let mut stream = ImageStream::default();
        let mut retained = stream.filter(&text[..split]);
        retained += &stream.filter(&text[split..]);
        retained += &stream.finish();
        assert!(!retained.contains("privatepayload") && !retained.contains("otherpayload"));
        assert!(retained.contains("keep this"));
    }
    let mut stream = ImageStream::default();
    assert_eq!(stream.filter("["), "");
    assert_eq!(stream.filter("plot](file)"), "[plot](file)");
    assert!(stream.finish().is_empty());
}

#[test]
fn unavailable_streamed_local_is_retried_before_final_answer() {
    let (_temp, store) = session();
    let body = "![chart](missing.png)";
    let first = store.progress("m", &format!("{body}\n\n"), None).unwrap().1;
    assert!(store.resolve(first.current[0]).is_err());
    for tail in ["more", "more\n\ntext"] {
        let continued = format!("{body}\n\n{tail}\n\n");
        assert!(store.progress("m", &continued, None).is_none());
    }
    let failed = store.markdown("m".into(), body);
    assert_eq!(failed.current, first.current);
    assert!(failed.events.is_empty());
    assert_eq!(failed.text, body);
    assert!(store.resolve(failed.current[0]).is_err());
    assert_eq!(store.clipboard(failed.text, failed.current).unwrap(), body);
    fs::write(store.base.join("missing.png"), sample(ImageFormat::Png)).unwrap();
    let revised = format!("Updated {body}\n\n[![again](missing.png)](link)");
    let final_capture = store.markdown("m".into(), &revised);
    assert_eq!(final_capture.text, revised);
    assert_eq!(final_capture.current[0], first.current[0]);
    assert_eq!(final_capture.events.len(), 1);
    let entries = store.metadata(final_capture.current).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].digest, entries[1].digest);
    assert!(entries.iter().all(|m| m.available));
    assert_eq!(&revised[entries[0].placement.clone()], body);
    let manifest = store.manifest(&store.directory().unwrap()).unwrap();
    assert_eq!(manifest.entries.len(), 2);
    assert!(store.resolve(first.current[0]).is_ok());
}

#[test]
fn shared_destination_expansion_is_bounded() {
    let (_temp, store) = session();
    let text = format!(
        "before [{}](https://example.org/{}) after",
        "![x](a)".repeat(1000),
        "a".repeat(65536)
    );
    let capture = store.markdown("m".into(), &text);
    assert!(capture.current.is_empty() && capture.text.contains("Image unavailable"));
    assert!(capture.text.starts_with("before") && capture.text.contains("after"));
}

#[test]
fn summary_restores_provider_order_and_empty_correction_retires_markdown() {
    let (_temp, store) = session();
    let mut tracker = crate::codex_semantic::AssistantMessages::default();
    tracker.direct.bind("thread", "turn", None);
    let generation = |id, format| json!({"type":"imageGeneration","status":"completed","id":id,"result":STANDARD.encode(sample(format))});
    let a = generation("a", ImageFormat::Png);
    let b = generation("b", ImageFormat::Gif);
    let mut ids = Vec::new();
    for item in [
        b.clone(),
        json!({"type":"agentMessage","id":"reply","text":"![chart](gone.png)"}),
    ] {
        let events = tracker.observe_images(
            "item/completed",
            &json!({"threadId":"thread","turnId":"turn","item":item}),
            Some(&store),
        );
        ids.extend(events.iter().filter_map(reference));
    }
    let summary = json!({"threadId":"thread","turn":{"id":"turn","status":"completed","items":[a,b,{"type":"agentMessage","id":"reply","text":""}]}});
    let events = tracker.observe_images("turn/completed", &summary, Some(&store));
    ids.extend(events.iter().filter_map(reference));
    assert!(
        events
            .iter()
            .any(|e| crate::codex_semantic::assistant_marker(e) && e.body().is_empty())
    );
    let answer = tracker.image_answer().unwrap();
    assert!(answer.find(&ids[2].to_string()).unwrap() < answer.find(&ids[0].to_string()).unwrap());
    assert_eq!(store.metadata(ids.clone()).unwrap().len(), 2);
    let copied = store.clipboard("reply".into(), ids).unwrap();
    assert!(copied.find(".png)").unwrap() < copied.find(".gif)").unwrap());
}

#[test]
fn nested_linked_worktree_is_not_a_source_for_links_or_embeds() {
    let (_temp, store) = session();
    let nested = store.base.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(".git"), "gitdir: elsewhere").unwrap();
    let photo = nested.join("photo.png");
    fs::write(&photo, sample(ImageFormat::Png)).unwrap();
    for path in ["nested/photo.png", photo.as_str()] {
        assert!(store.legacy(path.to_owned()).is_err());
    }
    let capture = store.markdown("reply".into(), "![private](nested/photo.png)");
    assert!(store.resolve(capture.current[0]).is_err());
}

#[test]
fn current_external_images_require_local_regular_files_and_matching_formats() {
    let (_temp, store) = session();
    let root = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8Path::from_path(root.path()).unwrap();
    let record = store.session().unwrap();
    let catalog = display::Scope::Session(record.id, None)
        .load(&store.base)
        .unwrap();
    let source = |dest: &str| catalog.legacy(dest, Some(7), false).unwrap();
    for (ext, format) in [
        ("PNG", ImageFormat::Png),
        ("jpeg", ImageFormat::Jpeg),
        ("jpg", ImageFormat::Jpeg),
        ("gif", ImageFormat::Gif),
        ("webp", ImageFormat::WebP),
        ("bmp", ImageFormat::Bmp),
    ] {
        let path = root.join(format!("a test.{ext}"));
        fs::write(&path, sample(format)).unwrap();
        for dest in [
            path.as_str().replace(' ', "%20"),
            url::Url::from_file_path(&path).unwrap().into(),
        ] {
            let image = source(&dest);
            let (_, digest, _) = image.decode().unwrap();
            assert_eq!(image.viewer_path(Some(&digest)).unwrap().unwrap(), path);
        }
    }
    let png = sample(ImageFormat::Png);
    for name in [
        ".git/private.png",
        "sub/.forgra/tasks/file.png",
        "generated_images/no.png",
        "plain.svg",
        "linked/unauthorized.png",
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if name.starts_with("linked") {
            fs::write(root.join("linked/.git"), "gitdir: other").unwrap();
        }
        fs::write(&path, &png).unwrap();
        assert!(source(path.as_str()).decode().is_err(), "{name}");
        assert!(source(path.as_str()).viewer_path(None).is_err(), "{name}");
    }
    let path = root.join("bad.jpg");
    for bytes in [png.as_slice(), b"corrupt"] {
        fs::write(&path, bytes).unwrap();
        assert!(source(path.as_str()).decode().is_err());
        assert!(source(path.as_str()).viewer_path(None).is_err());
    }
    let alias = root.join("alias.png");
    fs::hard_link(root.join("a test.PNG"), &alias).unwrap();
    assert!(source(alias.as_str()).decode().is_err());
    for dest in [
        "file://server/share/x.png",
        "file:////server/share/x.png",
        r"\\server\share\x.png",
        "https://host/a.png",
        "C:relative.png",
        "%2e%2e/escape.png",
        "a%00.png",
    ] {
        assert!(source(dest).viewer_path(None).is_err(), "{dest}");
    }
}

#[cfg(windows)]
#[test]
fn rooted_windows_drive_table_images_capture_and_resolve() {
    let (_temp, store) = session();
    let shots = store.base.join("ui-diff").join("58255925");
    fs::create_dir_all(&shots).unwrap();
    let before = shots.join("before.png");
    let after = shots.join("after.png");
    fs::write(&before, sample(ImageFormat::Png)).unwrap();
    let mut different = Cursor::new(vec![]);
    DynamicImage::new_rgb8(4, 2)
        .write_to(&mut different, ImageFormat::Png)
        .unwrap();
    fs::write(&after, different.into_inner()).unwrap();
    let rooted = |path: &Utf8Path| format!("/{}", path.as_str().replace('\\', "/"));
    let after_slash = after.as_str().replace('\\', "/");
    let after_lower = format!(
        "/{}{}",
        after_slash[..1].to_ascii_lowercase(),
        &after_slash[1..]
    );
    let text = format!(
        "| # | Before | After |\n| --- | --- | --- |\n| 01 | ![01 before]({}) | ![01 after]({}) |",
        rooted(&before),
        after_lower
    );
    let capture = store.markdown("reply".into(), &text);
    assert_eq!(capture.current.len(), 2);
    assert_eq!(capture.events.len(), 2);
    let manifest = store.manifest(&store.directory().unwrap()).unwrap();
    assert_eq!(manifest.entries.len(), 2);
    for id in &capture.current {
        assert!(store.resolve(*id).is_ok());
    }
    for ok in [
        "/C:/docs/shot.png",
        "/c:/docs/shot.png",
        "/C:/docs/icon.svg",
        "/c:/docs/icon.svg#layer",
    ] {
        assert!(image_link(ok), "{ok}");
    }
    for bad in [
        "/C:relative.png",
        "%2FC:/docs/shot.png",
        "//C:/docs/shot.png",
        r"\C:\docs\shot.png",
        "/C%3A/docs/icon.svg",
        "/C:/docs/a.png:ads",
        "/C:/docs/readme.md",
    ] {
        assert!(!image_link(bad), "{bad}");
    }
}

#[cfg(windows)]
#[test]
fn rooted_windows_drive_current_images_resolve_and_reject_unsafe_forms() {
    let (_temp, store) = session();
    let root = crate::test_support::TestTempDir::new().unwrap();
    let root = Utf8Path::from_path(root.path()).unwrap();
    let record = store.session().unwrap();
    let catalog = display::Scope::Session(record.id, None)
        .load(&store.base)
        .unwrap();
    let source = |dest: &str| catalog.legacy(dest, Some(7), false).unwrap();
    for (ext, format) in [
        ("PNG", ImageFormat::Png),
        ("jpeg", ImageFormat::Jpeg),
        ("jpg", ImageFormat::Jpeg),
        ("gif", ImageFormat::Gif),
        ("webp", ImageFormat::WebP),
        ("bmp", ImageFormat::Bmp),
    ] {
        let path = root.join(format!("shot.{ext}"));
        fs::write(&path, sample(format)).unwrap();
        let rooted = format!("/{}", path.as_str().replace('\\', "/"));
        let image = source(&rooted);
        let (_, digest, _) = image.decode().unwrap();
        assert_eq!(image.viewer_path(Some(&digest)).unwrap().unwrap(), path);
    }
    let path = root.join("a.png");
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let slash = path.as_str().replace('\\', "/");
    let drive = &slash[..1];
    let rooted = format!("/{slash}");
    let lower_rooted = format!("/{}{}", drive.to_ascii_lowercase(), &slash[1..]);
    let (_, digest, _) = source(&lower_rooted).decode().unwrap();
    assert_eq!(
        source(&lower_rooted)
            .viewer_path(Some(&digest))
            .unwrap()
            .unwrap(),
        path
    );
    let tail = &slash[2..];
    for dest in [
        format!("{rooted}:ads"),
        format!("/{drive}%3A{tail}"),
        format!("{drive}%3A{tail}"),
        format!("%2F{slash}"),
        format!("/{drive}:%2F{}", &slash[3..]),
        format!("/{}", path.as_str()),
        format!("//{slash}"),
        format!(r"\{}", path.as_str()),
        format!("/{drive}:relative.png"),
        "/etc/passwd.png".into(),
    ] {
        assert!(source(&dest).decode().is_err(), "{dest}");
        assert!(source(&dest).viewer_path(None).is_err(), "{dest}");
    }
}

#[cfg(windows)]
#[test]
fn rooted_windows_drive_generation_path_matches_verified_codex_path() {
    let (_temp, store) = session();
    let home = crate::test_support::TestTempDir::new().unwrap();
    let home = Utf8Path::from_path(home.path()).unwrap();
    let thread = Uuid::new_v4();
    let dir = home.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("chart.png");
    fs::write(&file, sample(ImageFormat::Png)).unwrap();
    let slash = file.as_str().replace('\\', "/");
    let drive = &slash[..1];
    let rooted = format!("/{slash}");
    let lower_rooted = format!("/{}{}", drive.to_ascii_lowercase(), &slash[1..]);
    let early = store.markdown("early".into(), &format!("![plot]({rooted})"));
    assert!(store.resolve(early.current[0]).is_err());

    let mut direct = DirectImages::default();
    direct.bind(&thread.to_string(), "t", Some(home.to_owned()));
    let params = json!({"threadId":thread,"turnId":"t","turn":{"id":"t"}});
    let item = json!({"type":"imageGeneration","status":"completed",
        "id":"a","savedPath":file,"fileId":"f"});
    let event = direct.codex_item(&store, &params, &item, true).unwrap();
    assert_eq!(
        super::provider::generation_path(&rooted).as_deref(),
        Some(file.as_path())
    );
    assert_eq!(
        super::provider::generation_path(&lower_rooted).as_deref(),
        Some(file.as_path())
    );
    for encoded in [format!("/{drive}%3A{}", &slash[2..]), format!("%2F{slash}")] {
        assert_ne!(
            super::provider::generation_path(&encoded).as_deref(),
            Some(file.as_path()),
            "{encoded}"
        );
    }
    assert!(store.resolve(early.current[0]).is_ok());
    fs::remove_file(&file).unwrap();
    let reused = store.markdown("reply".into(), &format!("![plot]({lower_rooted})"));
    assert!(store.resolve(reused.current[0]).is_ok());
    let download = format!("See [the plot]({rooted})");
    let copied = store.clipboard(download.clone(), vec![id(&event)]).unwrap();
    assert_eq!(copied, download);
}

fn match_char_literal(source: &str, quote_pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut j = quote_pos + 1;
    if j >= len || bytes[j] == b'\'' || bytes[j] == b'\n' {
        return None;
    }
    if bytes[j] == b'\\' {
        j += 2;
        while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' {
            j += 1;
        }
        return (j < len && bytes[j] == b'\'').then_some(j + 1);
    }
    let ch = source[j..].chars().next()?;
    let after = j + ch.len_utf8();
    (after < len && bytes[after] == b'\'').then_some(after + 1)
}

fn strip_rust_comments_and_literals(source: &str) -> String {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';

    while i < len {
        let b = bytes[i];
        // Line comment.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            out.push(' ');
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }

        let prev_is_ident = i > 0 && is_ident(bytes[i - 1]);

        // Raw string literals (r"...", r#"..."#, br#"..."#, cr#"..."#).
        if !prev_is_ident {
            let prefix_len = if b == b'r' {
                Some(1)
            } else if (b == b'b' || b == b'c') && i + 1 < len && bytes[i + 1] == b'r' {
                Some(2)
            } else {
                None
            };
            if let Some(plen) = prefix_len {
                let mut j = i + plen;
                let mut hashes = 0usize;
                while j < len && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < len && bytes[j] == b'"' {
                    j += 1;
                    out.push(' ');
                    while j < len {
                        if bytes[j] == b'"' {
                            let mut k = j + 1;
                            let mut matched = 0usize;
                            while matched < hashes && k < len && bytes[k] == b'#' {
                                matched += 1;
                                k += 1;
                            }
                            if matched == hashes {
                                j = k;
                                break;
                            }
                        }
                        if bytes[j] == b'\n' {
                            out.push('\n');
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
            }
        }

        // Byte or C string literal (b"...", c"...").
        if !prev_is_ident && (b == b'b' || b == b'c') && i + 1 < len && bytes[i + 1] == b'"' {
            i += 2;
            out.push(' ');
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }

        // Regular string literal.
        if b == b'"' {
            i += 1;
            out.push(' ');
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }

        // Byte char literal (b'...').
        if !prev_is_ident
            && b == b'b'
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && let Some(end) = match_char_literal(source, i + 1)
        {
            out.push(' ');
            i = end;
            continue;
        }

        // Char literal (distinguished from lifetimes).
        if b == b'\''
            && let Some(end) = match_char_literal(source, i)
        {
            out.push(' ');
            i = end;
            continue;
        }

        let ch = source[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_boundary_violations(source: &str) -> Vec<String> {
    let stripped = strip_rust_comments_and_literals(source);
    let mut violations = Vec::new();

    let forbidden = [
        concat!("rata", "tui"),
        concat!("cross", "term"),
        concat!("tui_", "term"),
        concat!("Tui", "App"),
    ];
    for token in stripped.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if forbidden.contains(&token) {
            violations.push(format!("forbidden identifier `{token}`"));
        }
    }

    let compact: String = stripped
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if compact.contains(concat!("::", "*")) {
        violations.push("wildcard import glob".into());
    }
    if compact.contains(concat!("super:", ":super")) {
        violations.push("relative multi-parent traversal".into());
    }

    // Catch braced wildcard imports such as `use foo::{*};`.
    let bytes = stripped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let at_word_start =
            i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if at_word_start
            && bytes[i..].starts_with(b"use")
            && bytes.get(i + 3).is_some_and(u8::is_ascii_whitespace)
        {
            let start = i;
            i += 3;
            while i < bytes.len() && bytes[i] != b';' {
                i += 1;
            }
            if stripped[start..i].contains('*') {
                violations.push("wildcard use statement".into());
            }
        }
        i += 1;
    }

    violations
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn image_history_has_zero_tui_framework_imports_and_no_wildcards() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root_file = manifest_dir
        .join("src")
        .join("tui")
        .join("image_history.rs");
    let sub_dir = manifest_dir.join("src").join("tui").join("image_history");
    let mut files = vec![root_file];
    collect_rs_files(&sub_dir, &mut files);
    assert!(
        files.len() >= 9,
        "expected facade and submodules, found {}",
        files.len()
    );
    for path in files {
        let content = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let violations = find_boundary_violations(&content);
        assert!(
            violations.is_empty(),
            "boundary violations in {}: {violations:?}",
            path.display()
        );
    }
}

#[test]
fn image_history_boundary_scanner_catches_forbidden_tokens_and_wildcards() {
    let rt = concat!("rata", "tui");
    let ct = concat!("cross", "term");
    let tt = concat!("tui_", "term");
    let ta = concat!("Tui", "App");
    let glob = concat!("::", "*");
    let multi_super = concat!("super:", ":super");

    // Comments and literals must not trigger false positives.
    let clean = format!(
        "// {rt} {ct} {tt} {ta} use super{glob}; {multi_super}::x\n\
         /* outer /* nested {rt} {glob} */ {ct} */\n\
         const A: &str = \"{rt} {ct} \\\" {tt} {ta} {glob}\";\n\
         const B: &str = r#\"{rt} {glob} {multi_super}\"#;\n\
         const C: &[u8] = b\"{ct} {glob}\";\n\
         const D: &std::ffi::CStr = c\"{tt} {ta}\";\n\
         const E: char = '\"';\n\
         fn ok<'a>(x: &'a usize) -> usize {{ *x * 2 }}\n"
    );
    assert!(
        find_boundary_violations(&clean).is_empty(),
        "unexpected violations: {:?}",
        find_boundary_violations(&clean)
    );

    // Code references after char literals and lifetimes must still be caught.
    for sample_code in [
        format!("use {rt}::text::Line;"),
        format!("use {ct}::event::KeyCode;"),
        format!("use {tt}::widget::Screen;"),
        format!("fn f<'a>(_: &'a {ta}) {{}}"),
        format!("const Q: char = '\"'; use super{glob};"),
        format!("use foo::bar{glob};"),
        "use foo::{*};".to_owned(),
        format!("use {multi_super}::tasks::COPY_LIMIT;"),
    ] {
        assert!(
            !find_boundary_violations(&sample_code).is_empty(),
            "expected violation for: {sample_code}"
        );
    }
}

#[test]
#[should_panic(expected = "synchronous I/O during UI processing")]
fn source_direct_respects_guarded_fs_tripwire() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let target = base.join("img.png");
    let _guard = crate::tui::guarded_fs::forbid_io();
    let _ = super::source::direct(base, &target);
}

#[test]
#[should_panic(expected = "synchronous I/O during UI processing")]
fn source_read_respects_guarded_fs_tripwire() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let path = base.join("sample.png");
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let _ = super::source::read(base, &path);
}

#[test]
#[should_panic(expected = "synchronous I/O during UI processing")]
fn transfer_inherited_respects_guarded_fs_tripwire() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let session_id = Uuid::new_v4();
    let images_dir = interactive_session_dir(base, session_id).join("images");
    fs::create_dir_all(&images_dir).unwrap();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let _ = ImageStore::inherited(base, session_id);
}

#[test]
#[should_panic(expected = "synchronous I/O during UI processing")]
fn cleanup_respects_guarded_fs_tripwire() {
    let temp = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8Path::from_path(temp.path()).unwrap();
    let session_id = Uuid::new_v4();
    let images_dir = interactive_session_dir(base, session_id).join("images");
    fs::create_dir_all(&images_dir).unwrap();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let _ = super::cleanup(base, session_id);
}

#[test]
#[should_panic(expected = "synchronous I/O during UI processing")]
fn background_dispatch_respects_guarded_fs_tripwire() {
    let (_temp, store) = session();
    let _guard = crate::tui::guarded_fs::forbid_io();
    let _ = store.resolve(Uuid::new_v4());
}

#[test]
fn crate_exports_remain_accessible() {
    use crate::tui::image_history::{
        Capture, DirectImages, ImageStore, MAX_STREAM_BYTES, METHOD, Provenance, Resolved,
        ValidatedImage, read_and_validate_image, reference,
        tests::{execution as test_execution, session as test_session},
    };

    assert_eq!(METHOD, "forgra/image");
    const { assert!(MAX_STREAM_BYTES > 32 * 1024 * 1024) };

    let (_temp, store): (_, ImageStore) = test_session();
    let capture: Capture = store.markdown("export-check".into(), "plain text");
    assert_eq!(capture.text, "plain text");
    assert!(capture.events.is_empty());

    let (exec_store, markdown): (ImageStore, String) = test_execution(&store.base, "plan");
    let exec_capture: Capture = exec_store.markdown("exec-check".into(), &markdown);
    assert_eq!(exec_capture.events.len(), 1);
    let ref_id = reference(&exec_capture.events[0]).expect("image reference event");
    let resolved: Resolved = exec_store.resolve(ref_id).unwrap();
    assert_eq!(resolved.provenance, Provenance::Saved);

    let sample_path = store.base.join("export-sample.png");
    fs::write(&sample_path, sample(ImageFormat::Png)).unwrap();
    let validated: ValidatedImage = read_and_validate_image(&store.base, &sample_path).unwrap();
    assert_eq!(validated.extension, "png");
    assert_eq!((validated.width, validated.height), (3, 2));

    let direct = DirectImages::default();
    assert!(direct.answer().is_none());
}
