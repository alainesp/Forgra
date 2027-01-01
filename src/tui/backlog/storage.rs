use super::*;

pub(in crate::tui::backlog) const BACKLOG_DIR: &str = "backlog";
const BACKLOG_ATTACHMENTS_DIR: &str = "attachments";

pub(in crate::tui) fn backlog_items_from_tasks(tasks: &[RecentTask]) -> Vec<BacklogItem> {
    let mut items = tasks
        .iter()
        .filter(|task| {
            task.metadata.status == TaskStatus::Backlog
                || recoverable_graphless_workflow_task(&task.metadata)
        })
        .filter_map(|task| backlog_item_from_task(task.metadata.clone()).ok())
        .collect::<Vec<_>>();
    sort_backlog_items(&mut items);
    items
}

pub(in crate::tui) fn load_backlog_items(base: &Utf8Path) -> Result<Vec<BacklogItem>> {
    let tasks_dir = tasks_root(base);
    if !tasks_dir.exists() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(&tasks_dir).with_context(|| format!("reading {tasks_dir}"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let task_dir = utf8_path_buf(entry.path(), "task directory")?;
        let metadata_path = task_metadata_path(&task_dir);
        if !metadata_path.exists() {
            continue;
        }
        let Some(metadata) =
            read_execution_task_metadata_or_quarantine(&metadata_path, "backlog task metadata")
        else {
            continue;
        };
        if metadata.status == TaskStatus::Backlog || recoverable_graphless_workflow_task(&metadata)
        {
            items.push(backlog_item_from_task(metadata)?);
        }
    }
    sort_backlog_items(&mut items);
    Ok(items)
}

pub(in crate::tui) fn add_backlog_item(
    base: &Utf8Path,
    prompt: String,
    workflow_id: String,
    depends_on: Vec<Uuid>,
    images: &[ComposerImageAttachment],
) -> Result<BacklogItem> {
    let id = Uuid::new_v4();
    let image_attachments = match persist_backlog_images(base, id, images) {
        Ok(attachments) => attachments,
        Err(error) => {
            let _ = remove_backlog_attachment_dir(base, id);
            return Err(error);
        }
    };
    let item = BacklogItem {
        id,
        created_at: OffsetDateTime::now_utc(),
        title: backlog_title_from_prompt(&prompt),
        prompt,
        workflow_id,
        depends_on,
        image_attachments,
        labels: Vec::new(),
        source: None,
        github: None,
    };
    if let Err(error) = write_backlog_task(base, &item) {
        let _ = remove_backlog_attachment_dir(base, id);
        return Err(error);
    }
    Ok(item)
}

pub(in crate::tui) fn remove_backlog_item(base: &Utf8Path, id: Uuid) -> Result<bool> {
    ArtifactStore::with_locked_backlog_task(base, id, |root, metadata| {
        if let Some(source) = metadata.tracker_source() {
            crate::connectors::ignore_tracker_source(base, &source)?;
        }
        fs::remove_dir_all(root).with_context(|| format!("removing backlog task {root}"))?;
        remove_backlog_attachment_dir(base, id)?;
        Ok(true)
    })
}

fn sort_backlog_items(items: &mut [BacklogItem]) {
    items.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.as_bytes().cmp(left.id.as_bytes()))
    });
}

fn backlog_item_from_task(metadata: TaskMetadata) -> Result<BacklogItem> {
    let input = metadata.input.clone();
    Ok(BacklogItem {
        id: metadata.id,
        created_at: metadata.created_at,
        title: metadata.title,
        prompt: metadata.prompt,
        workflow_id: metadata.workflow_id,
        depends_on: metadata.depends_on,
        image_attachments: input.map_or_else(Vec::new, |input| input.image_attachments),
        labels: metadata.labels,
        source: metadata.tracker_source,
        github: None,
    })
}

fn write_backlog_task(base: &Utf8Path, item: &BacklogItem) -> Result<()> {
    let input = WorkflowInput {
        user_prompt: item.prompt.clone(),
        target: base.to_path_buf(),
        input: None,
        image_attachments: item.image_attachments.clone(),
    };
    let mut metadata = match ArtifactStore::find_from(base, item.id) {
        Ok(store) => store.read_metadata()?,
        Err(_) => {
            let mut metadata = TaskMetadata::new(
                item.workflow_id.clone(),
                base.to_path_buf(),
                Some(input.clone()),
                TaskKind::Workflow,
                1,
            );
            metadata.id = item.id;
            metadata.created_at = item.created_at;
            metadata
        }
    };
    metadata.title = item.title.clone();
    metadata.prompt = item.prompt.clone();
    metadata.set_backlog_workflow(&item.workflow_id);
    metadata.input = Some(input);
    metadata.status = TaskStatus::Backlog;
    metadata.depends_on = item.depends_on.clone();
    metadata.labels = item.labels.clone();
    metadata.tracker_source = item.source.clone();
    metadata.touch();

    let store = if ArtifactStore::find_from(base, item.id).is_ok() {
        ArtifactStore::find_from(base, item.id)?
    } else {
        return ArtifactStore::create(base, &metadata).map(|_| ());
    };
    store.replace_metadata(&metadata)
}

pub(in crate::tui) fn backlog_title_from_prompt(prompt: &str) -> String {
    crate::task_titles::prompt_title_from_markdown(prompt)
        .unwrap_or_else(|| "Untitled task".to_owned())
}

pub(in crate::tui) fn backlog_queue_icon(mode: IconMode) -> &'static str {
    match mode {
        IconMode::Ascii => "q",
        IconMode::Unicode => "▶",
        IconMode::Nerd => "",
    }
}

fn persist_backlog_images(
    base: &Utf8Path,
    id: Uuid,
    images: &[ComposerImageAttachment],
) -> Result<Vec<HarnessImageAttachment>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let dir = backlog_attachment_dir(base, id);
    fs::create_dir_all(&dir)
        .with_context(|| format!("creating backlog attachment directory {dir}"))?;
    images
        .iter()
        .enumerate()
        .map(|(index, image)| {
            let file_name = format!("image-{:02}.png", index + 1);
            let path = dir.join(file_name);
            fs::write(&path, &image.png_bytes)
                .with_context(|| format!("writing backlog image attachment {path}"))?;
            Ok(HarnessImageAttachment {
                name: image.name.clone(),
                path,
                mime_type: "image/png".to_owned(),
                width: image.width,
                height: image.height,
                size_bytes: image.size_bytes,
            })
        })
        .collect()
}

pub(in crate::tui::backlog) fn remove_backlog_attachment_dir(
    base: &Utf8Path,
    id: Uuid,
) -> Result<()> {
    let dir = backlog_attachment_dir(base, id);
    match fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("removing backlog attachments {dir}")),
    }
}

pub(in crate::tui) fn backlog_attachment_dir(base: &Utf8Path, id: Uuid) -> Utf8PathBuf {
    forgra_root(base)
        .join(BACKLOG_DIR)
        .join(BACKLOG_ATTACHMENTS_DIR)
        .join(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlog_title_from_prompt_derives_first_markdown_sentence() {
        assert_eq!(
            backlog_title_from_prompt("## Fix **backlog** titles. Then update docs."),
            "Fix backlog titles"
        );
        assert_eq!(
            backlog_title_from_prompt("- Queue `triage` item? Then update docs."),
            "Queue triage item"
        );
    }

    #[test]
    fn backlog_items_sort_newest_first() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let older =
            add_backlog_item(&root, "Older".to_owned(), "ask".to_owned(), Vec::new(), &[]).unwrap();
        let newer =
            add_backlog_item(&root, "Newer".to_owned(), "ask".to_owned(), Vec::new(), &[]).unwrap();

        assert_eq!(
            load_backlog_items(&root)
                .unwrap()
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            [newer.id, older.id]
        );
    }

    #[test]
    fn removal_holds_the_task_lock_while_recording_the_ignored_source() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let item = add_backlog_item(&root, "Local".into(), "ask".into(), vec![], &[]).unwrap();
        let store = ArtifactStore::open(&root, item.id).unwrap();
        let mut metadata = store.read_metadata().unwrap();
        metadata.github_source = Some(crate::github::GitHubTaskSource {
            repo: GitHubRepo::parse("owner/repo").unwrap(),
            issue_id: 99,
            issue_number: 7,
            issue_url: "https://github.com/owner/repo/issues/7".into(),
            original_labels: vec![],
            labels: vec![],
            label_colors: Default::default(),
        });
        metadata.tracker_source = Some(
            crate::connectors::TrackerItemSource::from_default_github_task_source(
                metadata.github_source.as_ref().unwrap(),
            ),
        );
        store.replace_metadata(&metadata).unwrap();
        let state_path = crate::connectors::connector_state_path(&root, "github").unwrap();
        let lock_path = forgra_root(&root)
            .join("task-locks")
            .join(format!("{}.lock", item.id));
        let _hook = crate::artifacts::set_before_persist_fault_hook(move |path| {
            if path == state_path.as_std_path() {
                let lock = fs::File::options()
                    .read(true)
                    .write(true)
                    .open(&lock_path)?;
                assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
            }
            Ok(())
        });

        assert!(remove_backlog_item(&root, item.id).unwrap());
        assert!(!store.root().exists());
        assert!(!remove_backlog_item(&root, item.id).unwrap());
        let state = crate::connectors::load_connector_state(&root, "github").unwrap();
        assert!(state.ignored_remote_ids.contains("99"));
    }

    #[test]
    fn unsupported_backlog_fields_block_rewrite() {
        let (_temp, root) = crate::test_support::temp_utf8_dir();
        let dependency = Uuid::new_v4();
        let item = add_backlog_item(
            &root,
            "Preserve ordinary fields".to_owned(),
            "ask".to_owned(),
            vec![dependency],
            &[],
        )
        .unwrap();
        let store = ArtifactStore::find_from(&root, item.id).unwrap();
        let path = task_metadata_path(store.root());
        let mut value: serde_json::Value = crate::artifacts::read_json(&path).unwrap();
        let object = value.as_object_mut().unwrap();
        object.insert("labels".to_owned(), serde_json::json!(["review"]));
        object.insert("priority".to_owned(), serde_json::json!("p0"));
        object.insert(
            "triage".to_owned(),
            serde_json::json!({"status": "succeeded", "summary": "legacy"}),
        );
        object.insert(
            "duplicate_of".to_owned(),
            serde_json::json!({"kind": "task", "id": Uuid::new_v4()}),
        );
        crate::artifacts::write_json(&path, &value).unwrap();

        let original = fs::read(&path).unwrap();
        assert!(load_backlog_items(&root).unwrap().is_empty());
        assert!(write_backlog_task(&root, &item).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}
