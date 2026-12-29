use super::*;

fn core(dir: &std::path::Path) -> Core {
    Core::open(dir, &dir.join("index.sqlite")).unwrap()
}

#[test]
fn create_save_list_delete_flow() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    let saved = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()),
                source_title: Some("GitHub".into()),
                source_url: None,
                source_app: None,
                color: None,
                excerpt: None,
                secret: None,
                pinned: None,
                category_override: None,
                tags: None,
                base_body_hash: None,
            },
        )
        .unwrap();
    assert_eq!(saved.record.category, "secret");
    assert_eq!(c.list().len(), 1);
    c.delete(&rec.rel_path).unwrap();
    assert!(c.list().is_empty());
}

/// A note synced in while the app was closed must appear on the next start.
#[test]
fn cold_start_sees_notes_added_while_closed() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        c.create(Some("first".into()), None).unwrap();
    }

    // Another device wrote a note while this app was closed (cloud sync).
    let store = NoteStore::new(d.path().to_path_buf());
    let note = Note {
        id: "EXT".into(),
        created: "t".into(),
        updated: "t".into(),
        body: "external".into(),
        ..Default::default()
    };
    store.save("notes/EXT.md", &note).unwrap();

    let c = Core::open(d.path(), &idx).unwrap();
    assert_eq!(
        c.list().len(),
        2,
        "a note synced while the app was closed must appear on the next start"
    );
}

/// External edits and deletions made while the app was closed are picked up,
/// so editing an old cached card cannot overwrite a newer synced version.
#[test]
fn cold_start_sees_external_edits_and_deletions() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    let (edited, deleted);
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        edited = c.create(Some("old body".into()), None).unwrap().rel_path;
        deleted = c.create(Some("delete me".into()), None).unwrap().rel_path;
    }

    let store = NoteStore::new(d.path().to_path_buf());
    let mut note = store.load(&edited).unwrap();
    note.body = "new body from another device".into();
    note.updated = "2026-12-14T00:00:00.000Z".into();
    store.save(&edited, &note).unwrap();
    std::fs::remove_file(d.path().join(&deleted)).unwrap();

    let c = Core::open(d.path(), &idx).unwrap();
    let listed = c.list();
    assert_eq!(listed.len(), 1, "the deleted note must be gone");
    assert_eq!(listed[0].rel_path, edited);
    assert_eq!(listed[0].body, "new body from another device");
}

/// A property the user added in another editor (Obsidian) must survive an
/// in-app save. Silently dropping it would be worse than not supporting
/// Obsidian at all.
#[test]
fn saving_keeps_unknown_front_matter_fields() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rel = c.create(Some("旧正文".into()), None).unwrap().rel_path;

    // Obsidian wrote two of its own properties into the note.
    let path = d.path().join(&rel);
    let raw = std::fs::read_to_string(&path).unwrap();
    let edited = raw.replacen("---\n", "---\ntags:\n  - 灵感\naliases: [\"旧正文\"]\n", 1);
    assert_ne!(edited, raw, "the fixture must actually gain properties");
    std::fs::write(&path, &edited).unwrap();

    c.save(
        &rel,
        NotePatch {
            body: Some("新正文".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let after = std::fs::read_to_string(&path).unwrap();
    // `aliases` is a property 拾笺 has never heard of, so it is copied verbatim.
    assert!(after.contains("aliases: [\"旧正文\"]"), "{after}");
    assert!(after.contains("新正文"), "{after}");
    // `tags` is managed now: its value survives, exactly once, and the UI sees
    // it — but the block style 拾笺 writes may differ from what Obsidian wrote.
    assert_eq!(after.matches("tags:").count(), 1, "{after}");
    assert!(after.contains("灵感"), "{after}");
    assert_eq!(c.get(&rel).unwrap().note.tags, vec!["灵感"]);
    // The user's properties stay out of the index: the file is the truth.
    assert_eq!(c.get(&rel).unwrap().body, "新正文");
}

/// A file that exists but cannot be read yet (a cloud placeholder, invalid
/// UTF-8) keeps its last known index row instead of vanishing from the list.
#[test]
fn cold_start_keeps_rows_for_unreadable_files() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    let rel;
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        rel = c
            .create(Some("visible while syncing".into()), None)
            .unwrap()
            .rel_path;
    }

    // The sync client has not downloaded the file yet: it exists, but the
    // bytes cannot be read as a note.
    std::fs::write(d.path().join(&rel), b"\xff\xfe\x00").unwrap();

    let mut c = Core::open(d.path(), &idx).unwrap();
    let listed = c.list();
    assert_eq!(listed.len(), 1, "an unreadable file must not look deleted");
    assert_eq!(listed[0].body, "visible while syncing");
    assert_eq!(c.health().skipped.len(), 1);
}

/// If the whole notes directory cannot be listed, the index must survive; an
/// empty scan would present "all notes deleted".
#[test]
fn unreadable_notes_directory_keeps_the_index() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        c.create(Some("keep me".into()), None).unwrap();
    }

    let notes = d.path().join("notes");
    std::fs::rename(&notes, d.path().join("notes-backup")).unwrap();
    std::fs::write(&notes, b"not a directory").unwrap();

    let mut c = Core::open(d.path(), &idx).unwrap();
    assert_eq!(c.list().len(), 1, "the last known index must survive");
    assert!(c.health().scan_error.is_some());
}

/// A missing notes folder is normally an empty library, but with rows in the
/// index it means the data folder is temporarily unavailable (an unmounted
/// cloud drive). Those rows must not be erased.
#[test]
fn missing_notes_directory_with_index_rows_keeps_the_index() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        c.create(Some("keep me too".into()), None).unwrap();
    }
    std::fs::remove_dir_all(d.path().join("notes")).unwrap();

    let mut c = Core::open(d.path(), &idx).unwrap();
    assert_eq!(c.list().len(), 1);
    assert!(c.health().scan_error.is_some());
}

#[test]
fn deleting_one_of_a_duplicate_pair_clears_the_group() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let a = c.create(Some("完全相同的内容".into()), None).unwrap();
    let b = c.create(Some("完全相同的内容".into()), None).unwrap();
    assert_eq!(c.duplicates().len(), 1, "identical bodies form one group");

    // Trashing one side must dissolve the group: the survivor has no twin.
    c.delete(&a.rel_path).unwrap();
    assert!(
        c.duplicates().is_empty(),
        "the trashed note must leave the duplicate groups"
    );
    // A rebuild (what the file watcher triggers) must not resurrect it.
    c.rebuild_index();
    assert!(c.duplicates().is_empty());
    assert_eq!(c.list().len(), 1);
    assert_eq!(c.list()[0].rel_path, b.rel_path);
}

#[test]
fn a_category_override_beats_the_classifier_and_can_be_cleared() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    // A bare URL is classified as `link` by the local rules.
    let rec = c
        .create(Some("https://example.com/x".into()), None)
        .unwrap();
    assert_eq!(rec.category, "link");

    let overridden = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("https://example.com/x".into()),
                category_override: Some("secret".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(overridden.record.category, "secret");

    // It lives in the front matter, so rebuilding the index keeps it.
    c.rebuild_index();
    assert_eq!(c.list()[0].category, "secret");

    let cleared = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("https://example.com/x".into()),
                category_override: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(cleared.record.category, "link");
}

#[test]
fn an_unknown_category_override_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("body".into()), None).unwrap();
    let err = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("body".into()),
                category_override: Some("nonsense".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("未知的分类"), "{err}");
}

#[test]
fn search_finds_notes_by_their_source_url() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("这段正文里没有网址".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("这段正文里没有网址".into()),
            source_url: Some("https://cookbook.example/chapter-3".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // The body does not contain this string; only the stored source URL does.
    let hits = c.search("cookbook.example");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel_path, rec.rel_path);

    // A miss stays a miss.
    assert!(c.search("nowhere.example").is_empty());
}

#[test]
fn pinning_is_written_to_the_note_file() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("pin me".into()), None).unwrap();
    assert!(!rec.note.pinned);

    let saved = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("pin me".into()),
                pinned: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(saved.record.note.pinned);

    // The flag lives in the front matter, so it survives a restart and the
    // file is the only thing that has to say so.
    let reloaded = c.store.load(&rec.rel_path).unwrap();
    assert!(reloaded.pinned);

    // Un-pinning is a normal patch too, not a special case.
    let cleared = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("pin me".into()),
                pinned: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!cleared.record.note.pinned);
}

#[test]
fn health_reports_a_healthy_index() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.create(Some("hello".into()), None).unwrap();
    let health = c.health();
    assert_eq!(health.index_error, None);
    assert_eq!(health.readable, 1);
    assert!(health.skipped.is_empty());
}

#[test]
fn health_reports_unreadable_files_instead_of_dropping_them() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.create(None, None).unwrap();
    // Valid on disk, but not valid UTF-8: the store skips it instead of
    // failing the whole scan, and health must surface that rather than
    // letting the list look shorter for no visible reason.
    std::fs::write(d.path().join("notes/broken.md"), b"\xff\xfe\xff").unwrap();
    let health = c.health();
    assert_eq!(health.readable, 1);
    assert_eq!(health.total, 2);
    assert_eq!(health.skipped.len(), 1);
    assert!(health.skipped[0].rel_path.ends_with("broken.md"));
    assert!(!health.skipped[0].reason.is_empty());
}

#[test]
fn trash_preview_flattens_lines_and_hides_encrypted() {
    let mut note = Note {
        body: "第一行\n\n第二行".into(),
        ..Default::default()
    };
    assert_eq!(trash_preview(&note).as_deref(), Some("第一行 第二行"));

    note.encrypted = true;
    assert_eq!(trash_preview(&note), None);

    note.encrypted = false;
    note.body = "  \n\n ".into();
    assert_eq!(trash_preview(&note), None);

    note.body = "x".repeat(200);
    assert_eq!(
        trash_preview(&note).unwrap().chars().count(),
        TRASH_PREVIEW_CHARS
    );
}

#[test]
fn create_records_captured_source() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(
            None,
            Some(CapturedSource {
                title: "GitHub · Settings".into(),
                app: "chrome.exe".into(),
            }),
        )
        .unwrap();
    assert_eq!(rec.note.source_title.as_deref(), Some("GitHub · Settings"));
    assert_eq!(rec.note.source_app.as_deref(), Some("chrome.exe"));

    // Empty captured fields are dropped rather than stored as "".
    let plain = c.create(None, Some(CapturedSource::default())).unwrap();
    assert_eq!(plain.note.source_title, None);
    assert_eq!(plain.note.source_app, None);
}

#[test]
fn duplicate_ack_survives_a_restart() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    let rel;
    {
        let mut c = Core::open(d.path(), &idx).unwrap();
        c.create(Some("same body".into()), None).unwrap();
        let b = c.create(Some("same body".into()), None).unwrap();
        let saved = c
            .save(
                &b.rel_path,
                NotePatch {
                    body: Some("same body".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(saved.duplicate.is_some());
        c.ack(&b.rel_path);
        rel = b.rel_path;
    }

    // The acknowledgement lives in the front matter, not only in memory.
    let mut c = Core::open(d.path(), &idx).unwrap();
    let saved = c
        .save(
            &rel,
            NotePatch {
                body: Some("same body".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(saved.duplicate.is_none());
}

#[test]
fn duplicate_prompt_once_then_ack_silences() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let a = c.create(None, None).unwrap();
    c.save(
        &a.rel_path,
        NotePatch {
            body: Some("same".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let b = c.create(None, None).unwrap();
    let first = c
        .save(
            &b.rel_path,
            NotePatch {
                body: Some("same".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(first.duplicate.is_some());
    c.ack(&b.rel_path);
    let second = c
        .save(
            &b.rel_path,
            NotePatch {
                body: Some("same".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(second.duplicate.is_none());
}

#[test]
fn empty_body_is_not_persisted() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    let r = c.save(&rec.rel_path, NotePatch::default()).unwrap();
    assert_eq!(r.record.body, "");
    // create already wrote the file; a body-less save must not add another.
    assert_eq!(
        std::fs::read_dir(d.path().join("notes")).unwrap().count(),
        1
    );
}

#[test]
fn source_patch_on_empty_body_is_persisted() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(
            None,
            Some(CapturedSource {
                title: "Old title".into(),
                app: "chrome.exe".into(),
            }),
        )
        .unwrap();

    // Clearing the source with no body must still hit disk, preserving the
    // (empty) body.
    let cleared = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some(String::new()),
                source_title: Some(String::new()),
                source_url: Some(String::new()),
                source_app: Some(String::new()),
                color: None,
                excerpt: None,
                secret: None,
                pinned: None,
                category_override: None,
                tags: None,
                base_body_hash: None,
            },
        )
        .unwrap();
    assert_eq!(cleared.record.body, "");
    assert_eq!(cleared.record.note.source_title.as_deref(), Some(""));
    assert_eq!(cleared.record.note.source_app.as_deref(), Some(""));

    // Reload from disk to prove it persisted rather than only living in memory.
    let reloaded = c.get(&rec.rel_path).unwrap();
    assert_eq!(reloaded.note.source_title.as_deref(), Some(""));
    assert_eq!(reloaded.note.source_app.as_deref(), Some(""));
    assert_eq!(reloaded.body, "");
}

#[test]
fn pasted_images_get_sequential_names() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    let a = c.save_image(&rec.rel_path, vec![1, 2], "png").unwrap();
    let b = c.save_image(&rec.rel_path, vec![3], "png").unwrap();
    assert!(a.ends_with("/img-1.png)"));
    assert!(b.ends_with("/img-2.png)"));
    assert!(
        d.path()
            .join("attachments")
            .join(&rec.note.id)
            .join("img-2.png")
            .exists()
    );
}

#[test]
fn unsupported_image_extension_is_rejected() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    assert!(c.save_image(&rec.rel_path, vec![1], "svg").is_err());
    assert!(!d.path().join("attachments").exists());
}

#[test]
fn scan_counts_markdown_files_only() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("notes")).unwrap();
    std::fs::write(d.path().join("notes/a.md"), "x").unwrap();
    std::fs::write(d.path().join("notes/b.md"), "x").unwrap();
    std::fs::write(d.path().join("notes/ignore.txt"), "x").unwrap();
    std::fs::create_dir_all(d.path().join("notes/sub")).unwrap();
    assert_eq!(scan(d.path()).note_count, 2);
    // A missing directory scans as empty rather than failing.
    assert_eq!(scan(&d.path().join("missing")).note_count, 0);
}

#[test]
fn switch_root_rebuilds_index_from_new_store() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let index = first.path().join("index.sqlite");
    let mut c = Core::open(first.path(), &index).unwrap();
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("old root".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(c.list().len(), 1);

    // The new root already has a note, as after a 网盘 sync or a migration.
    let store = NoteStore::new(second.path().to_path_buf());
    let n = Note {
        id: "02J".into(),
        created: "t".into(),
        updated: "t".into(),
        body: "new root".into(),
        ..Default::default()
    };
    store.save("notes/02J.md", &n).unwrap();

    c.switch_root(second.path(), &index).unwrap();
    let listed = c.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].body, "new root");
    assert_eq!(c.search("new").len(), 1); // index rebuilt, not stale
    assert!(c.search("old").is_empty());
}

#[test]
fn discard_empty_trashes_a_blank_note() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    // An empty save is a no-op, leaving the file created by `create`.
    c.save(&rec.rel_path, NotePatch::default()).unwrap();

    assert!(c.discard_empty(&rec.rel_path).unwrap());
    assert!(c.list().is_empty());
    assert!(!d.path().join(&rec.rel_path).exists());
    assert_eq!(c.list_trash().len(), 1);
}

#[test]
fn discard_empty_trashes_a_blank_note_that_captured_a_source() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    // `create_note` attaches the foreground window, so a brand-new note
    // already has source fields. That must not make it look non-empty.
    let rec = c
        .create(
            None,
            Some(CapturedSource {
                title: "拾笺产品审计".into(),
                app: "DeepSeek Harness.exe".into(),
            }),
        )
        .unwrap();
    assert!(rec.note.source_app.is_some());

    assert!(c.discard_empty(&rec.rel_path).unwrap());
    assert!(c.list().is_empty());
    assert_eq!(c.list_trash().len(), 1);
}

#[test]
fn purge_empty_sweeps_only_the_blank_notes() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    // Blank with a captured source, blank, colour-only, and one real note.
    c.create(
        None,
        Some(CapturedSource {
            title: "来源标题".into(),
            app: "chrome.exe".into(),
        }),
    )
    .unwrap();
    c.create(None, None).unwrap();
    let coloured = c.create(None, None).unwrap();
    c.save(
        &coloured.rel_path,
        NotePatch {
            color: Some("green".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let kept = c.create(None, None).unwrap();
    c.save(
        &kept.rel_path,
        NotePatch {
            body: Some("有内容".into()),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(c.purge_empty().unwrap(), 2);
    assert_eq!(c.list().len(), 2, "colour-only and written notes stay");
    assert_eq!(c.list_trash().len(), 2);
    // A second sweep finds nothing: the rule is idempotent.
    assert_eq!(c.purge_empty().unwrap(), 0);
}

#[test]
fn discard_empty_keeps_a_note_that_only_has_a_colour() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            color: Some("green".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // A colour with no text is a deliberate mark, not an accident.
    assert!(!c.discard_empty(&rec.rel_path).unwrap());
    assert_eq!(c.list().len(), 1);
}

#[test]
fn discard_empty_keeps_a_note_with_body() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("x".into()),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(!c.discard_empty(&rec.rel_path).unwrap());
    assert_eq!(c.list().len(), 1);
    assert!(d.path().join(&rec.rel_path).exists());
}

#[test]
fn save_image_rejects_an_unsafe_note_id() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("notes")).unwrap();
    let raw = "---\nid: ..\ncreated: t\nupdated: t\n---\n\nx";
    std::fs::write(d.path().join("notes/evil.md"), raw).unwrap();
    let mut c = core(d.path());

    assert!(c.save_image("notes/evil.md", vec![1], "png").is_err());
    assert!(!d.path().join("attachments").exists());
}

#[test]
fn a_self_write_keeps_suppressing_a_repeat_event() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("own write".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let own = d.path().join(&rec.rel_path);
    assert!(c.is_self_write(std::slice::from_ref(&own)));
    // Cloud clients deliver a second batch for the same write; it is still ours.
    assert!(c.is_self_write(std::slice::from_ref(&own)));
    assert!(!c.is_self_write(&[d.path().join("notes/foreign.md")]));
}

/// A Windows overwrite (temp file + rename) reports both `Remove(target)`
/// and `Modify(Name(To), target)` for the same path, so the watcher batch
/// can repeat it. Repeated paths must not consume the record more than once.
#[test]
fn self_write_dedupes_repeated_paths() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("own write".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let own = d.path().join(&rec.rel_path);
    assert!(c.is_self_write(&[own.clone(), own.clone(), own.clone()]));
    assert!(c.is_self_write(&[own]));
}

/// The sweep is opt-in: 0 must leave every trashed note alone.
#[test]
fn trash_retention_is_off_until_a_period_is_set() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("throwaway".into()), None).unwrap();
    c.delete(&rec.rel_path).unwrap();

    assert_eq!(c.purge_old_trash(0), 0);
    assert_eq!(c.list_trash().len(), 1);

    // A generous period also keeps it: the note was trashed just now.
    assert_eq!(c.purge_old_trash(3650), 0);
    assert_eq!(c.list_trash().len(), 1);
}

/// Deleting a note whose file is already gone must be a successful no-op for
/// the caller, while still dropping any stale index row left behind.
#[test]
fn delete_missing_note_is_idempotent_and_drops_stale_index_row() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("already gone".into()), None).unwrap();

    // Simulate another delete request having moved the file after this
    // request read the note, but before its rename reached the store.
    std::fs::remove_file(d.path().join(&rec.rel_path)).unwrap();

    c.delete(&rec.rel_path).unwrap();
    assert!(c.list().is_empty());
    assert!(c.search("already gone").is_empty());
}

/// A second delete of the same path must not fail, nor move a second copy
/// into the trash.
#[test]
fn delete_same_note_twice_is_idempotent() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();

    c.delete(&rec.rel_path).unwrap();
    c.delete(&rec.rel_path).unwrap();

    assert!(c.list().is_empty());
    assert_eq!(c.list_trash().len(), 1);
    assert!(c.list_trash()[0].note.is_some());
}

/// With a period set, an old entry goes and a fresh one stays.
#[test]
fn trash_retention_removes_only_expired_entries() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("old".into()), None).unwrap();
    c.delete(&rec.rel_path).unwrap();

    // Age the deletion stamp (sidecar), which is the authoritative clock for
    // retention — not the note file's mtime.
    let trashed = d.path().join(".trash");
    let entry = std::fs::read_dir(&trashed)
        .unwrap()
        .flatten()
        .next()
        .expect("a trashed note")
        .path();
    let trash_name = entry.file_name().unwrap().to_string_lossy().into_owned();
    let stamp = d
        .path()
        .join(".trash-meta")
        .join(format!("{trash_name}.deleted"));
    let old_seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 40 * 86_400;
    std::fs::write(&stamp, old_seconds.to_string()).unwrap();

    let fresh = c.create(Some("fresh".into()), None).unwrap();
    c.delete(&fresh.rel_path).unwrap();

    assert_eq!(c.purge_old_trash(30), 1);
    assert_eq!(c.list_trash().len(), 1);
}

/// No trustworthy deletion stamp → automatic retention must skip the entry
/// (its mtime may be years old, but the note may have been trashed seconds ago).
#[test]
fn trash_entry_without_stamp_is_never_auto_purged() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("old body".into()), None).unwrap();
    c.delete(&rec.rel_path).unwrap();

    let entry = std::fs::read_dir(d.path().join(".trash"))
        .unwrap()
        .flatten()
        .next()
        .expect("a trashed note")
        .path();
    let trash_name = entry.file_name().unwrap().to_string_lossy().into_owned();
    let stamp = d
        .path()
        .join(".trash-meta")
        .join(format!("{trash_name}.deleted"));
    std::fs::remove_file(&stamp).unwrap();
    let file = std::fs::File::options().write(true).open(&entry).unwrap();
    file.set_times(
        std::fs::FileTimes::new().set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400),
        ),
    )
    .unwrap();

    assert_eq!(
        c.purge_old_trash(1),
        0,
        "unknown deletion time must block auto-purge"
    );
    assert_eq!(c.list_trash().len(), 1);
}

#[test]
fn restore_reindexes_and_search_finds_notes() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("sticky note body".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(c.search("sticky").len(), 1);

    c.delete(&rec.rel_path).unwrap();
    assert!(c.search("sticky").is_empty());
    let trash = c.list_trash();
    assert_eq!(trash.len(), 1);
    assert!(trash[0].note.is_some());

    let restored = c.restore(&trash[0].trash_name).unwrap();
    assert_eq!(restored.body, "sticky note body");
    assert_eq!(c.search("sticky").len(), 1);
}

#[test]
fn locked_notes_hide_body_and_block_save() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("top secret".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    c.vault.lock();

    let locked = c.get(&rec.rel_path).unwrap();
    assert!(locked.locked && locked.encrypted);
    assert_eq!(locked.body, "");
    assert!(
        c.save(
            &rec.rel_path,
            NotePatch {
                body: Some("x".into()),
                ..Default::default()
            }
        )
        .is_err()
    );

    // The list payload follows the same lock rules.
    let listed = c.list();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].locked && listed[0].encrypted);
    assert_eq!(listed[0].body, "");

    c.vault.unlock("pw").unwrap();
    let open = c.get(&rec.rel_path).unwrap();
    assert!(!open.locked);
    assert_eq!(open.body, "top secret");
    assert_eq!(c.list()[0].body, "top secret");
}

#[test]
fn save_reencrypts_encrypted_body_and_keeps_it_off_disk() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("first secret".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    let saved = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("second secret".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(saved.record.body, "second secret");
    assert!(saved.record.encrypted && !saved.record.locked);

    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(!raw.contains("second secret"));
    assert!(raw.contains("encrypted: true"));

    c.vault.lock();
    c.vault.unlock("pw").unwrap();
    assert_eq!(c.get(&rec.rel_path).unwrap().body, "second secret");
}

#[test]
fn encrypt_and_decrypt_require_an_unlocked_vault() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("x".into()), None).unwrap();
    // Not configured yet: the vault is locked.
    assert!(c.encrypt_note(&rec.rel_path).is_err());

    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    c.vault.lock();
    assert!(c.decrypt_note(&rec.rel_path).is_err());

    c.vault.unlock("pw").unwrap();
    let plain = c.decrypt_note(&rec.rel_path).unwrap();
    assert!(!plain.encrypted && !plain.locked);
    assert_eq!(plain.body, "x");
    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(raw.contains("x"));
    assert!(!raw.contains("encrypted"));
}

#[test]
fn vault_status_tracks_lifecycle() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    assert_eq!(
        c.vault_status(),
        VaultStatus {
            configured: false,
            unlocked: false,
            multiple: false,
            has_recovery: false
        }
    );
    c.vault.configure("pw").unwrap();
    assert_eq!(
        c.vault_status(),
        VaultStatus {
            configured: true,
            unlocked: true,
            multiple: false,
            has_recovery: false
        }
    );
    c.vault.lock();
    assert_eq!(
        c.vault_status(),
        VaultStatus {
            configured: true,
            unlocked: false,
            multiple: false,
            has_recovery: false
        }
    );
}

/// R9: the vault is bound to a data root; switching replaces it with a
/// locked instance and drops the old VMK.
#[test]
fn switching_root_locks_the_vault_for_the_new_directory() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let index = first.path().join("index.sqlite");
    let mut c = Core::open(first.path(), &index).unwrap();
    c.vault.configure("pw").unwrap();
    assert!(c.vault_status().unlocked);

    c.switch_root(second.path(), &index).unwrap();
    assert_eq!(
        c.vault_status(),
        VaultStatus {
            configured: false,
            unlocked: false,
            multiple: false,
            has_recovery: false
        }
    );
}

#[test]
fn unreadable_ciphertext_is_reported_instead_of_vanishing() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let rec = c.create(Some("secret body".into()), None).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    // Corrupt the ciphertext (valid base64, wrong GCM tag) behind Core's back.
    let mut note = c.store.load(&rec.rel_path).unwrap();
    note.body = "AAAAAAAAAAAAAAAA".into();
    c.store.save(&rec.rel_path, &note).unwrap();
    c.rebuild_index();
    c.unlock("pw").unwrap();

    assert!(c.list().is_empty(), "an undecryptable row cannot be shown");
    assert_eq!(c.health().undecryptable, 1);
    assert_eq!(c.health_snapshot().undecryptable, 1);
}

#[test]
fn creating_an_encrypted_note_never_writes_plaintext() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let secret = "AI_RESULT_SECRET_1234567890abcdef";
    let rec = c.create_encrypted(Some(secret.into()), None).unwrap();

    assert!(rec.encrypted);
    assert_eq!(rec.body, secret, "the caller still sees plaintext");
    let stored = c.store.load(&rec.rel_path).unwrap();
    assert!(stored.encrypted);
    assert!(!stored.body.contains(secret));
    let raw = std::fs::read(d.path().join(&rec.rel_path)).unwrap();
    assert!(
        !raw.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "the first write must already be ciphertext"
    );
    // The index masks the body too.
    let body_sql = "SELECT body FROM notes WHERE path=?1";
    let conn = rusqlite::Connection::open(d.path().join("index.sqlite")).unwrap();
    let indexed: String = conn
        .query_row(body_sql, [&rec.rel_path], |row| row.get(0))
        .unwrap();
    assert_eq!(indexed, "");
}

#[test]
fn encrypting_a_note_leaves_no_plaintext_in_index_files() {
    let d = tempfile::tempdir().unwrap();
    let idx = d.path().join("index.sqlite");
    let mut c = Core::open(d.path(), &idx).unwrap();
    let secret = "WAL_SECRET_TOKEN_1234567890abcdef";
    let rec = c.create(Some(secret.into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    for suffix in ["", "-wal", "-shm"] {
        let path = d.path().join(format!("index.sqlite{suffix}"));
        let bytes = std::fs::read(&path).unwrap_or_default();
        assert!(
            !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "plaintext survived in {}",
            path.display()
        );
    }
}

/// R11: encrypted bodies never reach SQLite, not even after a rebuild.
#[test]
fn encrypted_body_never_reaches_sqlite() {
    let d = tempfile::tempdir().unwrap();
    let idx_path = d.path().join("index.sqlite");
    let mut c = Core::open(d.path(), &idx_path).unwrap();
    let rec = c.create(Some("zebra secret".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    let body_sql = "SELECT body FROM notes WHERE path=?1";
    let conn = rusqlite::Connection::open(&idx_path).unwrap();
    let body: String = conn
        .query_row(body_sql, [&rec.rel_path], |row| row.get(0))
        .unwrap();
    assert_eq!(body, "");

    c.rebuild_index();
    let body: String = conn
        .query_row(body_sql, [&rec.rel_path], |row| row.get(0))
        .unwrap();
    assert_eq!(body, "");
}

/// Masking must not make every encrypted note look like a duplicate of
/// every other one in the cleanup view.
#[test]
fn encrypted_notes_are_not_reported_as_content_duplicates() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let a = c.create(Some("alpha secret".into()), None).unwrap();
    let b = c.create(Some("bravo secret".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&a.rel_path).unwrap();
    c.encrypt_note(&b.rel_path).unwrap();
    assert!(c.duplicates().is_empty());
}

#[test]
fn encrypted_image_roundtrip() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let rec = c.create(None, None).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    let payload = b"SECRET-IMAGE-DATA".to_vec();
    let snippet = c.save_image(&rec.rel_path, payload.clone(), "png").unwrap();
    assert!(snippet.contains("img-1.png"));

    let dir = d.path().join("attachments").join(&rec.note.id);
    assert!(dir.join("img-1.png.enc").exists());
    assert!(!dir.join("img-1.png").exists());
    // The ciphertext file must not contain the plaintext.
    let raw = std::fs::read(dir.join("img-1.png.enc")).unwrap();
    assert!(!raw.windows(payload.len()).any(|w| w == payload));

    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        payload
    );
    let url = c.attachment_data_url(&rec.rel_path, "img-1.png").unwrap();
    assert!(url.starts_with("data:image/png;base64,"));

    c.vault.lock();
    assert!(c.read_attachment(&rec.rel_path, "img-1.png").is_err());
}

#[test]
fn attachment_mime_follows_the_bytes_not_the_extension() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    // A JPEG stored under a .png name: the webview only renders it when the
    // data URL carries the type the bytes actually have.
    let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
    c.save_image(&rec.rel_path, jpeg, "png").unwrap();
    let url = c.attachment_data_url(&rec.rel_path, "img-1.png").unwrap();
    assert!(
        url.starts_with("data:image/jpeg;base64,"),
        "magic bytes should win over the extension: {url}"
    );
    // A recognised signature also beats a nameless file.
    let png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    c.save_image(&rec.rel_path, png, "png").unwrap();
    let url = c.attachment_data_url(&rec.rel_path, "img-2.png").unwrap();
    assert!(url.starts_with("data:image/png;base64,"));
}

#[test]
fn plain_attachment_read_and_unsafe_names() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save_image(&rec.rel_path, b"png-bytes".to_vec(), "png")
        .unwrap();

    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        b"png-bytes"
    );
    assert!(c.read_attachment(&rec.rel_path, "../evil.png").is_err());
}

#[test]
fn encrypted_bodies_never_reach_sqlite_and_search_after_unlock() {
    let d = tempfile::tempdir().unwrap();
    let idx_path = d.path().join("index.sqlite");
    let mut c = Core::open(d.path(), &idx_path).unwrap();
    let rec = c.create(Some("keyboard zebra".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    c.lock();
    assert_eq!(c.search("zebra").len(), 0);
    c.unlock("pw").unwrap();
    assert_eq!(c.search("zebra").len(), 1);
    // Short queries also reach decrypted bodies via the memory scan.
    assert_eq!(c.search("ze").len(), 1);

    c.lock();
    let conn = rusqlite::Connection::open(&idx_path).unwrap();
    let body: String = conn
        .query_row(
            "SELECT body FROM notes WHERE path=?1",
            [&rec.rel_path],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(body, "");
}

/// 索引不落明文（第一步）：分类为 secret 但未加密的便签，正文不进 `notes`，
/// 也不进 FTS；搜索靠有界的磁盘回退，卡片与编辑器仍从文件读到正文。
#[test]
fn secret_notes_keep_no_body_in_the_index_and_stay_searchable() {
    let d = tempfile::tempdir().unwrap();
    let idx_path = d.path().join("index.sqlite");
    let mut c = Core::open(d.path(), &idx_path).unwrap();
    let token = "ghp_abcdefghijklmnopqrstuvwx1234567890";
    let body = format!("GitHub 部署密钥 {token}");
    let rec = c.create(Some(body.clone()), None).unwrap();
    assert_eq!(rec.category, "secret");
    assert!(!rec.encrypted);

    let conn = rusqlite::Connection::open(&idx_path).unwrap();
    let (stored, norm, hash): (String, String, String) = conn
        .query_row(
            "SELECT body, norm_body, content_hash FROM notes WHERE path=?1",
            [&rec.rel_path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(stored, "", "the row keeps metadata only");
    assert_eq!(norm, "");
    assert_eq!(hash, format!("secret:{}", rec.rel_path));
    let fts_text: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM notes_fts WHERE path=?1 AND norm_body <> ''",
            [&rec.rel_path],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fts_text, 0, "the FTS row carries no body either");

    // Long (FTS) and short (LIKE) queries both reach it from disk.
    assert_eq!(c.search("ghp_abcd").len(), 1);
    assert_eq!(c.search("密钥").len(), 1);
    assert!(c.search("not-in-this-note").is_empty());

    // The card shows a mask, not the secret: the preview of a secret note
    // must not ride along in every list render. The editor still shows what
    // the file holds, and an explicit reveal hands back the preview.
    let item = &c.list_page(0, 10).items[0];
    assert!(item.secret_masked);
    assert!(item.preview.is_empty());
    assert!(item.image_name.is_none());
    assert_eq!(c.get(&rec.rel_path).unwrap().body, body);
    assert_eq!(c.reveal_secret_preview(&rec.rel_path).unwrap(), body);
}

/// 「显示原文」只对「归类为密钥但未加密」的便签有效：普通便签的摘要本来
/// 就已经在列表里，没有可揭示的东西。
#[test]
fn revealing_a_secret_preview_is_refused_for_ordinary_notes() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let ordinary = c.create(Some("普通的一段笔记".into()), None).unwrap();
    let err = c.reveal_secret_preview(&ordinary.rel_path).unwrap_err();
    assert!(
        err.to_string().contains("不是密钥类"),
        "unexpected error: {err}"
    );

    // A note the user filed as a secret by hand is withheld too.
    let secret = c.create(Some("手动标记的正文".into()), None).unwrap();
    c.save(
        &secret.rel_path,
        NotePatch {
            secret: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let page = c.list_page(0, 10);
    let item = page
        .items
        .iter()
        .find(|i| i.rel_path == secret.rel_path)
        .unwrap();
    assert!(item.secret_masked);
    assert!(item.preview.is_empty());
    assert_eq!(
        c.reveal_secret_preview(&secret.rel_path).unwrap(),
        "手动标记的正文"
    );
}

/// 搜索命中一条密钥便签时，结果里也不能带明文摘要。
#[test]
fn search_results_mask_a_secret_note_preview() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let token = "ghp_abcdefghijklmnopqrstuvwx1234567890";
    let rec = c
        .create(Some(format!("GitHub 部署密钥 {token}")), None)
        .unwrap();
    assert_eq!(rec.category, "secret");

    let hits = c.search_summaries("ghp_abcd");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].secret_masked);
    assert!(hits[0].preview.is_empty(), "搜索结果不能带明文摘要");
}

/// 升级时不能只改新写入路径：旧索引里的明文字段要在打开时清掉，并截断 WAL。
#[test]
fn opening_clears_plaintext_an_older_index_kept_for_secret_rows() {
    let d = tempfile::tempdir().unwrap();
    let idx_path = d.path().join("index.sqlite");
    let token = "ghp_OLDINDEXSECRET1234567890123456";
    {
        let mut c = Core::open(d.path(), &idx_path).unwrap();
        c.create(Some(format!("old secret {token}")), None).unwrap();
    }
    // Rewind the index to what the previous version wrote: full plaintext.
    {
        let conn = rusqlite::Connection::open(&idx_path).unwrap();
        // The FTS triggers reindex `norm_body` on update, so this also puts the
        // token into the FTS index exactly like the old version's plaintext row.
        conn.execute(
            "UPDATE notes SET body=?1, norm_body=?1, content_hash='oldhash'",
            [token],
        )
        .unwrap();
    }
    // With `notes/` unreadable the rebuild bails out early, so only the upgrade
    // purge can remove those rows.
    let notes = d.path().join("notes");
    std::fs::rename(&notes, d.path().join("notes-backup")).unwrap();
    std::fs::write(&notes, b"not a directory").unwrap();

    let c = Core::open(d.path(), &idx_path).unwrap();
    let listed = c.list();
    assert_eq!(listed.len(), 1, "the row itself must survive");
    assert_eq!(listed[0].body, "", "its plaintext body must not");
    assert!(c.search(&token[..8]).is_empty());

    // The WAL was truncated, so the copy the old row left there is gone too.
    let wal = d.path().join("index.sqlite-wal");
    let bytes = std::fs::read(&wal).unwrap_or_default();
    assert!(
        !bytes
            .windows(token.len())
            .any(|window| window == token.as_bytes()),
        "plaintext survived in {}",
        wal.display()
    );
}

#[test]
fn dedup_compares_plain_and_encrypted_notes_when_unlocked() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let secret = c.create(Some("same secret body".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&secret.rel_path).unwrap();

    // A plain note with the encrypted note's plaintext is a duplicate.
    let plain = c.create(None, None).unwrap();
    let saved = c
        .save(
            &plain.rel_path,
            NotePatch {
                body: Some("same secret body".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        saved.duplicate.as_ref().map(|dup| dup.rel_path.clone()),
        Some(secret.rel_path.clone())
    );

    // And an encrypted note matching a plain note is flagged too.
    let another = c.create(Some("other secret".into()), None).unwrap();
    c.encrypt_note(&another.rel_path).unwrap();
    let saved = c
        .save(
            &another.rel_path,
            NotePatch {
                body: Some("same secret body".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        saved.duplicate.as_ref().map(|dup| dup.rel_path.clone()),
        Some(plain.rel_path.clone())
    );
}

#[test]
fn batch_encrypts_secret_category_and_restores() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(Some("ghp_abcdefghijklmnopqrstuvwx1234567890".into()), None)
        .unwrap();
    c.vault.configure("pw").unwrap();

    let res = c.batch_encrypt().unwrap();
    assert_eq!(res.encrypted, 1);
    assert_eq!(res.skipped, 0);
    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(!raw.contains("ghp_abcdefghijklmnopqrstuvwx1234567890"));
    assert!(raw.contains("encrypted: true"));

    let res = c.batch_decrypt().unwrap();
    assert_eq!(res.encrypted, 1);
    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(raw.contains("ghp_abcdefghijklmnopqrstuvwx1234567890"));
    assert!(!raw.contains("encrypted"));
}

#[test]
fn encrypt_note_converts_existing_attachments() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
        .unwrap();
    let dir = d.path().join("attachments").join(&rec.note.id);
    assert!(dir.join("img-1.png").exists());

    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    assert!(!dir.join("img-1.png").exists());
    assert!(dir.join("img-1.png.enc").exists());
    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        b"image-bytes"
    );

    c.decrypt_note(&rec.rel_path).unwrap();
    assert!(dir.join("img-1.png").exists());
    assert!(!dir.join("img-1.png.enc").exists());
    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        b"image-bytes"
    );
}

#[test]
fn batch_operations_require_an_unlocked_vault() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.lock();
    assert!(c.batch_encrypt().is_err());
    assert!(c.batch_decrypt().is_err());
}

#[test]
fn excerpt_marker_persists_through_save_and_list() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("quoted paragraph".into()), None).unwrap();

    // Marking an excerpt is metadata-only and must still hit disk.
    c.save(
        &rec.rel_path,
        NotePatch {
            excerpt: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(c.get(&rec.rel_path).unwrap().note.excerpt);
    assert!(c.list()[0].note.excerpt);
    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(raw.contains("excerpt: true"));

    // And it can be cleared again.
    c.save(
        &rec.rel_path,
        NotePatch {
            excerpt: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!c.get(&rec.rel_path).unwrap().note.excerpt);
    let raw = std::fs::read_to_string(d.path().join(&rec.rel_path)).unwrap();
    assert!(!raw.contains("excerpt"));
}

#[test]
fn secret_patch_persists_without_touching_the_body() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("body stays".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            secret: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let got = c.get(&rec.rel_path).unwrap();
    assert!(got.note.secret);
    assert_eq!(got.body, "body stays");
}

#[test]
fn encrypting_a_note_drops_its_vector() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("secret body".into()), None).unwrap();
    c.index.put_vector(&rec.rel_path, "m", &[1.0, 0.0], "t");
    assert_eq!(c.index.vector_count("m"), 1);

    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    assert_eq!(c.index.vector_count("m"), 0);
}

#[test]
fn deleting_a_note_drops_its_vector() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("plain body".into()), None).unwrap();
    c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
    assert_eq!(c.index.vector_count("m"), 1);

    c.delete(&rec.rel_path).unwrap();
    assert_eq!(c.index.vector_count("m"), 0);
}

#[test]
fn switching_root_clears_vectors() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let index = first.path().join("index.sqlite");
    let mut c = Core::open(first.path(), &index).unwrap();
    let rec = c.create(Some("old root".into()), None).unwrap();
    c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
    assert_eq!(c.index.vector_count("m"), 1);

    c.switch_root(second.path(), &index).unwrap();
    assert_eq!(c.index.vector_count("m"), 0);
}

#[test]
fn rebuild_index_prunes_vectors_for_encrypted_notes() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("secret body".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    // Even if a vector somehow survives, a rebuild prunes it.
    c.index.put_vector(&rec.rel_path, "m", &[1.0], "t");
    c.rebuild_index();
    assert_eq!(c.index.vector_count("m"), 0);
}

#[test]
fn forged_ai_config_note_cannot_decrypt_ai_keys() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    crate::ai::config::save_stored(
        d.path(),
        &c.vault,
        "chat",
        &crate::ai::config::AiKey {
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            api_key: zeroize::Zeroizing::new("sk-super-secret-key".into()),
        },
    )
    .unwrap();

    let raw: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(d.path().join(crate::ai::config::AI_FILE)).unwrap(),
    )
    .unwrap();
    let nonce = raw["nonce"].as_str().unwrap().to_owned();
    let ciphertext = raw["ciphertext"].as_str().unwrap().to_owned();

    for (name, aad_version) in [("notes/FORGED1.md", None), ("notes/FORGED2.md", Some(2))] {
        let forged = Note {
            id: "ai-config".into(),
            created: "2026-12-13T00:00:00+08:00".into(),
            updated: "2026-12-13T00:00:00+08:00".into(),
            encrypted: true,
            secret: true,
            crypto: Some(NoteCrypto {
                alg: "aes-256-gcm".into(),
                nonce: nonce.clone(),
                aad_version,
            }),
            body: ciphertext.clone(),
            ..Default::default()
        };
        c.store.save(name, &forged).unwrap();
        assert!(
            c.get(name).is_err(),
            "forged note {name} must not decrypt ai.json.enc"
        );
        assert!(
            c.decrypt_note(name).is_err(),
            "forged note {name} must fail decrypt_note"
        );
    }
}

#[test]
fn unknown_crypto_alg_is_rejected_and_v1_note_still_decrypts() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();

    // Legacy v1 note encrypted with bare note.id AAD.
    let (nonce, ciphertext) = c.vault.encrypt_text(b"01JLEGACY", "legacy secret").unwrap();
    let legacy = Note {
        id: "01JLEGACY".into(),
        created: "2026-12-13T00:00:00+08:00".into(),
        updated: "2026-12-13T00:00:00+08:00".into(),
        encrypted: true,
        secret: true,
        crypto: Some(NoteCrypto {
            alg: "aes-256-gcm".into(),
            nonce: nonce.clone(),
            aad_version: None,
        }),
        body: ciphertext.clone(),
        ..Default::default()
    };
    c.store.save("notes/01JLEGACY.md", &legacy).unwrap();
    assert_eq!(c.get("notes/01JLEGACY.md").unwrap().body, "legacy secret");

    // Tampered algorithm must be rejected.
    let bad_alg = Note {
        crypto: Some(NoteCrypto {
            alg: "none".into(),
            nonce,
            aad_version: None,
        }),
        ..legacy
    };
    c.store.save("notes/01JBADALG.md", &bad_alg).unwrap();
    assert!(c.get("notes/01JBADALG.md").is_err());
}

#[test]
fn category_override_survives_index_rebuild() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(Some("https://example.com/x".into()), None)
        .unwrap();
    assert_eq!(rec.category, "link");

    let saved = c
        .save(
            &rec.rel_path,
            NotePatch {
                category_override: Some("note".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(saved.record.category, "note");
    assert_eq!(saved.record.note.category_override.as_deref(), Some("note"));

    c.rebuild_index();
    let listed = c
        .list()
        .into_iter()
        .find(|r| r.rel_path == rec.rel_path)
        .unwrap();
    assert_eq!(listed.category, "note");
    assert_eq!(listed.note.category_override.as_deref(), Some("note"));

    let cleared = c
        .save(
            &rec.rel_path,
            NotePatch {
                category_override: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(cleared.record.category, "link");
    assert!(cleared.record.note.category_override.is_none());
    c.rebuild_index();
    let listed = c
        .list()
        .into_iter()
        .find(|r| r.rel_path == rec.rel_path)
        .unwrap();
    assert_eq!(listed.category, "link");
    assert!(listed.note.category_override.is_none());
}

#[test]
fn duplicate_keeps_encrypted_notes_encrypted_on_disk_and_off_sqlite() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let orig = c.create(Some("top-secret-password".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&orig.rel_path).unwrap();

    let copy = c.duplicate(&orig.rel_path).unwrap();
    assert_ne!(copy.rel_path, orig.rel_path);
    assert!(copy.encrypted);
    assert!(copy.note.secret);
    assert_eq!(copy.body, "top-secret-password");

    let raw = std::fs::read_to_string(d.path().join(&copy.rel_path)).unwrap();
    assert!(!raw.contains("top-secret-password"));
    assert!(raw.contains("encrypted: true"));

    c.lock();
    assert!(c.duplicate(&orig.rel_path).is_err());
}

#[test]
fn save_can_explicitly_clear_existing_body() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("has content".into()), None).unwrap();
    assert_eq!(rec.body, "has content");

    let cleared = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(cleared.record.body, "");
    assert_eq!(c.get(&rec.rel_path).unwrap().body, "");
}

#[test]
fn a_stale_base_hash_refuses_to_overwrite_an_external_edit() {
    // #1：前端打开时看到的是 "first"，随后外部把正文改成了 "theirs"。前端若仍
    // 拿旧正文提交，必须被拦下，而不是把对方的修改静默覆盖掉。
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("first".into()), None).unwrap();
    let stale = rec.body_hash.clone().expect("plain note exposes a hash");

    // 外部写入（另一个编辑器直接改文件）。
    let abs = d.path().join(&rec.rel_path);
    let mut note = c.store.load(&rec.rel_path).unwrap();
    note.body = "theirs".into();
    c.store.save(&rec.rel_path, &note).unwrap();
    assert!(abs.is_file());

    let refused = c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("mine".into()),
            base_body_hash: Some(stale),
            ..Default::default()
        },
    );
    assert!(refused.is_err(), "a stale base must not overwrite");
    assert_eq!(c.get(&rec.rel_path).unwrap().body, "theirs");

    // 用当前指纹重开后再保存则成功：校验只拦真正的并发覆盖。
    let fresh = c.get(&rec.rel_path).unwrap().body_hash.unwrap();
    let saved = c
        .save(
            &rec.rel_path,
            NotePatch {
                body: Some("mine".into()),
                base_body_hash: Some(fresh),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(saved.record.body, "mine");
}

#[test]
fn list_page_paginates_stably_and_counts_total() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let mut paths = Vec::new();
    for index in 0..5 {
        let rec = c.create(Some(format!("note body {index}")), None).unwrap();
        paths.push(rec.rel_path);
    }
    let all: Vec<String> = c.list().into_iter().map(|r| r.rel_path).collect();

    let first = c.list_page(0, 2);
    assert_eq!(first.total, 5);
    assert_eq!(
        first
            .items
            .iter()
            .map(|r| r.rel_path.as_str())
            .collect::<Vec<_>>(),
        all[..2]
    );
    let second = c.list_page(2, 2);
    assert_eq!(second.total, 5);
    assert_eq!(
        second
            .items
            .iter()
            .map(|r| r.rel_path.as_str())
            .collect::<Vec<_>>(),
        all[2..4]
    );
    let third = c.list_page(4, 2);
    assert_eq!(third.items.len(), 1);
    assert_eq!(third.items[0].rel_path, all[4]);
    // Out-of-range pages are empty, not an error or a wrapped page.
    assert!(c.list_page(50, 10).items.is_empty());
}

#[test]
fn list_page_summarizes_without_shipping_full_bodies() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let long = format!("start\n{}", "x".repeat(1000));
    let plain = c.create(Some(long.clone()), None).unwrap();
    let image = c
        .create(
            Some("![shot](attachments/01JIMG/img-1.png)\nvisible".into()),
            None,
        )
        .unwrap();
    let secret = c.create(Some("hidden body".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&secret.rel_path).unwrap();

    let page = c.list_page(0, 50);
    assert_eq!(page.total, 3);
    let by_path = |rel: &str| page.items.iter().find(|item| item.rel_path == rel).unwrap();
    let plain_item = by_path(&plain.rel_path);
    assert_eq!(plain_item.preview.chars().count(), SUMMARY_PREVIEW_CHARS);
    assert_eq!(c.get(&plain.rel_path).unwrap().body, long);
    assert_eq!(
        by_path(&image.rel_path).image_name.as_deref(),
        Some("img-1.png")
    );

    // Unlocked encrypted notes keep a short preview for the card; locking
    // hides the body and marks the summary locked.
    let unlocked_secret = by_path(&secret.rel_path);
    assert!(!unlocked_secret.locked);
    assert_eq!(unlocked_secret.preview, "hidden body");
    c.lock();
    let locked_secret = c
        .list_page(0, 50)
        .items
        .into_iter()
        .find(|item| item.rel_path == secret.rel_path)
        .unwrap();
    assert!(locked_secret.locked);
    assert!(locked_secret.preview.is_empty());
    assert!(locked_secret.image_name.is_none());
}

#[test]
fn list_page_carries_tags_and_vocabulary_refreshes_on_save() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let first = c.create(Some("甲".into()), None).unwrap();
    let second = c.create(Some("乙".into()), None).unwrap();
    c.save(
        &first.rel_path,
        NotePatch {
            tags: Some(vec!["Rust".into(), "采购".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    c.save(
        &second.rel_path,
        NotePatch {
            tags: Some(vec!["采购".into()]),
            ..Default::default()
        },
    )
    .unwrap();

    // 列表摘要必须带回标签：否则重启后卡片标签与标签筛选都会消失。
    let page = c.list_page(0, 10);
    let tagged = page
        .items
        .iter()
        .find(|item| item.rel_path == first.rel_path)
        .unwrap();
    assert_eq!(tagged.note.tags, vec!["Rust", "采购"]);
    // 全库词表按频率排序：采购出现两次，排在最前。
    assert_eq!(c.tag_vocabulary(), vec!["采购", "Rust"]);

    // 保存新标签后缓存立刻失效，新标签进入词表。
    c.save(
        &second.rel_path,
        NotePatch {
            tags: Some(vec!["采购".into(), "新标签".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    let vocab = c.tag_vocabulary();
    assert_eq!(vocab[0], "采购");
    assert!(vocab.contains(&"新标签".to_string()));

    // 重新打开（索引从文件重建）后标签仍在。
    drop(c);
    let reopened = core(d.path());
    let reloaded = reopened
        .list_page(0, 10)
        .items
        .into_iter()
        .find(|item| item.rel_path == first.rel_path)
        .unwrap();
    assert_eq!(reloaded.note.tags, vec!["Rust", "采购"]);
}

// ---- version history -------------------------------------------------------

fn save_body(core: &mut Core, rel: &str, body: &str) {
    core.save(
        rel,
        NotePatch {
            body: Some(body.into()),
            ..Default::default()
        },
    )
    .unwrap();
}

/// Every body change keeps the text it replaced; a new note starts with one
/// snapshot (the blank body it was created as).
#[test]
fn body_save_keeps_the_previous_text_as_a_version() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    save_body(&mut c, &rec.rel_path, "first");
    save_body(&mut c, &rec.rel_path, "second");

    let versions = c.note_history(&rec.rel_path).unwrap();
    assert_eq!(versions.len(), 2);
    // Newest first: the snapshot taken just before "second" landed.
    let newest = c
        .read_note_version(&rec.rel_path, &versions[0].version)
        .unwrap();
    assert_eq!(newest.body, "first");
    assert!(!newest.encrypted && !newest.locked);
}

/// A snapshot means "the text before this change", so metadata-only edits and
/// saves that do not actually change the text must not create one.
#[test]
fn metadata_only_and_unchanged_saves_do_not_add_versions() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    save_body(&mut c, &rec.rel_path, "first");
    assert_eq!(c.note_history(&rec.rel_path).unwrap().len(), 1);

    save_body(&mut c, &rec.rel_path, "first");
    c.save(
        &rec.rel_path,
        NotePatch {
            color: Some("amber".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(c.note_history(&rec.rel_path).unwrap().len(), 1);
}

/// The snapshot is a byte copy, so an encrypted note keeps ciphertext on disk —
/// and the same decryption path serves both the note and its versions.
#[test]
fn encrypted_versions_stay_ciphertext_on_disk() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("first secret".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    save_body(&mut c, &rec.rel_path, "second secret");

    let id = c.store.load(&rec.rel_path).unwrap().id;
    let versions = c.note_history(&rec.rel_path).unwrap();
    assert_eq!(versions.len(), 1);
    let snapshot = d
        .path()
        .join(".history")
        .join(&id)
        .join(&versions[0].version);
    let raw = std::fs::read_to_string(&snapshot).unwrap();
    assert!(!raw.contains("first secret"), "plaintext leaked: {raw}");

    let unlocked = c
        .read_note_version(&rec.rel_path, &versions[0].version)
        .unwrap();
    assert!(unlocked.encrypted && !unlocked.locked);
    assert_eq!(unlocked.body, "first secret");

    c.vault.lock();
    let locked = c
        .read_note_version(&rec.rel_path, &versions[0].version)
        .unwrap();
    assert!(locked.locked && locked.body.is_empty());
}

/// Snapshots taken while the note was still plaintext must be swept when the
/// note is encrypted: otherwise an older version keeps the plaintext on disk
/// and stays readable after the vault is locked.
#[test]
fn plaintext_versions_are_encrypted_and_masked_after_note_encryption() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    save_body(&mut c, &rec.rel_path, "first secret");
    save_body(&mut c, &rec.rel_path, "second secret");
    let id = c.store.load(&rec.rel_path).unwrap().id;
    let before = c.note_history(&rec.rel_path).unwrap();
    assert!(
        !before.is_empty(),
        "plaintext edits should have created snapshots"
    );

    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    // Every snapshot file on disk must be ciphertext now.
    let history_dir = d.path().join(".history").join(&id);
    for version in c.note_history(&rec.rel_path).unwrap() {
        let raw = std::fs::read_to_string(history_dir.join(&version.version)).unwrap();
        assert!(!raw.contains("first secret"), "plaintext leaked: {raw}");
        assert!(!raw.contains("second secret"), "plaintext leaked: {raw}");
    }

    // Unlocked: versions are readable again (decrypted with the same VMK).
    let unlocked = c
        .read_note_version(&rec.rel_path, &before[0].version)
        .unwrap();
    assert!(unlocked.encrypted && !unlocked.locked);
    assert!(unlocked.body == "second secret" || unlocked.body == "first secret");

    // Locked: no version may hand out its body, even one that used to be plain.
    c.vault.lock();
    let locked = c
        .read_note_version(&rec.rel_path, &before[0].version)
        .unwrap();
    assert!(locked.locked && locked.body.is_empty());
}

/// Restoring is just a save of the old text: the text being replaced becomes a
/// version too, so the restore itself can be undone.
#[test]
fn restoring_an_old_body_keeps_the_replaced_text() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    save_body(&mut c, &rec.rel_path, "first");
    save_body(&mut c, &rec.rel_path, "second");

    let versions = c.note_history(&rec.rel_path).unwrap();
    let old = c
        .read_note_version(&rec.rel_path, &versions[0].version)
        .unwrap();
    save_body(&mut c, &rec.rel_path, &old.body);

    assert_eq!(c.get(&rec.rel_path).unwrap().body, "first");
    let after = c.note_history(&rec.rel_path).unwrap();
    let newest = c
        .read_note_version(&rec.rel_path, &after[0].version)
        .unwrap();
    assert_eq!(newest.body, "second");
}

#[test]
fn versions_can_be_deleted_one_by_one_or_all_at_once() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    for body in ["a", "b", "c"] {
        save_body(&mut c, &rec.rel_path, body);
    }
    let versions = c.note_history(&rec.rel_path).unwrap();
    assert_eq!(versions.len(), 3);

    c.delete_note_version(&rec.rel_path, &versions[0].version)
        .unwrap();
    assert_eq!(c.note_history(&rec.rel_path).unwrap().len(), 2);
    assert_eq!(c.clear_note_history(&rec.rel_path).unwrap(), 2);
    assert!(c.note_history(&rec.rel_path).unwrap().is_empty());
}

/// Retention: the per-note cap keeps the newest versions, and the byte budget
/// drops the oldest first.
#[test]
fn history_retention_keeps_the_newest_versions() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    for body in ["v0", "v1", "v2", "v3", "v4"] {
        save_body(&mut c, &rec.rel_path, body);
    }
    assert_eq!(c.note_history(&rec.rel_path).unwrap().len(), 5);

    assert_eq!(c.store.prune_history(2, 0, u64::MAX), 3);
    let kept = c.note_history(&rec.rel_path).unwrap();
    assert_eq!(kept.len(), 2);
    let newest = c
        .read_note_version(&rec.rel_path, &kept[0].version)
        .unwrap();
    assert_eq!(newest.body, "v3", "the newest versions must survive");

    // A one-byte budget evicts the older version but never the newest one:
    // the latest undo point is protected even when it alone exceeds the cap.
    assert_eq!(c.store.prune_history(20, 0, 1), 1);
    let kept = c.note_history(&rec.rel_path).unwrap();
    assert_eq!(kept.len(), 1);
    let newest = c
        .read_note_version(&rec.rel_path, &kept[0].version)
        .unwrap();
    // The newest snapshot is the text that was current before the last save.
    assert_eq!(newest.body, "v3");
}

// ---- index holds ciphertext (4.5 step 2) -----------------------------------

/// The index keeps an encrypted note's ciphertext (never its plaintext), so an
/// unlocked session can rebuild its searchable text from the row itself.
#[test]
fn encrypted_index_row_holds_ciphertext_and_no_plaintext() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(Some("quokkaorchard plaintext".into()), None)
        .unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    let rows = c.index.encrypted_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rel_path, rec.rel_path);
    assert!(!rows[0].ciphertext.contains("quokkaorchard"));
    assert_eq!(rows[0].alg, NOTE_CRYPTO_ALG);

    // The row also decrypts back to the original text.
    let note = Note {
        id: rows[0].note_id.clone(),
        encrypted: true,
        crypto: Some(NoteCrypto {
            alg: rows[0].alg.clone(),
            nonce: rows[0].nonce.clone(),
            aad_version: rows[0].aad_version,
        }),
        body: rows[0].ciphertext.clone(),
        ..Default::default()
    };
    assert_eq!(
        c.decrypt_note_body(&note).unwrap().as_str(),
        "quokkaorchard plaintext"
    );
}

/// Unlocking rebuilds the searchable text from the index, not from the files:
/// a data folder that is temporarily unavailable must still be searchable.
#[test]
fn unlock_rebuilds_search_from_the_index_without_the_files() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("quokkaorchard notes".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    c.lock();
    assert!(
        c.search("quokkaorchard").is_empty(),
        "locked notes must not match"
    );

    // An unmounted cloud drive: the folder is not there right now.
    let notes = d.path().join("notes");
    let hidden = d.path().join("notes-away");
    std::fs::rename(&notes, &hidden).unwrap();
    c.unlock("pw").unwrap();

    let hits = c.search("quokkaorchard");
    assert_eq!(
        hits.len(),
        1,
        "an unlocked search must read the index, not the files"
    );
    assert_eq!(hits[0].body, "quokkaorchard notes");

    std::fs::rename(&hidden, &notes).unwrap();
}

/// A locked session lists and searches encrypted rows from metadata alone; an
/// unreadable file must not make the row disappear.
#[test]
fn locked_listing_of_encrypted_notes_does_not_read_the_file() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("hidden body".into()), None).unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    c.lock();

    let notes = d.path().join("notes");
    let hidden = d.path().join("notes-away");
    std::fs::rename(&notes, &hidden).unwrap();

    let page = c.list_page(0, 10);
    assert_eq!(page.total, 1);
    assert!(page.items[0].locked);
    assert!(page.items[0].preview.is_empty());
    let records = c.list();
    assert_eq!(records.len(), 1);
    assert!(records[0].locked && records[0].body.is_empty());

    std::fs::rename(&hidden, &notes).unwrap();
}

/// A rebuild while the vault is locked still stores the ciphertext it read from
/// the files, so the next unlock can search the notes.
#[test]
fn a_rebuild_while_locked_keeps_the_ciphertext() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c
        .create(Some("quokkaorchard rebuild".into()), None)
        .unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    c.lock();

    c.rebuild_index();
    assert_eq!(c.index.encrypted_rows().len(), 1);

    c.unlock("pw").unwrap();
    assert_eq!(c.search("quokkaorchard").len(), 1);
}

/// C1: an encrypted note's plaintext must never leak into its filename, even
/// when the template asks for a slug from the first body line.
#[test]
fn encrypted_note_filename_never_contains_plaintext() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.set_filename_template("{date}-{slug}");
    let secret = "hunter2 银行卡密码";
    let rec = c.create_encrypted(Some(secret.into()), None).unwrap();
    assert!(
        !rec.rel_path.contains("hunter2") && !rec.rel_path.contains("银行卡密码"),
        "加密便签文件名不应含明文：{}",
        rec.rel_path
    );

    let copy = c.duplicate(&rec.rel_path).unwrap();
    assert!(
        !copy.rel_path.contains("hunter2") && !copy.rel_path.contains("银行卡密码"),
        "复制加密便签的文件名也不应含明文：{}",
        copy.rel_path
    );

    // 明文便签不受影响：slug 仍来自首行。
    let plain = c.create(Some("购物清单 牛奶".into()), None).unwrap();
    assert!(
        plain.rel_path.contains("购物清单"),
        "明文便签保留 slug：{}",
        plain.rel_path
    );
}

/// C4: permanently deleting a note drops its history once no same-id copy
/// remains anywhere.
#[test]
fn purging_a_trashed_note_drops_orphaned_history() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("v1".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let id = rec.note.id.clone();
    assert_eq!(c.store.list_history(&id).len(), 1);

    c.delete(&rec.rel_path).unwrap();
    let trash_name = c.list_trash()[0].trash_name.clone();
    c.purge_entry(&trash_name).unwrap();
    assert!(
        c.store.list_history(&id).is_empty(),
        "孤儿历史必须随永久删除清理"
    );
}

/// C4: a surviving same-id conflict copy keeps the shared history directory.
#[test]
fn purging_keeps_history_while_a_same_id_copy_survives() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("v1".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let id = rec.note.id.clone();

    // 制造同 id 的冲突副本（网盘同步会产生另一份同 id 的文件）。
    let copy_rel = "notes/conflict-copy.md";
    std::fs::copy(d.path().join(&rec.rel_path), d.path().join(copy_rel)).unwrap();
    c.rebuild_index();
    assert_eq!(c.list().len(), 2);

    c.delete(&rec.rel_path).unwrap();
    let trash_name = c.list_trash()[0].trash_name.clone();
    c.purge_entry(&trash_name).unwrap();
    assert_eq!(
        c.store.list_history(&id).len(),
        1,
        "仍有同 id 存活便签，历史必须保留"
    );
}

/// A5: marking a note secret drops its vector immediately, and prune_vectors
/// also covers leftover vectors of secret notes (not only encrypted ones).
#[test]
fn marking_a_note_secret_drops_its_vector() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("ordinary body".into()), None).unwrap();
    c.index.put_vector(&rec.rel_path, "m", &[1.0, 0.0], "t");
    assert_eq!(c.index.vector_count("m"), 1);

    c.save(
        &rec.rel_path,
        NotePatch {
            secret: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        c.index.vector_count("m"),
        0,
        "标记 secret 后向量必须立即清除"
    );

    // 旧版本残留的密钥便签向量也能被 prune_vectors 清掉。
    c.index.put_vector(&rec.rel_path, "m", &[1.0, 0.0], "t");
    c.index.prune_vectors();
    assert_eq!(
        c.index.vector_count("m"),
        0,
        "prune_vectors 必须覆盖未加密密钥便签"
    );
}

/// C3: a leftover complete .enc next to its plaintext means a crash happened
/// between writing the ciphertext and removing the plaintext; the retry must
/// remove that plaintext, not skip the file by its extension.
#[test]
fn attachment_encryption_retries_after_interruption() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
        .unwrap();
    let dir = d.path().join("attachments").join(&rec.note.id);
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    assert!(dir.join("img-1.png.enc").exists());

    // 模拟崩溃：明文文件又出现（完整 .enc 已在）。
    std::fs::copy(dir.join("img-1.png.enc"), dir.join("img-1.png")).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    assert!(!dir.join("img-1.png").exists(), "重试必须清理残留明文");
    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        b"image-bytes"
    );
}

/// C3: a truncated/corrupt .enc whose plaintext is still present is re-encrypted
/// from that plaintext instead of being trusted by its extension alone.
#[test]
fn corrupt_attachment_ciphertext_is_reencrypted_from_plaintext() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(None, None).unwrap();
    c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
        .unwrap();
    let dir = d.path().join("attachments").join(&rec.note.id);
    // 明文还在，但存在损坏的 .enc（例如上次写入被截断）。
    std::fs::write(dir.join("img-1.png.enc"), b"truncated").unwrap();
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    assert!(!dir.join("img-1.png").exists());
    assert_eq!(
        c.read_attachment(&rec.rel_path, "img-1.png").unwrap(),
        b"image-bytes"
    );
}

/// C3（解密方向）：解密时写出明文后、删除 `.enc` 之前崩溃，会留下「明文 + 完整密文」
/// 并存。重试解密必须覆盖明文并清掉密文；之后再加密也不能因为两份都在而卡住。
#[test]
fn attachment_decryption_retries_after_interruption() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("secret body".into()), None).unwrap();
    c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
        .unwrap();
    let dir = d.path().join("attachments").join(&rec.note.id);
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    // 模拟解密崩溃：明文已写出，`.enc` 还留着。
    let plaintext = c.read_attachment(&rec.rel_path, "img-1.png").unwrap();
    std::fs::write(dir.join("img-1.png"), &plaintext).unwrap();
    assert!(dir.join("img-1.png.enc").exists());

    c.decrypt_note(&rec.rel_path).unwrap();
    assert!(!dir.join("img-1.png.enc").exists(), "重试解密必须清掉密文");
    assert_eq!(
        std::fs::read(dir.join("img-1.png")).unwrap(),
        plaintext,
        "明文内容必须与密文解出的一致"
    );

    // 再加密一次：此时只剩明文，不应残留任何 .enc。
    c.encrypt_note(&rec.rel_path).unwrap();
    assert!(dir.join("img-1.png.enc").exists());
    assert!(!dir.join("img-1.png").exists());
}

/// V1: when an attachment cannot be decrypted, the note body must stay
/// encrypted on disk so batch_decrypt can retry; writing the plaintext body
/// first would flip encrypted=false and strand the .enc attachments.
#[test]
fn decrypt_note_keeps_note_encrypted_when_an_attachment_fails() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("secret body".into()), None).unwrap();
    c.save_image(&rec.rel_path, b"image-bytes".to_vec(), "png")
        .unwrap();
    let dir = d.path().join("attachments").join(&rec.note.id);
    c.vault.configure("pw").unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    // 损坏附件密文，解密附件必然失败。
    std::fs::write(dir.join("img-1.png.enc"), b"corrupt").unwrap();
    assert!(c.decrypt_note(&rec.rel_path).is_err());
    assert!(
        c.store.load(&rec.rel_path).unwrap().encrypted,
        "附件失败时便签必须保持加密"
    );
}

#[test]
fn reconcile_applies_external_create_edit_and_delete_without_a_full_rebuild() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("old body".into()), None).unwrap();

    // Another device edits the note while the app is running.
    let store = NoteStore::new(d.path().to_path_buf());
    let mut note = store.load(&rec.rel_path).unwrap();
    note.body = "new body from sync".into();
    note.updated = "2026-12-17T00:00:00.000Z".into();
    store.save(&rec.rel_path, &note).unwrap();

    c.reconcile_external_changes(&[c.store.abs_path(&rec.rel_path)]);
    let listed = c.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].body, "new body from sync");
    assert_eq!(c.search_limited("sync", 10).len(), 1);

    // The same path disappearing is reconciled as a deletion.
    std::fs::remove_file(d.path().join(&rec.rel_path)).unwrap();
    c.reconcile_external_changes(&[c.store.abs_path(&rec.rel_path)]);
    assert!(c.list().is_empty());
    assert_eq!(c.health_snapshot().readable, 0);
}

#[test]
fn reconcile_ignores_attachment_only_events() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("indexed body".into()), None).unwrap();

    // The note changes on disk, but only an attachment event is reported.
    let store = NoteStore::new(d.path().to_path_buf());
    let mut note = store.load(&rec.rel_path).unwrap();
    note.body = "external body".into();
    store.save(&rec.rel_path, &note).unwrap();

    c.reconcile_external_changes(&[d.path().join("attachments/note-id/img-1.png")]);
    assert_eq!(
        c.list()[0].body,
        "indexed body",
        "an attachment event must not rebuild the note index"
    );

    // The real note path then applies the edit incrementally.
    c.reconcile_external_changes(&[c.store.abs_path(&rec.rel_path)]);
    assert_eq!(c.list()[0].body, "external body");
}

#[test]
fn reconcile_falls_back_to_a_full_scan_for_a_directory_event() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let store = NoteStore::new(d.path().to_path_buf());
    let note = Note {
        id: "EXT".into(),
        created: "t".into(),
        updated: "t".into(),
        body: "from directory event".into(),
        ..Default::default()
    };
    store.save("notes/EXT.md", &note).unwrap();

    c.reconcile_external_changes(&[d.path().join("notes")]);
    let listed = c.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].body, "from directory event");
}

#[test]
fn reconcile_keeps_the_previous_row_when_a_changed_file_is_unreadable() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("keep me".into()), None).unwrap();

    std::fs::write(d.path().join(&rec.rel_path), b"\xff\xfe").unwrap();
    c.reconcile_external_changes(&[c.store.abs_path(&rec.rel_path)]);

    let listed = c.list();
    assert_eq!(listed.len(), 1, "an unreadable file must not look deleted");
    assert_eq!(listed[0].body, "keep me");
    let health = c.health_snapshot();
    assert_eq!(health.skipped.len(), 1);
    assert_eq!(health.total, 1);
    assert_eq!(health.readable, 0);
}

#[test]
fn health_snapshot_does_not_rescan_the_notes_directory() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.create(Some("one".into()), None).unwrap();
    assert_eq!(c.health_snapshot().readable, 1);

    // A broken file appears behind the index's back.
    std::fs::write(d.path().join("notes/broken.md"), b"\xff").unwrap();
    let snapshot = c.health_snapshot();
    assert_eq!(snapshot.readable, 1);
    assert!(
        snapshot.skipped.is_empty(),
        "the cached snapshot must not read the directory"
    );

    // An explicit fresh scan sees it, and the cache now remembers it.
    assert_eq!(c.health().skipped.len(), 1);
    assert_eq!(c.health_snapshot().skipped.len(), 1);
}

#[test]
fn search_summaries_cap_the_preview_and_omit_the_full_body() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let needle = format!("needle {}", "x".repeat(700));
    let rec = c.create(Some(needle), None).unwrap();

    let hits = c.search_summaries("needle");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel_path, rec.rel_path);
    assert_eq!(hits[0].preview.chars().count(), 512);
    assert!(
        hits[0].note.body.is_empty(),
        "a summary must not carry the full body"
    );
}

#[test]
fn metadata_only_save_keeps_fts_row_in_place() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("searchable body".into()), None).unwrap();
    // Keep another FTS row so a delete + reinsert cannot silently reuse rowid 1.
    c.create(Some("anchor note".into()), None).unwrap();
    let index_path = d.path().join("index.sqlite");
    let rowid = |rel: &str| -> i64 {
        rusqlite::Connection::open(&index_path)
            .unwrap()
            .query_row(
                "SELECT rowid FROM notes_fts WHERE path = ?1",
                [rel],
                |row| row.get(0),
            )
            .unwrap()
    };

    let before = rowid(&rec.rel_path);
    c.save(
        &rec.rel_path,
        NotePatch {
            color: Some("blue".into()),
            pinned: Some(true),
            tags: Some(vec!["整理".into()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        rowid(&rec.rel_path),
        before,
        "a metadata-only save must not delete and reinsert the FTS row"
    );
    let listed = c.list_page(0, 10);
    assert_eq!(listed.items[0].note.color.as_deref(), Some("blue"));
    assert!(listed.items[0].note.pinned);
    assert_eq!(listed.items[0].note.tags, vec!["整理"]);
    assert_eq!(c.search_limited("searchable", 10).len(), 1);

    // Keep another row at a higher rowid so a full rewrite cannot reuse ours.
    c.create(Some("anchor two".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            source_title: Some("new title".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let after_title = rowid(&rec.rel_path);
    assert_eq!(
        after_title, before,
        "an update keeps the rowid; the FTS trigger reindexes in place"
    );
    assert_eq!(c.search_limited("new title", 10).len(), 1);

    c.create(Some("anchor three".into()), None).unwrap();
    c.ack(&rec.rel_path);
    assert_eq!(
        rowid(&rec.rel_path),
        after_title,
        "ack only changes front matter and must not rewrite the FTS row"
    );

    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("changed body".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        rowid(&rec.rel_path),
        after_title,
        "a body change reindexes in place through the FTS trigger"
    );
    assert_eq!(c.search_limited("changed", 10).len(), 1);
    assert!(
        c.search_limited("searchable", 10).is_empty(),
        "the replaced body must not stay searchable"
    );
}

#[test]
fn duplicate_groups_serialize_flat_metadata_without_bodies() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.create(Some("same long body".into()), None).unwrap();
    c.create(Some("same long body".into()), None).unwrap();

    let groups = c.duplicates();
    assert_eq!(groups.len(), 1);
    let value = serde_json::to_value(&groups).unwrap();
    let note = &value[0]["notes"][0];
    assert!(note.get("relPath").is_some());
    assert!(note.get("updated").is_some());
    assert!(note.get("sourceTitle").is_some() || note["sourceTitle"].is_null());
    assert!(
        note.get("note").is_none(),
        "duplicate rows must not carry the nested note object"
    );
    assert!(note.get("contentHash").is_none());
    assert!(note.get("body").is_none());
}

#[test]
fn metadata_save_on_an_encrypted_note_keeps_preview_search_and_cache() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let rec = c.create(Some("secret searchable".into()), None).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    c.save(
        &rec.rel_path,
        NotePatch {
            color: Some("blue".into()),
            tags: Some(vec!["钥匙".into()]),
            ..Default::default()
        },
    )
    .unwrap();

    let page = c.list_page(0, 10);
    let item = page
        .items
        .iter()
        .find(|i| i.rel_path == rec.rel_path)
        .unwrap();
    assert_eq!(item.preview, "secret searchable");
    assert_eq!(item.note.color.as_deref(), Some("blue"));
    assert_eq!(item.note.tags, vec!["钥匙"]);
    assert_eq!(c.search_limited("searchable", 10).len(), 1);

    // A body edit still re-encrypts and refreshes the unlocked preview/cache.
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("new secret body".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let stored = c.store.load(&rec.rel_path).unwrap();
    assert!(stored.encrypted);
    assert_ne!(stored.body, "new secret body");
    let page = c.list_page(0, 10);
    let item = page
        .items
        .iter()
        .find(|i| i.rel_path == rec.rel_path)
        .unwrap();
    assert_eq!(item.preview, "new secret body");
    assert_eq!(c.search_limited("new secret", 10).len(), 1);
}

#[test]
fn encrypted_same_body_save_keeps_index_ciphertext_in_sync() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let rec = c.create(Some("same secret".into()), None).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();

    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("same secret".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let file = c.store.load(&rec.rel_path).unwrap();
    let row = c
        .index
        .encrypted_rows()
        .into_iter()
        .find(|row| row.rel_path == rec.rel_path)
        .expect("encrypted index row");
    assert_eq!(row.ciphertext, file.body);
    assert_eq!(row.nonce, file.crypto.unwrap().nonce);
    assert_eq!(c.search_limited("same secret", 10).len(), 1);
}

#[test]
fn source_url_matches_through_both_fts_and_short_like_branches() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let rec = c.create(Some("正文里没有网址".into()), None).unwrap();
    c.save(
        &rec.rel_path,
        NotePatch {
            source_url: Some("https://x.io/p".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Two chars take the LIKE branch; three+ take the FTS trigram branch.
    assert_eq!(c.search("x.").len(), 1);
    assert_eq!(c.search("x.io").len(), 1);
}

#[test]
fn withheld_search_text_is_cached_and_invalidated_on_change_and_lock() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    let token = "ghp_abcdefghijklmnopqrstuvwx1234567890";
    let rec = c.create(Some(format!("secret {token}")), None).unwrap();
    assert_eq!(c.search_limited("ghp_abcd", 10).len(), 1);
    assert!(c.withheld_search_cache.borrow().contains_key(&rec.rel_path));

    let next = "ghp_zyxwvutsrqponmlkjihgfedcba0987654321";
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some(format!("secret {next}")),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        !c.withheld_search_cache.borrow().contains_key(&rec.rel_path),
        "a save must invalidate the cached search text"
    );
    assert!(c.search_limited("ghp_abcd", 10).is_empty());
    assert_eq!(c.search_limited("ghp_zyxw", 10).len(), 1);
    assert!(c.withheld_search_cache.borrow().contains_key(&rec.rel_path));

    c.lock();
    assert!(
        c.withheld_search_cache.borrow().is_empty(),
        "locking must drop cached secret plaintext"
    );
    // The fallback still works after locking; it rebuilds lazily.
    assert_eq!(c.search_limited("ghp_zyxw", 10).len(), 1);
}

/// Changing the master password rotates the VMK and re-encrypts every
/// ciphertext (notes, history, trash, attachments). Recovery stays bound; a
/// missing/wrong recovery key refuses before touching anything.
#[test]
fn password_rotation_rekeys_notes_history_trash_and_attachments() {
    const RECOVERY: &str = "ABCDEF-GHJKMNPQ-RSTUVW-234567";
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure_with_recovery("old-pw", RECOVERY).unwrap();

    let rec = c.create(None, None).unwrap();
    let rel = rec.rel_path.clone();
    save_body(&mut c, &rel, "first secret");
    c.encrypt_note(&rel).unwrap();
    save_body(&mut c, &rel, "second secret");
    let id = c.store.load(&rel).unwrap().id;

    // Encrypted attachment: write a plaintext file into the note's attachment
    // directory, then let encrypt_note's retry path seal it.
    let att_dir = c.store.attachments_dir(&id).unwrap();
    std::fs::create_dir_all(&att_dir).unwrap();
    std::fs::write(att_dir.join("pic.txt"), b"attachment-secret").unwrap();
    c.encrypt_note(&rel).unwrap();
    let enc_path = att_dir.join("pic.txt.enc");
    assert!(enc_path.is_file());
    let old_attachment_bytes = std::fs::read(&enc_path).unwrap();

    // A second encrypted note that gets trashed (its file keeps ciphertext).
    let trashed = c.create(Some("trash secret".into()), None).unwrap();
    c.encrypt_note(&trashed.rel_path).unwrap();
    let trashed_path = c.store.abs_path(&trashed.rel_path);
    c.delete(&trashed.rel_path).unwrap();
    let trash_file = std::fs::read_dir(d.path().join(".trash"))
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    assert!(trash_file.is_file());
    assert!(!trashed_path.exists());

    let old_note_raw = std::fs::read_to_string(d.path().join(&rel)).unwrap();
    let old_config = std::fs::read(d.path().join("vault.json")).unwrap();
    let old_meta = std::fs::read_to_string(d.path().join(".vault-meta.json")).unwrap();

    // A bound recovery key must be re-entered; otherwise nothing is written.
    assert!(matches!(
        c.vault.prepare_rotation("old-pw", "new-pw", None),
        Err(crate::vault::crypto::VaultError::RecoveryKeyRequired)
    ));
    assert!(matches!(
        c.vault
            .prepare_rotation("old-pw", "new-pw", Some("WRONG-KEY")),
        Err(crate::vault::crypto::VaultError::WrongRecoveryKey)
    ));
    assert_eq!(
        std::fs::read(d.path().join("vault.json")).unwrap(),
        old_config
    );

    let plan = c
        .vault
        .prepare_rotation("old-pw", "new-pw", Some(RECOVERY))
        .unwrap();
    let old_vmk = plan.old_vmk.clone();
    let new_vmk = plan.new_vmk.clone();
    assert_ne!(old_vmk.as_ref(), new_vmk.as_ref());
    c.apply_rotation(plan).unwrap();
    assert!(!d.path().join(".vault-rekey.json").exists());
    assert_ne!(
        std::fs::read_to_string(d.path().join(".vault-meta.json")).unwrap(),
        old_meta
    );

    // Note ciphertext changed and is sealed under the new key only.
    let new_note_raw = std::fs::read_to_string(d.path().join(&rel)).unwrap();
    assert_ne!(old_note_raw, new_note_raw);
    let disk_note = c.store.load(&rel).unwrap();
    let crypto = disk_note.crypto.clone().unwrap();
    let aad = super::note_aad_v2(&disk_note.id);
    let old_vault = crate::vault::Vault::with_key(d.path().to_path_buf(), old_vmk.clone());
    let new_vault = crate::vault::Vault::with_key(d.path().to_path_buf(), new_vmk.clone());
    assert!(
        old_vault
            .decrypt_text(&aad, &crypto.nonce, &disk_note.body)
            .is_err()
    );
    assert_eq!(
        new_vault
            .decrypt_text(&aad, &crypto.nonce, &disk_note.body)
            .unwrap()
            .as_str(),
        "second secret"
    );
    // Attachment bytes changed and decrypt with the new key only.
    let new_attachment_bytes = std::fs::read(&enc_path).unwrap();
    assert_ne!(old_attachment_bytes, new_attachment_bytes);

    // History snapshots decrypt under the new key and remain readable.
    let history = c.note_history(&rel).unwrap();
    assert!(!history.is_empty());
    for version in &history {
        let snapshot = c.read_note_version(&rel, &version.version).unwrap();
        assert!(!snapshot.locked && snapshot.encrypted);
    }

    // New password and the same recovery key both open the vault, now with the new VMK.
    let mut via_password = crate::vault::Vault::new(d.path().to_path_buf());
    via_password.unlock("new-pw").unwrap();
    let mut via_recovery = crate::vault::Vault::new(d.path().to_path_buf());
    via_recovery.unlock(RECOVERY).unwrap();
    assert_eq!(
        via_password.current_key().unwrap().as_ref(),
        via_recovery.current_key().unwrap().as_ref()
    );
    assert_eq!(via_password.current_key().unwrap().as_ref(), &*new_vmk);

    // Old password no longer unlocks; restoring the old config is rejected by
    // the authoritative generation.
    let mut old_pw = crate::vault::Vault::new(d.path().to_path_buf());
    assert!(old_pw.unlock("old-pw").is_err());
    std::fs::write(d.path().join("vault.json"), &old_config).unwrap();
    let mut rolled_back = crate::vault::Vault::new(d.path().to_path_buf());
    assert!(rolled_back.unlock("old-pw").is_err());

    // The old config write above overwrote vault.json in this temp dir, but
    // the previous Core `c` still holds the rotated VMK: verify notes, history
    // and trash are readable under the new key.
    assert_eq!(c.get(&rel).unwrap().body, "second secret");
    assert!(
        !c.read_note_version(&rel, &history[0].version)
            .unwrap()
            .body
            .is_empty()
    );
    assert!(trash_file.is_file());
}

/// A rebuild that scans files in chunks (the lock is released between chunks
/// in the command layer) must not lose rows, and must keep the previous row
/// of a file that exists on disk but cannot be read this round.
#[test]
fn chunked_rebuild_keeps_every_row_and_preserves_unreadable() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let mut rels = Vec::new();
    for i in 0..5 {
        rels.push(c.create(Some(format!("note {i}")), None).unwrap().rel_path);
    }
    let broken = rels[2].clone();
    // Same simulation as cold_start_keeps_rows_for_unreadable_files: the file
    // exists but its bytes are not valid UTF-8.
    std::fs::write(d.path().join(&broken), b"\xff\xfe\x00").unwrap();

    let store = c.store.clone();
    let mut scan = RebuildScan::new();
    for chunk in store.note_files().chunks(2) {
        for rel in chunk {
            match store.load_for_scan(rel) {
                Ok(loaded) => scan.push_loaded(loaded),
                Err(skipped) => scan.push_skipped(skipped),
            }
        }
    }
    c.finish_rebuild_scan(scan, true);

    let listed = c.list();
    assert_eq!(listed.len(), 5, "chunked rebuild must keep every row");
    let broken_row = listed.iter().find(|r| r.rel_path == broken).unwrap();
    assert_eq!(broken_row.body, "note 2");
    assert_eq!(c.health().skipped.len(), 1);
}

/// Off-lock rebuilds compare this counter before swapping in their rows; it
/// must advance on every note write so a mid-scan save is never overwritten.
#[test]
fn write_epoch_advances_on_note_writes() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    let before = c.write_epoch();
    let rec = c.create(Some("hello".into()), None).unwrap();
    assert!(c.write_epoch() > before);
    let after_create = c.write_epoch();
    c.save(
        &rec.rel_path,
        NotePatch {
            body: Some("changed".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(c.write_epoch() > after_create);
}

/// A crash after migrating some/all ciphertexts but before the new config is
/// committed is healed on the next unlock with the old password: the journal
/// yields the new VMK, the migration resumes idempotently, and the new config
/// (with the new password) is committed.
#[test]
fn interrupted_rotation_resumes_on_unlock() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("old-pw").unwrap();
    let rec = c.create(Some("before crash".into()), None).unwrap();
    c.encrypt_note(&rec.rel_path).unwrap();
    save_body(&mut c, &rec.rel_path, "after edit");

    let plan = c.vault.prepare_rotation("old-pw", "new-pw", None).unwrap();
    let old_vault = crate::vault::Vault::with_key(d.path().to_path_buf(), plan.old_vmk.clone());
    let new_vault = crate::vault::Vault::with_key(d.path().to_path_buf(), plan.new_vmk.clone());
    // Simulate: journal written + data re-encrypted, then crash before commit.
    crate::vault::rekey::write_journal(d.path(), &plan.journal).unwrap();
    c.migrate_ciphertexts(&old_vault, &new_vault).unwrap();
    assert!(d.path().join(".vault-rekey.json").exists());

    // Old config still on disk; unlocking with the old password resumes.
    c.vault.lock();
    c.unlock("old-pw").unwrap();
    assert!(!d.path().join(".vault-rekey.json").exists());
    assert_eq!(c.get(&rec.rel_path).unwrap().body, "after edit");
    // The committed config now opens with the new password, not the old one.
    let mut v = crate::vault::Vault::new(d.path().to_path_buf());
    v.unlock("new-pw").unwrap();
    let mut old = crate::vault::Vault::new(d.path().to_path_buf());
    assert!(old.unlock("old-pw").is_err());
}

/// 别名 = 带 `agent:<别名>` 标签的加密便签：存进去后能按别名取回明文，
/// 只对外暴露元信息；同名再存是覆盖原便签而不是新建一条。
#[test]
fn alias_secret_round_trip_updates_in_place_and_lists_metadata_only() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.unlock("pw").unwrap();

    c.store_secret_for_alias("github", "first-secret-value")
        .unwrap();
    let infos = c.alias_infos();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].alias, "github");
    assert!(infos[0].tags.iter().any(|tag| tag == "agent:github"));
    let (rel, body) = c.secret_body_for_alias("github").unwrap();
    assert_eq!(body.as_str(), "first-secret-value");
    // 明文不落盘：文件里只有密文。
    let raw = std::fs::read_to_string(d.path().join(&rel)).unwrap();
    assert!(!raw.contains("first-secret-value"));

    // 同名再存：覆盖原便签的正文，别名仍只有一个。
    c.store_secret_for_alias("github", "second-secret-value")
        .unwrap();
    let infos = c.alias_infos();
    assert_eq!(infos.len(), 1);
    let (_, body) = c.secret_body_for_alias("github").unwrap();
    assert_eq!(body.as_str(), "second-secret-value");

    // 移除别名只摘标签，便签本身还在。
    assert!(c.remove_alias("github").unwrap());
    assert!(c.alias_infos().is_empty());
    assert!(c.secret_body_for_alias("github").is_none());
    assert_eq!(c.list().len(), 1);
    assert!(!c.remove_alias("github").unwrap());
}

/// 保险箱锁定时不能存别名，也取不到明文。
#[test]
fn alias_secrets_need_an_unlocked_vault() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.unlock("pw").unwrap();
    c.store_secret_for_alias("github", "locked-secret").unwrap();
    c.lock();
    assert!(c.secret_body_for_alias("github").is_none());
    let err = c
        .store_secret_for_alias("github", "nope")
        .unwrap_err()
        .to_string();
    assert!(err.contains("保险箱已锁定"), "{err}");
}

#[test]
fn template_notes_are_secret_and_encrypted_when_the_vault_is_unlocked() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    // No vault: a plaintext secret note whose preview stays masked in the list.
    let plain = c
        .create_template(
            "site: https://example.com\nusername: me\n{{PASSWORD_hy6tangoh}}: hunter2",
            "login",
        )
        .unwrap();
    assert_eq!(plain.note.template.as_deref(), Some("login"));
    assert!(plain.note.secret && !plain.encrypted);
    let summary = c.summary_of(&plain);
    assert!(summary.secret_masked);
    assert_eq!(summary.preview, "");
    assert_eq!(summary.note.template.as_deref(), Some("login"));

    // Unlocked vault: encrypted before the first write.
    c.vault.configure("pw").unwrap();
    c.unlock("pw").unwrap();
    let sealed = c
        .create_template("baseUrl: https://api.example.com\nkey: sk-123", "apikey")
        .unwrap();
    let raw = std::fs::read_to_string(d.path().join(&sealed.rel_path)).unwrap();
    assert!(!raw.contains("sk-123"), "{raw}");
    assert!(raw.contains("template: apikey"), "{raw}");
    let listed = c.list();
    let found = listed
        .iter()
        .find(|record| record.rel_path == sealed.rel_path)
        .unwrap();
    assert_eq!(found.note.template.as_deref(), Some("apikey"));
    assert!(found.encrypted && found.note.secret);

    let dup = c.duplicate(&plain.rel_path).unwrap();
    assert_eq!(dup.note.template.as_deref(), Some("login"));

    assert!(c.create_template("x", "nope").is_err());
}

#[test]
fn agent_alias_template_creates_and_overwrites_an_encrypted_tagged_note() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.unlock("pw").unwrap();
    let first = c.create_alias_note("npm", "value-one").unwrap();
    assert!(first.encrypted && first.note.encrypted);
    assert_eq!(first.note.tags, vec!["agent:npm".to_string()]);
    assert_eq!(
        c.secret_body_for_alias("npm").unwrap().1.as_str(),
        "value-one"
    );

    let again = c.create_alias_note("  npm  ", "value-two").unwrap();
    assert_eq!(again.rel_path, first.rel_path);
    assert_eq!(
        c.secret_body_for_alias("npm").unwrap().1.as_str(),
        "value-two"
    );
    assert_eq!(c.list().len(), 1);

    assert!(c.create_alias_note("", "x").is_err());
    assert!(c.create_alias_note(&"a".repeat(35), "x").is_err());
    assert!(c.create_alias_note("ok", "   ").is_err());
    c.lock();
    assert!(c.create_alias_note("other", "x").is_err());
}

#[test]
fn todo_template_is_a_plain_note_with_a_task_list() {
    let d = tempfile::tempdir().unwrap();
    let mut c = core(d.path());
    c.vault.configure("pw").unwrap();
    c.unlock("pw").unwrap();
    let rec = c
        .create_template("- [ ] 交季度报表 @2026-12-31\n- [ ] 预约体检", "todo")
        .unwrap();
    assert_eq!(rec.note.template.as_deref(), Some("todo"));
    assert!(!rec.note.secret);
    assert!(!rec.encrypted);
    assert_eq!(rec.body, "- [ ] 交季度报表 @2026-12-31\n- [ ] 预约体检");
    let summary = c.summary_of(&rec);
    assert!(!summary.secret_masked);
    assert!(summary.preview.contains("交季度报表"));
}
