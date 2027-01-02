use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use image_history::tests::sample;
use ratatui::backend::TestBackend;

fn setup() -> (
    crate::test_support::TestTempDir,
    Utf8PathBuf,
    Scope,
    image_history::ImageStore,
) {
    let dir = crate::test_support::TestTempDir::new().unwrap();
    let base = Utf8PathBuf::from_path_buf(dir.path().to_owned()).unwrap();
    let (store, _) = image_history::tests::execution(&base, "plan");
    let task = fs::read_dir(tasks_root(&base))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap()
        .parse()
        .unwrap();
    (dir, base, Scope::Step(task, "plan".into(), Some(1)), store)
}

fn input(bytes: Vec<u8>) -> String {
    format!("![chart](data:image/png;base64,{})", STANDARD.encode(bytes))
}

fn doc(text: &str) -> MarkdownPreviewText {
    assistant_preview(
        text,
        ThemePalette::default(),
        MarkdownPreviewOptions {
            max_width: Some(30),
            ..Default::default()
        },
    )
}

#[test]
fn metadata_and_formats() {
    let (_dir, base, scope, store) = setup();
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Gif,
        ImageFormat::Bmp,
    ] {
        store.markdown(format!("{format:?}"), &input(sample(format)));
    }
    let catalog = scope.load(&base).unwrap();
    assert_eq!(catalog.entries.len(), 5);
    for entry in catalog.entries {
        assert_eq!(entry.dimensions, Some((3, 2)));
        let source = entry.original_ref();
        let (_, digest, _) = source.decode().unwrap();
        assert_eq!(digest, entry.digest.unwrap());
        let path = source.viewer_path(None).unwrap().unwrap();
        fs::write(path, b"damaged").unwrap();
        assert!(source.decode().is_err());
        assert!(source.viewer_path(None).is_err());
    }
    // A metadata lookup must not open or decode these damaged originals.
    assert!(
        scope
            .load(&base)
            .unwrap()
            .entries
            .iter()
            .all(|m| m.available)
    );
}

#[test]
fn animated_preview_is_first_frame_and_never_enlarges() {
    let (_dir, base, scope, store) = setup();
    let mut bytes = vec![];
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder
                .encode_frame(image::Frame::new(RgbaImage::from_pixel(4, 4, Rgba(color))))
                .unwrap();
        }
    }
    store.markdown("animated".into(), &input(bytes));
    let entry = scope.load(&base).unwrap().entries.remove(0);
    let format = Images::new(ModelImages::Blocks).format(Rect::new(0, 0, 80, 25));
    let p = Prepared::new(&entry.original_ref(), format).unwrap();
    assert_eq!(p.blocks, vec![([255, 0, 0], [255, 0, 0])]);
    assert_eq!(
        format.fit((900, 900)).unwrap().size,
        ratatui::layout::Size::new(20, 10)
    );
    assert_eq!(
        Format { width: 1, ..format }
            .fit((200, 100))
            .unwrap()
            .size
            .width,
        1
    );
    assert!(
        Format {
            height: 2,
            ..format
        }
        .fit((2, 2))
        .is_none()
    );
}

#[test]
fn paragraph_links_duplicates_labels_and_selection() {
    let (_dir, base, scope, store) = setup();
    let chart = input(sample(ImageFormat::Png));
    let capture=store.markdown("a".into(),&format!("first {chart} and {chart} last\n\nnext [{chart}](https://example.org)\n\n![remote](https://pictures.invalid/a.png)"));
    let area = Rect::new(0, 0, 30, 20);
    let body = SelectableTextBody::from_markdown_preview(doc(&capture.text), 30);
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&body.documents);
    let mut images = Images::new(ModelImages::Auto);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    for mode in [ModelImages::Auto, ModelImages::Blocks, ModelImages::Labels] {
        images.mode = mode;
        let mut view = body.clone();
        let projection = images.project(&slots, scope.clone(), area, body.row_count());
        assert_eq!(projection.placements.len(), 4);
        assert_eq!(
            projection
                .placements
                .iter()
                .filter(|p| p.key.is_some())
                .count(),
            if mode == ModelImages::Labels { 0 } else { 2 }
        );
        let placement = &projection.placements[0];
        assert!(view.rows[placement.at - 1].text.contains("last"));
        assert!(
            matches!(&projection.placements[2].action,Action::Navigate(dest, None) if dest=="https://example.org")
        );
        assert!(
            projection.placements[3]
                .label
                .as_ref()
                .unwrap()
                .contains("pictures.invalid")
        );
        view.insert_images(projection, area.width);
        let (anchor, focus) = view.select_all_positions().unwrap();
        let selected = view
            .selected_text(SelectableTextRange { anchor, focus })
            .unwrap();
        assert!(selected.contains(&capture.text), "{selected:?}");
        assert!(!selected.contains('▀'));
    }
}

#[test]
fn only_assistant_messages_supply_markdown_image_slots() {
    use crate::artifacts::TranscriptEvent;
    let markdown = "![plot](plot.png)";
    let stdout = serde_json::json!({"summary":markdown}).to_string();
    let mut events = vec![
        codex_session_prompt_marker_event(2, markdown).unwrap(),
        TranscriptEvent::tool_output(Some("harness/stdout".into()), None, &stdout),
        TranscriptEvent::tool_output(Some("workflow/stdout".into()), None, &stdout),
        TranscriptEvent::tool_output(Some("read_file".into()), None, markdown),
        TranscriptEvent::agent(format!("\x60{markdown}\x60\n\n```\n[plot](plot.png)\n```")),
    ];
    let render = |events: &[TranscriptEvent]| {
        render_semantic_transcript_with_options(
            events,
            &Default::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(Default::default()),
                ..Default::default()
            },
        )
    };
    let logs = render(&events);
    assert!(logs.positions.images.empty());
    assert!(
        logs.text
            .lines
            .iter()
            .any(|l| l.to_string().contains("plot"))
    );
    events.push(TranscriptEvent::agent(markdown));
    assert!(!render(&events).positions.images.empty());
}

#[test]
fn image_history_structured_replies_render_each_captured_field_once() {
    use crate::artifacts::TranscriptEvent;
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let path = root.join("validation.png");
    fs::write(&path, sample(ImageFormat::Bmp)).unwrap();
    let mut value = serde_json::json!({
        "summary": format!("Completed {}", input(sample(ImageFormat::Png))),
        "validation_summary": "Checked ![local](validation.png)",
        "blockers": [
            {"issue": format!("Finding {}", input(sample(ImageFormat::Gif)))},
            {"issue": "Another [example](second.png)"}
        ],
        "changed_files": ["![ignored](ignored.png)"]
    });
    let raw = crate::log_redaction::redact_transcript_text(&value.to_string());
    let mut fields = vec![];
    store.prose(&mut value, &mut fields);
    fs::remove_file(path).unwrap();
    let catalog = Arc::new(scope.load(root).unwrap());
    let mut acp = vec![TranscriptEvent::agent(&raw)];
    acp.extend(fields.clone());
    let mut codex = acp.clone();
    codex[0] = TranscriptEvent::tool_output(
        Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
        None,
        raw,
    )
    .with_item_id(Some("original".into()))
    .with_status(Some("0".into()));
    let ids = fields.iter().filter_map(image_history::reference).collect();
    let mut muse = vec![TranscriptEvent::agent(value.to_string())];
    muse.extend(store.recovered_events(ids).unwrap());
    for events in [codex, acp, muse] {
        let rendered = render_semantic_transcript_with_options(
            &events,
            &Default::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(Default::default()),
                ..Default::default()
            },
        );
        let text = rendered.text.to_string();
        for label in ["Completed", "Checked", "Finding", "Another", "second.png"] {
            assert_eq!(text.matches(label).count(), 1, "{text}");
        }
        assert!(!text.contains("ignored.png"));
        let slots = rendered.positions.images;
        assert_eq!(slots.receipts.len(), 3);
        let mut images = Images::new(ModelImages::Blocks);
        images
            .catalogs
            .insert(slots.index(scope.clone()), Ok(catalog.clone()));
        let layout = images.project(
            &slots,
            scope.clone(),
            Rect::new(0, 0, 50, 30),
            rendered.text.lines.len(),
        );
        assert_eq!(layout.placements.len(), 4, "{text}");
        assert!(layout.placements.iter().all(|p| p.key.is_some()), "{text}");
    }
}

#[test]
fn late_definition_keeps_both_images_in_the_same_markdown_document() {
    let prefix = "![first](a.png) and ![second][b]\n\n";
    let definition = "[b]: b.gif\n\n";
    for streamed in [true, false] {
        let (temp, store) = image_history::tests::session();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let record = load_interactive_sessions(root).unwrap().remove(0);
        let scope = Scope::Session(record.id, None);
        fs::write(root.join("a.png"), sample(ImageFormat::Png)).unwrap();
        fs::write(root.join("b.gif"), sample(ImageFormat::Gif)).unwrap();
        let mut messages = crate::codex_semantic::AssistantMessages::default();
        let mut events = messages.observe_images(
            "item/agentMessage/delta",
            &serde_json::json!({"itemId":"m","delta":prefix}),
            Some(&store),
        );
        assert_eq!(
            events.iter().filter_map(image_history::reference).count(),
            1
        );
        let (method, params) = if streamed {
            (
                "item/agentMessage/delta",
                serde_json::json!({"itemId":"m","delta":definition}),
            )
        } else {
            (
                "item/completed",
                serde_json::json!({"item":{
                    "type":"agentMessage","id":"m","text":format!("{prefix}{definition}")
                }}),
            )
        };
        events.extend(messages.observe_images(method, &params, Some(&store)));
        let rendered = render_semantic_transcript_with_options(
            &events,
            &Default::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(Default::default()),
                ..Default::default()
            },
        );
        let slots = rendered.positions.images;
        assert_eq!(slots.receipts.len(), 2);
        let mut images = Images::new(ModelImages::Blocks);
        images.catalogs.insert(
            slots.index(scope.clone()),
            Ok(Arc::new(scope.load(root).unwrap())),
        );
        let layout = images.project(&slots, scope.clone(), Rect::new(0, 0, 40, 12), 1);
        assert_eq!(layout.placements.len(), 2);
        assert!(layout.placements.iter().all(|p| p.key.is_some()));
    }
}

#[test]
fn direct_offsets_survive_folded_tool_updates() {
    use crate::artifacts::TranscriptEvent;
    let id = Uuid::new_v4();
    let command = |method: &str| {
        TranscriptEvent::tool_output(Some(method.into()), Some("command".into()), "")
            .with_item_id(Some("run".into()))
    };
    let events = [
        command("item/started"),
        TranscriptEvent::tool_output(Some(image_history::METHOD.into()), None, "")
            .with_item_id(Some(id.to_string())),
        TranscriptEvent::agent("Béfo"),
        command("item/commandExecution/outputDelta"),
        TranscriptEvent::agent("re:after"),
    ];
    let offsets = BTreeMap::from([(id, "Béfore:".len())]);
    let render = render_semantic_transcript_with_options(
        &events,
        &Default::default(),
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            agent_markdown: Some(Default::default()),
            direct_offsets: Some(&offsets),
            ..Default::default()
        },
    );
    let row = render.positions.images.receipts[0].0;
    assert_eq!(render.text.lines[row - 1].to_string(), "Béfore:");
    assert_eq!(render.text.lines[row].to_string(), "after");
}

#[test]
fn result_download_links_and_direct_generations() {
    let (_dir, base, scope, store) = setup();
    let mut provider = image_history::DirectImages::default();
    let mut ids = vec![];
    for format in [ImageFormat::Png, ImageFormat::Bmp, ImageFormat::Png] {
        let event=provider.acp(&store,"OpenCode",&serde_json::json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(sample(format))}),ids.len()).unwrap();
        ids.push(image_history::reference(&event).unwrap());
    }
    let mut images = Images::new(ModelImages::Blocks);
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc("[download](sample.png)"))]);
    let catalog = Arc::new(scope.load(&base).unwrap());
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(catalog.clone()));
    let rect = Rect::new(0, 0, 30, 20);
    let result = images.project(&slots, scope.clone(), rect, 5);
    assert_eq!(result.placements.len(), 3);
    assert!(
        result.placements[0]
            .key
            .as_ref()
            .unwrap()
            .source
            .current_file()
    );
    for (i, p) in result.placements[1..].iter().enumerate() {
        assert_eq!(p.at, 5);
        assert_eq!(
            p.key.as_ref().unwrap().source,
            catalog.entries[i].original_ref()
        );
    }
    slots.result = false;
    slots.receipts = ids.into_iter().enumerate().collect();
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(catalog));
    let transcript = images.project(&slots, scope, rect, 5);
    assert_eq!(
        transcript
            .placements
            .iter()
            .map(|p| p.at)
            .collect::<Vec<_>>(),
        [0, 1, 1]
    );
}

#[test]
fn bounded_queue_stale_results_and_lru() {
    let (_dir, base, scope, store) = setup();
    store.markdown("a".into(), &input(sample(ImageFormat::Png)));
    let source = scope.load(&base).unwrap().entries[0].original_ref();
    let mut images = Images::new(ModelImages::Auto);
    let key = |n| Preview {
        source: source.clone(),
        format: Images::new(ModelImages::Auto).format(Rect::new(0, 0, n, 40)),
    };
    for n in 1..=20 {
        for _ in 0..2 {
            images.queue.request(Job::Preview(key(n)), false)
        }
    }
    images.queue.request(Job::Preview(key(21)), true);
    assert_eq!(images.queue.pending.len(), 8);
    assert_eq!(images.queue.pending.front(), Some(&Job::Preview(key(21))));
    images.begin(IconMode::Ascii);
    images.publish(Publication {
        worker: 0,
        generation: 0,
        job: Job::Preview(key(21)),
        result: Err("obsolete".into()),
    });
    assert!(images.failures.is_empty());
    let mut cache = Cache::default();
    let preview = || Prepared {
        blocks: Vec::with_capacity(LIMIT / 16),
        native: None,
        dimensions: (1, 1),
        digest: String::new(),
        current_file: false,
    };
    cache.insert(key(1), preview());
    cache.insert(key(2), preview());
    assert!(cache.get(&key(1)).is_some());
    cache.insert(key(3), preview());
    assert!(cache.get(&key(2)).is_none() && cache.get(&key(1)).is_some());
    assert!(cache.used <= LIMIT);
}

#[test]
fn native_overlay_clipping_restore_and_cleanup() {
    let (_dir, base, scope, store) = setup();
    let mut png = Cursor::new(vec![]);
    let frame = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([255, 127, 0, 255])));
    frame.write_to(&mut png, ImageFormat::Png).unwrap();
    let captured = store.markdown("chart".into(), &input(png.into_inner()));
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&captured.text))]);
    let mut images = Images::new(ModelImages::Auto);
    let area = Rect::new(0, 0, 30, 12);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    for proto in [Protocol::Sixel, Protocol::Iterm, Protocol::Kitty] {
        images.native = Some(proto);
        images.catalogs.insert(
            slots.index(scope.clone()),
            Ok(Arc::new(scope.load(&base).unwrap())),
        );
        let layout = images.project(&slots, scope.clone(), area, 1);
        let key = layout.placements[0].key.clone().unwrap();
        let preview = Prepared::from_frame(frame.clone(), String::new(), key.format).unwrap();
        assert!(preview.native.is_some());
        images.cache.insert(key, preview);
        for (top, covered) in [(0, false), (2, false), (0, true), (0, false)] {
            terminal
                .draw(|f| {
                    images.begin(IconMode::Unicode);
                    images.paint(f, area, top, &layout, false);
                    if covered {
                        f.render_widget(Clear, Rect::new(1, 2, 2, 2))
                    }
                    images.finish(f);
                    assert_eq!(images.hit(1, 2, false).is_none(), covered);
                    let first = f.buffer_mut()[(0, 1)].symbol();
                    if top > 0 || covered {
                        assert_eq!(first, "▀")
                    } else {
                        assert!(first.contains('\x1b'))
                    }
                })
                .unwrap();
        }
        terminal
            .draw(|f| {
                images.begin(IconMode::Unicode);
                images.finish(f);
            })
            .unwrap();
    }
    assert!(images.graphics.cleanup.contains("a=d,d=I"));
}

#[test]
fn kitty_split_panes_have_independent_placements_and_cleanup() {
    let (_dir, base, scope, store) = setup();
    let capture = store.markdown("m".into(), &input(sample(ImageFormat::Png)));
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&capture.text))]);
    let mut images = Images::new(ModelImages::Auto);
    images.native = Some(Protocol::Kitty);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let left = Rect::new(0, 0, 30, 12);
    let right = Rect::new(30, 0, 30, 12);
    let layout = images.project(&slots, scope, left, 1);
    let key = layout.placements[0].key.clone().unwrap();
    let prepared = Prepared::new(&key.source, key.format).unwrap();
    images.cache.insert(key, prepared);
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    let mut draw = |both| {
        let mut symbols = Vec::new();
        terminal
            .draw(|frame| {
                images.begin(IconMode::Unicode);
                if both {
                    images.paint(frame, left, 0, &layout, false);
                }
                images.paint(frame, right, 0, &layout, false);
                images.finish(frame);
                for x in [0, 30] {
                    symbols.push(frame.buffer_mut()[(x, 1)].symbol().to_owned());
                }
            })
            .unwrap();
        symbols
    };
    let first = draw(true);
    assert_ne!(first[0], first[1]);
    assert_eq!(first, draw(true));
    assert_eq!(draw(false)[1], first[1]);
    for (i, data) in first.iter().enumerate() {
        let id = data.split_once("i=").unwrap().1.split(',').next().unwrap();
        assert!(id.parse::<u32>().is_ok());
        assert_eq!(images.graphics.cleanup.contains(id), i == 0);
    }
}

#[test]
fn late_generation_replaces_the_error_on_an_image_only_reply() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let home = crate::test_support::TestTempDir::new().unwrap();
    let home = Utf8Path::from_path(home.path()).unwrap();
    let thread = Uuid::new_v4();
    let dir = home.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("chart.png");
    let text = format!("![plot]({})", url::Url::from_file_path(&file).unwrap());
    let capture = store.markdown("reply".into(), &text);
    assert_eq!(capture.text, text);
    let mut slots = Slots::default();
    slots.collect_message(&[(0, doc(&capture.text))], Some("reply"), None, 1);
    slots.receipts.push((1, capture.current[0]));
    let project = |slots: &Slots| {
        let mut images = Images::new(ModelImages::Auto);
        images.catalogs.insert(
            slots.index(scope.clone()),
            Ok(Arc::new(scope.load(root).unwrap())),
        );
        images.project(slots, scope.clone(), Rect::new(0, 0, 30, 10), 1)
    };
    let before = project(&slots);
    assert!(
        before.placements[0]
            .label
            .as_ref()
            .unwrap()
            .contains("unavailable")
    );
    fs::write(&file, sample(ImageFormat::Png)).unwrap();
    let mut provider = image_history::DirectImages::default();
    provider.bind(&thread.to_string(), "t", Some(home.to_owned()));
    let event = provider
        .codex_item(
            &store,
            &serde_json::json!({"threadId":thread,"turn":{"id":"t"}}),
            &serde_json::json!({"type":"imageGeneration","status":"completed",
                "id":"a","savedPath":file,"fileId":"f"}),
            true,
        )
        .unwrap();
    let id = image_history::reference(&event).unwrap();
    slots.receipts.push((1, id));
    fs::remove_file(file).unwrap();
    let after = project(&slots);
    assert_eq!(after.placements.len(), 1);
    assert!(
        after.placements[0]
            .key
            .as_ref()
            .unwrap()
            .source
            .decode()
            .is_ok()
    );
    assert_eq!(
        store
            .clipboard(text.clone(), vec![capture.current[0], id])
            .unwrap(),
        text
    );
}

#[test]
fn missing_snapshot_labels_the_verified_current_file() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let path = root.join("plot.png");
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let saved = store.markdown("reply".into(), "![plot](plot.png)");
    let catalog = scope.load(root).unwrap();
    let source = catalog.entries[0].original_ref();
    fs::remove_file(source.viewer_path(None).unwrap().unwrap()).unwrap();
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&saved.text))]);
    let mut images = Images::new(ModelImages::Blocks);
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(Arc::new(catalog)));
    let area = Rect::new(0, 0, 40, 12);
    let initial = images.project(&slots, scope.clone(), area, 1);
    let key = initial.placements[0].key.clone().unwrap();
    let prepared = Prepared::new(&key.source, key.format).unwrap();
    let job = Job::Preview(key);
    images.queue.wanted.insert(job.clone());
    images.publish(Publication {
        worker: 0,
        generation: 0,
        job,
        result: Ok(Output::Preview(prepared)),
    });
    assert!(!initial.current(&images, area));
    let ready = images.project(&slots, scope, area, 1);
    assert_eq!(ready.placements[0].label.as_deref(), Some("[current file]"));
    assert_eq!(source.viewer_path(None).unwrap(), Some(path.clone()));
    fs::write(path, sample(ImageFormat::Bmp)).unwrap();
    assert!(source.viewer_path(None).is_err());
}

#[test]
fn legacy_preview_checks_current_digest_before_viewer() {
    let (temp, _store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let mut record = load_interactive_sessions(root).unwrap().remove(0);
    record.turns[0].turn_generation = None;
    save_interactive_session(root, &record).unwrap();
    let scope = Scope::Session(record.id, None);
    let path = root.join("photo.png");
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let source = scope
        .load(root)
        .unwrap()
        .legacy("photo.png", None, false)
        .unwrap();
    let (_, digest, _) = source.decode().unwrap();
    let mut data = Cursor::new(vec![]);
    DynamicImage::new_rgb8(7, 8)
        .write_to(&mut data, ImageFormat::Png)
        .unwrap();
    fs::write(&path, data.into_inner()).unwrap();
    assert_eq!(source.viewer_path(Some(&digest)).unwrap(), None);
    let (_, new, _) = source.decode().unwrap();
    assert_eq!(source.viewer_path(Some(&new)).unwrap(), Some(path));
    record.turns[0].turn_generation = Some(72);
    save_interactive_session(root, &record).unwrap();
    assert!(source.viewer_path(Some(&new)).is_err());
}

#[test]
fn ascii_fallback_and_manifest_failure() {
    let (_dir, base, scope, store) = setup();
    let text = format!("{} and ![broken](no.png)", input(sample(ImageFormat::Png)));
    let captured = store.markdown("msg".into(), &text);
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&captured.text))]);
    let mut images = Images::new(ModelImages::Blocks);
    let area = Rect::new(0, 0, 30, 12);
    images.begin(IconMode::Ascii);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let layout = images.project(&slots, scope, area, 1);
    let p = &layout.placements[0];
    assert!(
        layout.placements[1]
            .label
            .as_ref()
            .unwrap()
            .contains("unavailable")
    );
    let key = p.key.clone().unwrap();
    let pic = Prepared::new(&key.source, key.format).unwrap();
    images.cache.insert(key, pic);
    let mut terminal = Terminal::new(TestBackend::new(30, 12)).unwrap();
    terminal
        .draw(|frame| {
            images.paint(frame, area, 0, &layout, false);
            images.finish(frame);
            let cell = &frame.buffer_mut()[(0, p.at as u16)];
            assert_eq!(cell.symbol(), " ");
            assert_eq!(cell.bg, Color::Rgb(0, 0, 0));
        })
        .unwrap();
}

#[test]
fn failed_preview_stays_actionable_without_a_redraw_loop() {
    let (_dir, base, scope, store) = setup();
    let capture = store.markdown(
        "m".into(),
        &format!("[{}](#after)\n\n# After", input(sample(ImageFormat::Png))),
    );
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&capture.text))]);
    let mut images = Images::new(ModelImages::Blocks);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let area = Rect::new(0, 0, 30, 12);
    let mut terminal = Terminal::new(TestBackend::new(30, 12)).unwrap();
    for attempt in 0..3 {
        images.begin(IconMode::Unicode);
        let mut body = SelectableTextBody::from_markdown_preview(doc(&capture.text), 30);
        let layout = images.project(&slots, scope.clone(), area, body.row_count());
        body.insert_images(layout, area.width);
        terminal
            .draw(|f| {
                images.paint(f, area, 0, &body.images, true);
                images.finish(f);
            })
            .unwrap();
        if attempt == 0 {
            let job = images.queue.pending.pop_front().unwrap();
            assert!(matches!(job, Job::Preview(_)));
            images.publish(Publication {
                worker: 0,
                generation: 0,
                job,
                result: Err("Damaged".into()),
            });
            continue;
        }
        assert!(images.queue.pending.is_empty());
        let row = body
            .rows
            .iter()
            .position(|r| r.text.contains("Damaged"))
            .unwrap();
        let heading = body
            .rows
            .iter()
            .position(|r| r.text.contains("After"))
            .unwrap();
        assert!(matches!(
            images.hit(0, row as u16, true),
            Some((_, Action::Navigate(dest, Some(target)))) if dest == "#after" && target == heading
        ));
        let selected = body.selected_text(SelectableTextRange {
            anchor: SelectableTextPosition { row, column: 0 },
            focus: SelectableTextPosition {
                row,
                column: body.rows[row].display_width,
            },
        });
        assert_eq!(selected.as_deref(), Some("[image unavailable: Damaged]"));
    }
}

#[test]
fn damaged_turn_preserves_only_missing_receipt_labels_and_rejects_stale_rows() {
    let (_dir, base, scope, store) = setup();
    let mut provider = image_history::DirectImages::default();
    let event = provider.acp(&store, "OpenCode", &serde_json::json!({
        "type": "image", "mimeType": "image/png", "data": STANDARD.encode(sample(ImageFormat::Png))
    }), 0).unwrap();
    let mut slots = Slots::default();
    slots
        .receipts
        .push((1, image_history::reference(&event).unwrap()));
    slots.receipts.push((2, Uuid::new_v4()));
    let mut catalog = scope.load(&base).unwrap();
    catalog.failure = Some("Damaged".into());
    let mut images = Images::new(ModelImages::Labels);
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(Arc::new(catalog)));
    let layout = images.project(&slots, scope, Rect::new(0, 0, 30, 12), 2);
    assert_eq!(layout.placements.len(), 2);
    assert!(matches!(layout.placements[0].action, Action::Open(..)));
    assert_eq!(
        layout.placements[1].label.as_deref(),
        Some("[image unavailable: Damaged]")
    );

    let mut shortened = SelectableTextBody::from_exact_text(Text::from("short"), 30);
    shortened.insert_images(layout, 30);
    assert_eq!(shortened.row_count(), 1);
    assert!(shortened.images.fresh());
}

#[test]
fn generated_labels_copy_once_without_graphical_padding() {
    let (_dir, base, scope, store) = setup();
    let mut provider = image_history::DirectImages::default();
    let mut slots = Slots::default();
    let data = STANDARD.encode(sample(ImageFormat::Png));
    let event = provider
        .acp(
            &store,
            "OpenCode",
            &serde_json::json!({
                "type": "image", "mimeType": "image/png", "data": data
            }),
            0,
        )
        .unwrap();
    slots
        .receipts
        .push((1, image_history::reference(&event).unwrap()));
    let mut images = Images::new(ModelImages::Blocks);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let layout = images.project(&slots, scope, Rect::new(0, 0, 30, 12), 2);
    let mut body = SelectableTextBody::from_exact_text(Text::from("before\nafter"), 30);
    body.insert_images(layout, 30);
    let (anchor, focus) = body.select_all_positions().unwrap();
    assert_eq!(body.row_count(), 4);
    assert_eq!(
        body.selected_text(SelectableTextRange { anchor, focus })
            .as_deref(),
        Some("before\n[image]\nafter")
    );
}

#[test]
fn current_file_label_in_a_two_row_pane_can_finish_checking() {
    let (temp, _) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    fs::write(root.join("photo.png"), sample(ImageFormat::Png)).unwrap();
    let scope = Scope::Session(record.id, None);
    let mut slots = Slots::default();
    slots.collect(&[(0, doc("![photo](photo.png)"))]);
    let area = Rect::new(0, 0, 30, 2);
    let mut terminal = Terminal::new(TestBackend::new(30, 2)).unwrap();
    for mode in [ModelImages::Auto, ModelImages::Blocks, ModelImages::Labels] {
        let mut images = Images::new(mode);
        images.catalogs.insert(
            slots.index(scope.clone()),
            Ok(Arc::new(scope.load(root).unwrap())),
        );
        let layout = images.project(&slots, scope.clone(), area, 1);
        terminal
            .draw(|frame| images.paint(frame, area, 0, &layout, false))
            .unwrap();
        if mode == ModelImages::Labels {
            assert!(images.queue.pending.is_empty());
            continue;
        }
        let Some(Job::Preview(key)) = images.queue.pending.pop_front() else {
            panic!()
        };
        let prepared = Prepared::new(&key.source, key.format).unwrap();
        assert!(prepared.blocks.is_empty());
        images.cache.insert(key, prepared);
        let ready = images.project(&slots, scope.clone(), area, 1);
        assert!(matches!(
            ready.placements[0].action,
            Action::Open(_, Some(_))
        ));
    }
}

#[test]
fn historical_and_saved_replies_with_the_same_path_stay_independent() {
    use crate::artifacts::TranscriptEvent;
    let (temp, _) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let mut record = load_interactive_sessions(root).unwrap().remove(0);
    record.turns[0].turn_generation = None;
    let turn = record.push_running_turn(None, None);
    record.mark_turn_running(Some(turn), 8);
    save_interactive_session(root, &record).unwrap();
    let store = image_history::ImageStore::turn(root, record.id, turn, 8, None);
    let scope = Scope::Session(record.id, None);
    let path = root.join("plot.png");
    let markdown = "![plot](plot.png)";
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let saved = store.markdown("new".into(), markdown);
    let catalog = Arc::new(scope.load(root).unwrap());
    let original = catalog.entries[0].original_ref();
    let mut changed = sample(ImageFormat::Png);
    changed.push(0);
    fs::write(path, changed).unwrap();
    let mut events = vec![TranscriptEvent::agent(markdown)];
    for same_page in [false, true] {
        if same_page {
            events.push(codex_session_prompt_marker_event(8, "again").unwrap());
            events.push(TranscriptEvent::agent(markdown));
            events.extend(saved.events.clone());
        }
        let rendered = render_semantic_transcript_with_options(
            &events,
            &Default::default(),
            ThemePalette::default(),
            SemanticTranscriptRenderOptions {
                agent_markdown: Some(Default::default()),
                ..Default::default()
            },
        );
        let mut slots = rendered.positions.images;
        slots.live = same_page;
        let mut images = Images::new(ModelImages::Blocks);
        images
            .catalogs
            .insert(slots.index(scope.clone()), Ok(catalog.clone()));
        let layout = images.project(
            &slots,
            scope.clone(),
            Rect::new(0, 0, 30, 20),
            rendered.text.lines.len(),
        );
        let historical = &layout.placements[0];
        assert_eq!(historical.label.as_deref(), Some("[current file]"));
        let current = &historical.key.as_ref().unwrap().source;
        assert!(current.current_file());
        assert_ne!(current.decode().unwrap().1, original.decode().unwrap().1);
        if same_page {
            let latest = &layout.placements[1];
            assert_eq!(latest.key.as_ref().unwrap().source, original);
            assert!(matches!(&latest.action, Action::Open(source, _) if *source == original));
        }
    }
}

#[test]
fn result_uses_regenerated_snapshot_and_paragraph_revision_refreshes() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let path = root.join("plot.png");
    let text = "![plot](plot.png) draft";
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    store.markdown("commentary".into(), text);
    fs::write(path, sample(ImageFormat::Bmp)).unwrap();
    let saved = store.markdown("final".into(), text);
    let mut images = Images::new(ModelImages::Blocks);
    let slots = |text| {
        let mut slots = Slots::default();
        slots.result = true;
        slots.collect(&[(0, doc(text))]);
        slots
    };
    let first = slots(text);
    let catalog = scope.load(root).unwrap();
    let original = catalog.entries[1].original_ref();
    images
        .catalogs
        .insert(first.index(scope.clone()), Ok(Arc::new(catalog)));
    let area = Rect::new(0, 0, 30, 20);
    let layout = images.project(&first, scope.clone(), area, 1);
    let p = &layout.placements[0];
    assert_eq!(p.key.as_ref().unwrap().source, original);
    assert!(matches!(&p.action, Action::Open(source, _) if *source == original));
    let updated = format!("{text} now complete\n\nnext");
    assert!(store.markdown("final".into(), &updated).events.is_empty());
    assert!(original.decode().is_err());
    let next = slots(&updated);
    assert_ne!(next.index(scope.clone()), first.index(scope.clone()));
    assert_eq!(
        next.index(scope.clone()),
        slots(&format!("{updated} paragraph")).index(scope.clone())
    );
    images.catalogs.insert(
        next.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let layout = images.project(&next, scope.clone(), area, 3);
    let fresh = &layout.placements[0].key.as_ref().unwrap().source;
    assert!(fresh.decode().is_ok() && fresh.viewer_path(None).is_ok());

    // A named correction can be separated from its retained receipt.
    let marker = |rev: &str, body: &str| {
        crate::artifacts::TranscriptEvent::tool_output(
            Some(crate::codex_semantic::ASSISTANT_MESSAGE.into()),
            None,
            body,
        )
        .with_item_id(Some("final".into()))
        .with_status(Some(rev.into()))
    };
    let events = [
        marker("1", text),
        saved.events[0].clone(),
        marker("2", &updated),
    ];
    let corrected = render_semantic_transcript_with_options(
        &events,
        &Default::default(),
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            agent_markdown: Some(Default::default()),
            ..Default::default()
        },
    )
    .positions
    .images;
    images.catalogs.insert(
        corrected.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let transcript = images.project(&corrected, scope, area, 3);
    assert_eq!(
        transcript.placements[0].key.as_ref().unwrap().source,
        *fresh
    );
}

#[test]
fn later_generated_label_selection_survives_reflow() {
    let (_dir, base, scope, store) = setup();
    let mut slots = Slots::default();
    let mut provider = image_history::DirectImages::default();
    for format in [ImageFormat::Png, ImageFormat::Bmp] {
        let event = provider.acp(&store, "OpenCode", &serde_json::json!({
            "type": "image", "mimeType": "image/png", "data": STANDARD.encode(sample(format))
        }), 0).unwrap();
        slots
            .receipts
            .push((1, image_history::reference(&event).unwrap()));
    }
    let mut images = Images::new(ModelImages::Labels);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let mut view = |mode| {
        images.mode = mode;
        let mut body = SelectableTextBody::from_exact_text(Text::from("before\nafter"), 30);
        body.insert_images(
            images.project(&slots, scope.clone(), Rect::new(0, 0, 30, 12), 2),
            30,
        );
        body
    };
    let old = view(ModelImages::Labels);
    let next = view(ModelImages::Blocks);
    let mapped = |column| {
        next.remap_position(&old, SelectableTextPosition { row: 2, column })
            .unwrap()
    };
    assert_eq!(mapped(1).row, 3);
    assert_eq!(
        next.selected_text(SelectableTextRange {
            anchor: mapped(1),
            focus: mapped(6)
        })
        .as_deref(),
        Some("image")
    );
}

#[test]
fn workflow_rows_roundtrip_and_revision_rejection() {
    let (_dir, base, scope, store) = setup();
    let first = store.markdown("a".into(), &input(sample(ImageFormat::Png)));
    let catalog = scope.load(&base).unwrap();
    let original = catalog.entries[0].original_ref();
    let mut slots = Slots::default();
    slots.receipts.push((1, catalog.entries[0].id));
    slots.collect(&[(0, doc(&first.text))]);
    let mut images = Images::new(ModelImages::Blocks);
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(Arc::new(catalog)));
    let next = images.project(&slots, scope, Rect::new(0, 0, 30, 12), 2);
    let mut rows = WorkflowRows {
        offsets: vec![0, 10],
        blocks: vec![(1, FoldId::Call(22))],
        ..Default::default()
    };
    let mut headers = rows.blocks.clone();
    let mut calls = vec![1..2, 0..1];
    let mut links = document_links(&[(1, doc("[next](https://example.org)"))]);
    let mut text = Text::from("diagram\nnext");
    let mut layout = Projection::default();
    layout.replace(
        next,
        &mut text,
        &mut rows,
        &mut headers,
        &mut calls,
        &mut links,
    );
    assert_eq!(rows.offsets, [0, 0, 10]);
    assert_eq!(headers[0].0, 2);
    assert_eq!(links[0].row, 2);
    assert_eq!(calls[0], 2..3);
    layout.replace(
        Projection::default(),
        &mut text,
        &mut rows,
        &mut headers,
        &mut calls,
        &mut links,
    );
    assert_eq!(rows.offsets, [0, 10]);
    assert_eq!(rows.blocks, headers);
    assert_eq!(links[0].row, 1);
    assert_eq!(calls[0], 1..2);
    assert_eq!(text, Text::from("diagram\nnext"));
    store.markdown("a".into(), &input(sample(ImageFormat::Bmp)));
    assert!(original.decode().is_err());
    assert!(original.viewer_path(None).is_err());
}

#[test]
fn missing_manifest_preserves_labels_but_retired_receipts_disappear() {
    let (_dir, base, scope, store) = setup();
    let mut slots = Slots::default();
    let mut images = Images::new(ModelImages::Labels);
    let missing = Uuid::new_v4();
    slots.receipts.push((1, missing));
    let area = Rect::new(0, 0, 60, 30);
    let mut load = |slots: &Slots| {
        images.catalogs.insert(
            slots.index(scope.clone()),
            Ok(Arc::new(scope.load(&base).unwrap())),
        );
        images.project(slots, scope.clone(), area, 1)
    };
    let layout = load(&slots);
    assert_eq!(
        layout.placements[0].label.as_deref(),
        Some("[image unavailable: Missing image history]")
    );
    let capture = store.markdown("msg".into(), &input(sample(ImageFormat::Gif)));
    store.clear_message("msg".into());
    slots.receipts.push((1, capture.current[0]));
    assert_eq!(load(&slots).placements.len(), 1);
}

#[test]
fn reference_image_selection_keeps_definition_and_paragraph_breaks() {
    let (_dir, base, scope, _store) = setup();
    let source = "First ![chart][x]\n\nNext paragraph\n\n[x]: https://example.org/chart.png";
    let mut view = SelectableTextBody::from_markdown_preview(doc(source), 30);
    let mut slots = Slots::default();
    slots.collect(&view.documents);
    let mut images = Images::new(ModelImages::Labels);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let layout = images.project(&slots, scope, Rect::new(0, 0, 30, 20), view.row_count());
    view.insert_images(layout, 30);
    let (anchor, focus) = view.select_all_positions().unwrap();
    assert_eq!(
        view.selected_text(SelectableTextRange { anchor, focus })
            .as_deref(),
        Some(source)
    );
}

#[test]
fn partial_selection_across_image_links_copies_only_markdown() {
    let (_dir, base, scope, _) = setup();
    let bullets = "- [one](one.png)\n- [two](two.png)";
    let mut body = SelectableTextBody::from_markdown_preview(
        doc(&format!("Before\n\n{bullets}\n\nAfter")),
        30,
    );
    let mut slots = Slots::default();
    slots.collect(&body.documents);
    let mut images = Images::new(ModelImages::Labels);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(&base).unwrap())),
    );
    let layout = images.project(&slots, scope, Rect::new(0, 0, 30, 20), body.row_count());
    body.insert_images(layout, 30);
    let row = |s: &str| body.rows.iter().position(|r| r.text.contains(s)).unwrap();
    let anchor = SelectableTextPosition {
        row: row("one"),
        column: 0,
    };
    let focus = SelectableTextPosition {
        row: row("two"),
        column: body.rows[row("two")].display_width,
    };
    assert!(anchor.row < row("[current file]") && row("[current file]") < focus.row);
    assert_eq!(
        body.selected_text(SelectableTextRange { anchor, focus })
            .as_deref(),
        Some(bullets)
    );
}

#[test]
fn saved_embed_and_download_share_digest_until_current_file_changes() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let path = root.join("plot.png");
    let mut bytes = sample(ImageFormat::Png);
    fs::write(&path, &bytes).unwrap();
    let text = "![saved](plot.png) [download](plot.png)";
    let saved = store.markdown("reply".into(), text);
    let mut slots = Slots::default();
    slots.collect_message(&[(0, doc(text))], Some("reply"), Some(7), 2);
    slots.receipts.push((2, saved.current[0]));
    let mut images = Images::new(ModelImages::Blocks);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let area = Rect::new(0, 0, 30, 25);
    let layout = images.project(&slots, scope.clone(), area, 2);
    assert_eq!(layout.additions().count(), 1);
    let original = &layout.placements[0].key.as_ref().unwrap().source;
    assert!(!original.current_file());
    let Action::Open(current, Some(expected)) = &layout.placements[1].action else {
        panic!("The download must verify the saved preview digest")
    };
    let key = layout.placements[1].key.clone().unwrap();
    images
        .cache
        .insert(key.clone(), Prepared::new(current, key.format).unwrap());
    assert_eq!(
        images
            .project(&slots, scope.clone(), area, 2)
            .additions()
            .count(),
        1
    );
    assert_eq!(
        current.viewer_path(Some(expected)).unwrap(),
        Some(path.clone())
    );
    bytes.push(1);
    fs::write(&path, bytes).unwrap();
    assert!(current.viewer_path(Some(expected)).unwrap().is_none());
    images
        .cache
        .insert(key.clone(), Prepared::new(current, key.format).unwrap());
    let refreshed = images.project(&slots, scope, area, 2);
    assert_eq!(refreshed.additions().count(), 2);
    assert_eq!(
        &refreshed.placements[0].key.as_ref().unwrap().source,
        original
    );
    let Action::Open(current, Some(new)) = &refreshed.placements[1].action else {
        panic!("The download must verify the refreshed preview")
    };
    assert_ne!(new, expected);
    assert_eq!(current.viewer_path(Some(new)).unwrap(), Some(path));
}

#[cfg(windows)]
#[test]
fn windows_embed_preserves_separator_before_punctuation() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let folder = root.join("screens");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("_plot.png");
    fs::write(&path, sample(ImageFormat::Png)).unwrap();
    let catalog = Arc::new(scope.load(root).unwrap());
    for text in [
        format!("![plot](<{path}> \"title\")"),
        format!("![plot][id]\n\n[id]: <{path}>"),
    ] {
        let mut slots = Slots::default();
        slots.collect_message(&[(0, doc(&text))], Some("reply"), Some(7), 1);
        let mut images = Images::new(ModelImages::Blocks);
        images
            .catalogs
            .insert(slots.index(scope.clone()), Ok(catalog.clone()));
        let layout = images.project(&slots, scope.clone(), Rect::new(0, 0, 30, 20), 1);
        let source = &layout.placements[0].key.as_ref().unwrap().source;
        assert_eq!(source.viewer_path(None).unwrap().as_ref(), Some(&path));
        let capture = store.markdown("reply".into(), &text);
        assert!(store.resolve(capture.current[0]).is_ok());
    }
}

#[test]
fn local_image_links_match_saved_embeds_and_verified_generations() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let home = crate::test_support::TestTempDir::new().unwrap();
    let home = Utf8Path::from_path(home.path()).unwrap();
    let picture = home.join("test screenshot.png");
    fs::write(&picture, sample(ImageFormat::Png)).unwrap();
    let url = url::Url::from_file_path(&picture).unwrap();
    let thread = Uuid::new_v4();
    let dir = home.join("generated_images").join(thread.to_string());
    fs::create_dir_all(&dir).unwrap();
    let generated = dir.join("generated.png");
    fs::write(&generated, sample(ImageFormat::Png)).unwrap();
    let mut provider = image_history::DirectImages::default();
    provider.bind(&thread.to_string(), "t", Some(home.to_owned()));
    let event = provider
        .codex_item(
            &store,
            &serde_json::json!({"threadId":thread,"turn":{"id":"t"}}),
            &serde_json::json!({"type":"imageGeneration","status":"completed",
            "id":"a","savedPath":generated,"fileId":"f"}),
            true,
        )
        .unwrap();
    let generated_url = url::Url::from_file_path(&generated).unwrap();
    let text = format!(
        "See [preview][s] here and now.\n\n[![plot]({url})](report.md)\n\n[download]({generated_url})\n\n[s]: {}",
        picture.as_str().replace('\\', "/").replace(' ', "%20")
    );
    let capture = store.markdown("reply".into(), &text);
    assert!(store.resolve(capture.current[0]).is_err());
    fs::remove_file(generated).unwrap();
    let mut slots = Slots::default();
    slots.collect_message(&[(0, doc(&text))], Some("reply"), Some(7), 8);
    slots.receipts.push((8, capture.current[0]));
    slots
        .receipts
        .push((8, image_history::reference(&event).unwrap()));
    let mut images = Images::new(ModelImages::Blocks);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let area = Rect::new(0, 0, 30, 25);
    let layout = images.project(&slots, scope.clone(), area, 8);
    assert_eq!(layout.placements.len(), 3);
    let [link, embed, download] = &layout.placements[..] else {
        panic!()
    };
    assert!(link.key.is_none() && link.label.is_none());
    assert!(matches!(&embed.action,Action::Navigate(dest,None) if dest == "report.md"));
    let key = embed.key.as_ref().unwrap();
    assert!(key.source.current_file());
    assert_eq!(key.source.viewer_path(None).unwrap().unwrap(), picture);
    let saved = &download.key.as_ref().unwrap().source;
    assert!(!saved.current_file());
    assert!(saved.viewer_path(None).unwrap().unwrap().starts_with(root));

    let prepared = Prepared::new(&key.source, key.format).unwrap();
    let digest = prepared.digest.clone();
    images.cache.insert(key.clone(), prepared);
    let layout = images.project(&slots, scope, area, 8);
    let Action::Open(source, Some(expected)) = &layout.placements[0].action else {
        panic!("The ordinary link must revalidate the visible image");
    };
    assert_eq!(expected, &digest);
    let mut changed = sample(ImageFormat::Png);
    changed.push(1);
    fs::write(&picture, changed).unwrap();
    assert!(source.viewer_path(Some(expected)).unwrap().is_none());

    // The full result may contain only a download link even if a previous
    // commentary message embedded the same generated image.
    store.markdown("comment".into(), &format!("![generated]({generated_url})"));
    let scope = Scope::Session(record.id, None);
    let mut result = Slots::default();
    result.result = true;
    result.collect(&[(0, doc(&format!("[download]({generated_url})")))]);
    images.catalogs.insert(
        result.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let layout = images.project(&result, scope, area, 1);
    assert_eq!(layout.placements.len(), 1);
    assert_eq!(&layout.placements[0].key.as_ref().unwrap().source, saved);
}

#[test]
fn linked_image_uses_checked_full_size_destination() {
    let (temp, _) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let external = crate::test_support::TestTempDir::new().unwrap();
    let dir = Utf8Path::from_path(external.path()).unwrap();
    let thumb = dir.join("thumb.png");
    let full = dir.join("full.png");
    fs::write(&thumb, sample(ImageFormat::Png)).unwrap();
    fs::write(&full, sample(ImageFormat::Png)).unwrap();
    let source = format!(
        "[Open ![thumbnail]({}) full size]({})",
        url::Url::from_file_path(&thumb).unwrap(),
        url::Url::from_file_path(&full).unwrap()
    );
    let mut slots = Slots::default();
    let doc = doc(&source);
    slots.collect(&[(0, doc.clone())]);
    let mut images = Images::new(ModelImages::Blocks);
    images.catalogs.insert(
        slots.index(scope.clone()),
        Ok(Arc::new(scope.load(root).unwrap())),
    );
    let layout = images.project(&slots, scope, Rect::new(0, 0, 30, 25), 1);
    let [placement] = &layout.placements[..] else {
        panic!("Expected one thumbnail")
    };
    let preview = &placement.key.as_ref().unwrap().source;
    assert_eq!(preview.viewer_path(None).unwrap(), Some(thumb));
    let Action::Open(destination, None) = &placement.action else {
        panic!("Expected a checked image")
    };
    assert_eq!(destination.viewer_path(None).unwrap(), Some(full.clone()));
    for (row, runs) in doc.layout.iter().enumerate() {
        let mut x = 0;
        for run in runs {
            if run.link.is_some() && run.width() > 0 {
                assert!(
                    placement
                        .labels
                        .iter()
                        .any(|(r, cols)| *r == row && cols.contains(&x)),
                    "Missing action on {:?}",
                    run.span.content
                );
            }
            x += run.width();
        }
    }
    fs::write(&full, b"invalid").unwrap();
    assert!(destination.viewer_path(None).is_err());
}

#[cfg(windows)]
#[test]
fn rooted_windows_drive_table_embeds_project_and_deduplicate_links() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let shots = root.join("ui-diff").join("58255925");
    fs::create_dir_all(&shots).unwrap();
    let before = shots.join("before.png");
    let after = shots.join("after.png");
    fs::write(&before, sample(ImageFormat::Png)).unwrap();
    let mut different = Cursor::new(vec![]);
    DynamicImage::new_rgb8(4, 2)
        .write_to(&mut different, ImageFormat::Png)
        .unwrap();
    fs::write(&after, different.into_inner()).unwrap();
    let raw = |path: &Utf8Path| path.as_str().replace('\\', "/");
    let before_raw = raw(&before);
    let after_raw = raw(&after);
    let before_rooted = format!("/{before_raw}");
    let after_rooted = format!("/{after_raw}");
    let before_url = url::Url::from_file_path(&before).unwrap();
    let after_url = url::Url::from_file_path(&after).unwrap();
    let text = format!(
        "| # | Before | After |\n| --- | --- | --- |\n| 01 | ![01 before]({before_rooted}) | ![01 after]({after_rooted}) |\n\n[before]({before_raw}) [before file]({before_url}) [after file]({after_url}) [after]({after_raw})"
    );
    let capture = store.markdown("reply".into(), &text);
    assert_eq!(capture.current.len(), 2);
    let mut slots = Slots::default();
    slots.collect_message(&[(0, doc(&capture.text))], Some("reply"), Some(7), 3);
    slots
        .receipts
        .extend(capture.current.iter().map(|&id| (3, id)));
    let catalog = Arc::new(scope.load(root).unwrap());
    let mut images = Images::new(ModelImages::Blocks);
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(catalog));
    let layout = images.project(&slots, scope.clone(), Rect::new(0, 0, 80, 25), 3);
    let [before_embed, after_embed, links @ ..] = &layout.placements[..] else {
        panic!("Expected table embeds and deduplicated links");
    };
    let mut digests = Vec::new();
    for placement in [before_embed, after_embed] {
        assert!(placement.label.is_none(), "{placement:?}");
        let key = placement.key.as_ref().expect("saved preview");
        assert!(!key.source.current_file());
        let (_, digest, _) = key.source.decode().expect("decodable saved preview");
        assert!(matches!(&placement.action, Action::Open(..)));
        digests.push(digest);
    }
    assert_ne!(digests[0], digests[1]);
    assert_eq!(links.len(), 4);
    let mut expected = Vec::new();
    for placement in links {
        assert!(placement.label.is_none());
        if let Some(key) = &placement.key {
            assert!(key.source.current_file());
        }
        let Action::Open(source, Some(digest)) = &placement.action else {
            panic!("Expected checked current-file link: {:?}", placement.action);
        };
        assert!(source.current_file());
        assert!(digests.contains(digest));
        expected.push(digest.clone());
    }
    assert_eq!(expected[0], digests[0]);
    assert_eq!(expected[1], digests[0]);
    assert_eq!(expected[2], digests[1]);
    assert_eq!(expected[3], digests[1]);
    assert_eq!(
        links[0].key.as_ref().unwrap().source.decode().unwrap().1,
        digests[0]
    );
    assert!(links[1].key.is_none(), "file link deduplicates raw link");
    assert_eq!(
        links[2].key.as_ref().unwrap().source.decode().unwrap().1,
        digests[1]
    );
    assert!(links[3].key.is_none(), "raw link deduplicates file link");

    // External unsupported formats using `/C:/...` report unsupported image format,
    // while in-workspace unsupported formats stay ordinary navigation links.
    let external = crate::test_support::TestTempDir::new().unwrap();
    let ext_svg = Utf8Path::from_path(external.path())
        .unwrap()
        .join("icon.svg");
    let local_svg = root.join("icon.svg");
    fs::write(&ext_svg, "<svg/>").unwrap();
    fs::write(&local_svg, "<svg/>").unwrap();
    let svg_text = format!("[ext](/{}) [local](/{})", raw(&ext_svg), raw(&local_svg));
    let mut svg_slots = Slots::default();
    svg_slots.collect_message(&[(0, doc(&svg_text))], Some("svgs"), Some(7), 4);
    let svg_catalog = Arc::new(scope.load(root).unwrap());
    images
        .catalogs
        .insert(svg_slots.index(scope.clone()), Ok(svg_catalog));
    let svg_layout = images.project(&svg_slots, scope, Rect::new(0, 0, 80, 25), 4);
    assert_eq!(svg_layout.placements.len(), 1);
    assert_eq!(
        svg_layout.placements[0].label.as_deref(),
        Some("[image unavailable: Unsupported image format]")
    );
    assert!(matches!(
        &svg_layout.placements[0].action,
        Action::Notice(reason) if reason == "Unsupported image format"
    ));
}

#[cfg(windows)]
#[test]
fn previously_unavailable_ambiguous_rooted_entry_stays_unavailable() {
    let (temp, store) = image_history::tests::session();
    let root = Utf8Path::from_path(temp.path()).unwrap();
    let record = load_interactive_sessions(root).unwrap().remove(0);
    let scope = Scope::Session(record.id, None);
    let shots = root.join("ui-diff").join("58255925");
    fs::create_dir_all(&shots).unwrap();
    let before = shots.join("before.png");
    fs::write(&before, sample(ImageFormat::Png)).unwrap();
    let dest = format!("/{}", before.as_str().replace('\\', "/"));
    let id = image_history::tests::seed_ambiguous_rooted_entry(&store, "legacy reply", &dest);
    let text = format!("| # | Before |\n| --- | --- |\n| 01 | ![01 before]({dest}) |");
    let mut slots = Slots::default();
    slots.collect_message(&[(0, doc(&text))], Some("legacy reply"), Some(7), 1);
    slots.receipts.push((1, id));
    let catalog = Arc::new(scope.load(root).unwrap());
    let mut images = Images::new(ModelImages::Blocks);
    images
        .catalogs
        .insert(slots.index(scope.clone()), Ok(catalog));
    let layout = {
        let _guard = crate::tui::guarded_fs::forbid_io();
        images.project(&slots, scope.clone(), Rect::new(0, 0, 80, 25), 1)
    };
    assert_eq!(layout.placements.len(), 1);
    let placement = &layout.placements[0];
    assert_eq!(
        placement.label.as_deref(),
        Some("[image unavailable: Ambiguous rooted path]")
    );
    assert!(placement.key.is_none());
    assert!(
        matches!(&placement.action, Action::Notice(reason) if reason == "Ambiguous rooted path")
    );
    let reloaded = scope.load(root).unwrap();
    assert_eq!(reloaded.entries.len(), 1);
    assert!(!reloaded.entries[0].available);
    assert_eq!(
        reloaded.entries[0].failure.as_deref(),
        Some("Ambiguous rooted path")
    );
}

#[test]
fn local_image_links_structured_and_wrapped_paragraphs() {
    use crate::artifacts::TranscriptEvent;
    let value = serde_json::json!({
        "summary": "See [first](a.png) followed by the rest of the paragraph.",
        "validation_summary": "Also [second][ref]\n\n[ref]: two%20words.jpeg",
        "details": [
            {"issue":"Look at <file:///tmp/example.gif>"},
            {"issue":"Look at “file:///tmp/picture(1).png”!"}
        ],
        "changed_files": ["[ignore](bad.png)"],
        "description":"\x60[ignore](bad.png)\x60"
    });
    let view = render_semantic_transcript_with_options(
        &[TranscriptEvent::agent(value.to_string())],
        &Default::default(),
        ThemePalette::default(),
        SemanticTranscriptRenderOptions {
            agent_markdown: Some(MarkdownPreviewOptions {
                max_width: Some(22),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let mut images = Images::new(ModelImages::Blocks);
    let layout = images.project(
        &view.positions.images,
        Scope::Session(Uuid::nil(), None),
        Rect::new(0, 0, 22, 12),
        view.text.lines.len(),
    );
    assert_eq!(layout.placements.len(), 4, "{}", view.text);
    assert!(
        view.text.lines[layout.placements[0].at - 1]
            .to_string()
            .contains("paragraph.")
    );
    assert!(
        layout
            .placements
            .iter()
            .flat_map(|p| &p.labels)
            .any(|(row, _)| view.text.lines[*row].to_string().contains("words")),
        "{}",
        view.text
    );
    let mut bare = Slots::default();
    bare.collect(&[(0, doc("See file:///tmp/bare%20name.bmp here."))]);
    assert!(!bare.empty());
}

#[test]
fn catalog_survives_hidden_frames_bounded_by_lru_and_prunes_on_scope_removal() {
    let (_dir, base, scope, store) = setup();
    let capture = store.markdown("a".into(), &input(sample(ImageFormat::Png)));
    let mut slots = Slots::default();
    slots.result = true;
    slots.collect(&[(0, doc(&capture.text))]);
    let catalog = Arc::new(scope.load(&base).unwrap());
    let mut images = Images::new(ModelImages::Blocks);
    let area = Rect::new(0, 0, 30, 12);
    let index = slots.index(scope.clone());
    images.catalogs.insert(index.clone(), Ok(catalog.clone()));
    let layout = images.project(&slots, scope.clone(), area, 2);

    let mut terminal = Terminal::new(TestBackend::new(30, 12)).unwrap();
    // Paint once so the catalog is touched, then paint a frame without the layout (like Dashboard).
    terminal
        .draw(|frame| {
            images.begin(IconMode::Unicode);
            images.paint(frame, area, 0, &layout, false);
            images.finish(frame);
        })
        .unwrap();
    terminal
        .draw(|frame| {
            images.begin(IconMode::Unicode);
            images.finish(frame);
        })
        .unwrap();

    assert!(
        images.has_catalog_for(&slots, scope.clone()),
        "hidden tab catalog must survive Dashboard frames"
    );
    assert!(
        layout.current(&images, area),
        "layout must remain current after switching away and back"
    );

    // LRU cap bounds total catalogs while keeping wanted entries.
    for i in 0..(MAX_CACHED_CATALOGS + 8) {
        let extra = Index {
            scope: Scope::Session(Uuid::from_u128(i as u128 + 1), None),
            revision: 0,
        };
        images.catalogs.insert(extra, Ok(catalog.clone()));
    }
    terminal
        .draw(|frame| {
            images.begin(IconMode::Unicode);
            images.paint(frame, area, 0, &layout, false);
            images.finish(frame);
        })
        .unwrap();
    assert!(images.catalogs.len() <= MAX_CACHED_CATALOGS);
    assert!(images.catalogs.contains_key(&index));

    // Closing a tab explicitly prunes its scope.
    images.remove_scope(&scope);
    assert!(!images.has_catalog_for(&slots, scope));
}

#[test]
fn plan_visual_side_by_side_packing_breaks_on_unavailable_and_uses_filename_fallback() {
    use crate::plan_visual_store::{PlanVisualImageAsset, PlanVisualImageSlot, PlanVisualRecord};
    use crate::ui_preview_store::UiPreviewUsageSummary;
    use time::OffsetDateTime;

    let make_asset = |name: &str, caption: &str, w: u32, h: u32, hex_char: char| {
        let digest: String = std::iter::repeat_n(hex_char, 64).collect();
        PlanVisualImageSlot::Available(PlanVisualImageAsset {
            filename: format!("{digest}.png"),
            digest,
            extension: "png".into(),
            width: w,
            height: h,
            size: 128,
            previewable: true,
            caption: caption.into(),
            original_relative_path: format!("images/{name}"),
        })
    };

    let record = PlanVisualRecord {
        version: 1,
        id: Uuid::from_u128(42),
        created_at: OffsetDateTime::UNIX_EPOCH,
        cache_key: "k".into(),
        plan_digest: "p".into(),
        prompt_hash: "h".into(),
        role_fingerprint: "r".into(),
        markdown: "## Diagrams\n\n\
            ![First](images/a.png)\n\n\
            ![](images/fallback_name.png)\n\n\
            ![Broken](plan-visual:unavailable/2)\n\n\
            ![After Break](images/c.png)\n"
            .into(),
        images: vec![
            make_asset("a.png", "First diagram", 160, 64, 'a'),
            make_asset("fallback_name.png", "", 160, 128, 'b'),
            PlanVisualImageSlot::Unavailable {
                original_relative_path: "../escape.png".into(),
                caption: "Broken".into(),
                reason: "outside images/".into(),
            },
            make_asset("c.png", "After break", 160, 64, 'c'),
        ],
        warnings: Vec::new(),
        usage: UiPreviewUsageSummary {
            harness: crate::workflows::types::HarnessKind::Claude,
            requested_model: None,
            confirmed_model: None,
            requested_effort: None,
            confirmed_effort: None,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cost_usd: None,
            elapsed_ms: 100,
        },
    };

    let base = Utf8Path::new("/tmp/forgra-test");
    let palette = ThemePalette::default();
    let mut images = Images::new(ModelImages::Blocks);

    // Wide enough for 2-up (>= 66) -> first 2 pack side-by-side, Unavailable breaks row full-width,
    // and 4th sits in its own row below.
    assert_eq!(
        images.plan_visual_wide_min_width(80, base, &record),
        Some(70)
    );
    assert_eq!(images.plan_visual_wide_min_width(65, base, &record), None);

    let preview = assistant_preview(
        &record.markdown,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(80),
            ..Default::default()
        },
    );
    let mut body = SelectableTextBody::from_markdown_preview(preview, 80);
    let targets = images.plan_visual(&mut body, Rect::new(0, 0, 80, 30), base, &record, palette);
    assert_eq!(
        targets.len(),
        3,
        "Unavailable slot excluded from viewer targets"
    );
    assert_eq!(body.images.visual_bands.len(), 1);
    let band = &body.images.visual_bands[0];
    assert_eq!(band.images.len(), 4);

    // First two images are side-by-side with equal column width and bottom-aligned baseline.
    let img0 = &band.images[0];
    let img1 = &band.images[1];
    assert_eq!(img0.x_offset, 0);
    assert!(img1.x_offset >= 34);
    assert_eq!(
        img0.row_offset + usize::from(img0.size.height),
        img1.row_offset + usize::from(img1.size.height),
        "side-by-side images must share bottom baseline"
    );
    assert!(
        img0.row_offset > img1.row_offset,
        "shorter left image must shift down to bottom-align with taller right image"
    );
    assert_eq!(
        img0.caption_hits[0].0, img1.caption_hits[0].0,
        "shared horizontal caption band must start on the exact same row"
    );

    // Clean caption text below images, with filename fallback for empty caption,
    // and full-width `[image unavailable: ...]` row breaking between row 1 and img3.
    let all_rows: Vec<&str> = body.rows.iter().map(|r| r.text.as_str()).collect();
    assert!(
        all_rows
            .iter()
            .any(|r| r.contains("First diagram") && r.contains("fallback_name.png")),
        "expected shared caption row with filename fallback:\n{all_rows:#?}"
    );
    assert!(
        !all_rows.iter().any(|r| r.contains("[image: First]")),
        "standalone [image: ...] wrapper must be suppressed in Blocks mode:\n{all_rows:#?}"
    );
    let unavail_row = all_rows
        .iter()
        .position(|r| r.contains("[image unavailable: outside images/]"))
        .expect("full-width unavailable row");
    let after_row = all_rows
        .iter()
        .position(|r| r.contains("After break"))
        .expect("caption after break");
    let first_cap_row = all_rows
        .iter()
        .position(|r| r.contains("First diagram"))
        .unwrap();
    assert!(
        first_cap_row < unavail_row && unavail_row < after_row,
        "document order preserved around Unavailable break"
    );
    assert_eq!(
        band.images[3].x_offset, 0,
        "image after break starts at column 0"
    );

    // Labels mode keeps `[image: ...]` clickable labels and leaves visual_bands empty.
    images.mode = ModelImages::Labels;
    assert_eq!(images.plan_visual_wide_min_width(120, base, &record), None);
    let labels_preview = assistant_preview(
        &record.markdown,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(80),
            ..Default::default()
        },
    );
    let mut labels_body = SelectableTextBody::from_markdown_preview(labels_preview, 80);
    let label_targets = images.plan_visual(
        &mut labels_body,
        Rect::new(0, 0, 80, 30),
        base,
        &record,
        palette,
    );
    assert_eq!(label_targets.len(), 3);
    assert!(labels_body.images.visual_bands.is_empty());
    assert!(
        labels_body
            .rows
            .iter()
            .any(|r| r.text.contains("[image: First]")),
        "Labels mode must preserve [image: ...] label"
    );
}

#[test]
fn plan_visual_decode_failure_wrapped_captions_same_paragraph_and_inline_prose() {
    use crate::plan_visual_store::{PlanVisualImageAsset, PlanVisualImageSlot, PlanVisualRecord};
    use crate::ui_preview_store::UiPreviewUsageSummary;
    use time::OffsetDateTime;

    let make_asset = |name: &str, caption: &str, hex_char: char| {
        let digest: String = std::iter::repeat_n(hex_char, 64).collect();
        PlanVisualImageSlot::Available(PlanVisualImageAsset {
            filename: format!("{digest}.png"),
            digest,
            extension: "png".into(),
            width: 160,
            height: 80,
            size: 128,
            previewable: true,
            caption: caption.into(),
            original_relative_path: format!("images/{name}"),
        })
    };

    let base = Utf8Path::new("/tmp/forgra-test");
    let palette = ThemePalette::default();
    let visual_id = Uuid::from_u128(99);
    let d1: String = std::iter::repeat_n('1', 64).collect();
    let d2: String = std::iter::repeat_n('2', 64).collect();
    let d3: String = std::iter::repeat_n('3', 64).collect();

    // Same-paragraph consecutive images + inline-in-prose image.
    let record = PlanVisualRecord {
        version: 1,
        id: visual_id,
        created_at: OffsetDateTime::UNIX_EPOCH,
        cache_key: "k2".into(),
        plan_digest: "p2".into(),
        prompt_hash: "h2".into(),
        role_fingerprint: "r2".into(),
        markdown: "![Left](images/l.png) ![Middle](images/m.png)\n![Right](images/r.png)\n\n\
            Inline note ![Tiny](images/t.png) stays in prose.\n"
            .into(),
        images: vec![
            make_asset(
                "l.png",
                "Left diagram with a deliberately long caption that wraps onto two lines",
                '1',
            ),
            make_asset("m.png", "Middle short", '2'),
            make_asset("r.png", "Right caption", '3'),
            make_asset("t.png", "Inline caption", '4'),
        ],
        warnings: Vec::new(),
        usage: UiPreviewUsageSummary {
            harness: crate::workflows::types::HarnessKind::Claude,
            requested_model: None,
            confirmed_model: None,
            requested_effort: None,
            confirmed_effort: None,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cost_usd: None,
            elapsed_ms: 50,
        },
    };

    let mut images = Images::new(ModelImages::Blocks);
    let area = Rect::new(0, 0, 110, 30);
    let preview = assistant_preview(
        &record.markdown,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(110),
            ..Default::default()
        },
    );
    let mut body = SelectableTextBody::from_markdown_preview(preview, 110);
    let base_rows = body.rows.len();
    let targets = images.plan_visual(&mut body, area, base, &record, palette);
    assert_eq!(targets.len(), 4);
    assert_eq!(body.images.visual_bands.len(), 2);

    // Band 0: 3-across from same paragraph; left caption wraps to >= 2 clickable lines.
    let band0 = &body.images.visual_bands[0];
    assert_eq!(band0.images.len(), 3);
    assert!(band0.images[0].x_offset < band0.images[1].x_offset);
    assert!(band0.images[1].x_offset < band0.images[2].x_offset);
    assert!(
        band0.images[0].caption_hits.len() >= 2,
        "wrapped caption should produce multiple clickable hit rows: {:?}",
        band0.images[0].caption_hits
    );
    assert_eq!(
        band0.images[0].caption_hits[0].0, band0.images[1].caption_hits[0].0,
        "wrapped and short captions start on the exact same row"
    );

    // Band 1: inline-in-prose image keeps surrounding prose line intact (`replace.is_empty()`).
    let band1 = &body.images.visual_bands[1];
    assert!(band1.replace.is_empty());
    assert!(
        body.rows
            .iter()
            .any(|r| r.text.contains("Inline note") && r.text.contains("stays in prose.")),
        "inline-in-prose embed must preserve surrounding prose line"
    );

    // Layout::map / unmap round-trip for prose rows after bands.
    let last_base = base_rows - 1;
    let mapped = body.images.map(last_base);
    assert_eq!(body.images.unmap(mapped), last_base);

    // Decode failure on Middle image breaks the 3-up row into [Left], [unavailable], [Right]
    // and changes `same_layout` so reflow triggers cleanly.
    let prev_layout = body.images.clone();
    let mid_source = OriginalRef::plan_visual(base, visual_id, &format!("{d2}.png"), &d2);
    let mid_key = Preview {
        source: mid_source,
        format: Format {
            width: 35,
            height: 30,
            ..images.visual_summary_format(area)
        },
    };
    images.failures.insert(mid_key, "corrupt PNG".into());
    images.epoch += 1;

    let preview2 = assistant_preview(
        &record.markdown,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(110),
            ..Default::default()
        },
    );
    let mut body2 = SelectableTextBody::from_markdown_preview(preview2, 110);
    let targets2 = images.plan_visual(&mut body2, area, base, &record, palette);
    assert_eq!(
        targets2.len(),
        3,
        "decode-failed Middle excluded from targets"
    );
    assert!(targets2[0].digest == d1 && targets2[1].digest == d3);
    assert!(
        !prev_layout.same_layout(&body2.images),
        "decode failure changing column bands must register as layout change"
    );
    assert!(
        body2
            .rows
            .iter()
            .any(|r| r.text.contains("[image unavailable: corrupt PNG]")),
        "decode failure must render full-width unavailable notice"
    );
    assert_eq!(
        body2.images.visual_bands[0].images[0].x_offset, 0,
        "Left sits full-width at col 0 after break"
    );
    assert_eq!(
        body2.images.visual_bands[0].images[2].x_offset, 0,
        "Right sits full-width at col 0 after break"
    );
}

#[test]
fn plan_visual_nested_tight_list_normalizes_out_of_order_inline_bands() {
    use crate::plan_visual_store::{PlanVisualImageAsset, PlanVisualImageSlot, PlanVisualRecord};
    use crate::ui_preview_store::UiPreviewUsageSummary;
    use time::OffsetDateTime;

    let make_asset = |name: &str, caption: &str, hex_char: char| {
        let digest: String = std::iter::repeat_n(hex_char, 64).collect();
        (
            digest.clone(),
            PlanVisualImageSlot::Available(PlanVisualImageAsset {
                filename: format!("{digest}.png"),
                digest,
                extension: "png".into(),
                width: 96,
                height: 64,
                size: 128,
                previewable: true,
                caption: caption.into(),
                original_relative_path: format!("images/{name}"),
            }),
        )
    };
    let (d_outer, outer) = make_asset("outer.png", "Outer diagram", 'a');
    let (d_inner, inner) = make_asset("inner.png", "Inner diagram", 'b');
    let record = PlanVisualRecord {
        version: 1,
        id: Uuid::from_u128(99),
        created_at: OffsetDateTime::UNIX_EPOCH,
        cache_key: "k3".into(),
        plan_digest: "p3".into(),
        prompt_hash: "h3".into(),
        role_fingerprint: "r3".into(),
        markdown: "- Outer ![Outer](images/outer.png)\n  - Inner ![Inner](images/inner.png)\n  ```text\n  outer code\n  ```\n\nClosing paragraph.\n"
            .into(),
        images: vec![outer, inner],
        warnings: Vec::new(),
        usage: UiPreviewUsageSummary {
            harness: crate::workflows::types::HarnessKind::Claude,
            requested_model: None,
            confirmed_model: None,
            requested_effort: None,
            confirmed_effort: None,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cost_usd: None,
            elapsed_ms: 40,
        },
    };

    let base = Utf8Path::new("/tmp/forgra-test");
    let palette = ThemePalette::default();
    let mut images = Images::new(ModelImages::Blocks);
    let preview = assistant_preview(
        &record.markdown,
        palette,
        MarkdownPreviewOptions {
            max_width: Some(80),
            ..Default::default()
        },
    );
    let mut body = SelectableTextBody::from_markdown_preview(preview, 80);
    let closing_base = body
        .rows
        .iter()
        .position(|r| r.text.contains("Closing paragraph."))
        .expect("closing paragraph base row");
    let targets = images.plan_visual(&mut body, Rect::new(0, 0, 80, 30), base, &record, palette);

    assert_eq!(targets.len(), 2);
    assert!(
        body.images
            .visual_bands
            .windows(2)
            .all(|pair| pair[0].replace.end <= pair[1].replace.start),
        "visual_bands must stay strictly sorted and non-overlapping: {:?}",
        body.images.visual_bands
    );
    // Inner item ends before outer item, so Inner's band precedes Outer's band in display order.
    assert_eq!(targets[0].digest, d_inner);
    assert_eq!(targets[1].digest, d_outer);
    assert!(targets[0].row_end <= targets[1].row_start);
    assert!(body.rows.iter().any(|r| r.text.contains("Inner diagram")));
    assert!(body.rows.iter().any(|r| r.text.contains("Outer diagram")));
    let mapped_closing = body.images.map(closing_base);
    assert!(
        body.rows[mapped_closing]
            .text
            .contains("Closing paragraph.")
    );
    assert_eq!(body.images.unmap(mapped_closing), closing_base);
}
