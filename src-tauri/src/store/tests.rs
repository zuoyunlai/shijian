use super::*;
use crate::note::Note;

#[test]
fn is_safe_id_accepts_ulids_and_rejects_traversal() {
    assert!(is_safe_id("01JBX9Z6Q4YV7N8M3K2P1R0S5T"));
    assert!(is_safe_id("hello_world-123"));
    for bad in ["", ".", "..", "../x", r"C:\x", "a/b", "a b", "a.b", "é"] {
        assert!(!is_safe_id(bad), "expected {bad:?} to be rejected");
    }
}

/// Several saves inside one millisecond share a stamp, so the `~NNN` counter
/// is what orders them. Sorting the raw names would put the whole group back
/// to front-to-back (`~` sorts before `.`), which made retention keep the
/// oldest bodies.
#[test]
fn same_millisecond_snapshots_list_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = NoteStore::new(dir.path().to_path_buf());
    let history = dir.path().join(HISTORY_DIR).join("01J1");
    std::fs::create_dir_all(&history).unwrap();
    let stamp = "2026-12-16T10-00-00-000Z";
    std::fs::write(history.join(format!("{stamp}.md")), "v0").unwrap();
    for counter in 1..=4 {
        std::fs::write(history.join(format!("{stamp}~{counter:03}.md")), "v").unwrap();
    }

    let names: Vec<String> = store
        .list_history("01J1")
        .into_iter()
        .map(|version| version.name)
        .collect();
    let expected: Vec<String> = (0..=4)
        .rev()
        .map(|counter| match counter {
            0 => format!("{stamp}.md"),
            counter => format!("{stamp}~{counter:03}.md"),
        })
        .collect();
    assert_eq!(names, expected);
}

/// A name that collides with an existing snapshot gets a counter that
/// [`history_sort_key`] can read back.
#[test]
fn history_target_counts_collisions_in_a_parsable_suffix() {
    let dir = tempfile::tempdir().unwrap();
    let stamp = "2026-12-16T10-00-00-000Z";
    let first = history_target(dir.path(), stamp);
    assert_eq!(
        first.file_name().unwrap(),
        OsStr::new("2026-12-16T10-00-00-000Z.md")
    );
    std::fs::write(&first, "a").unwrap();
    let second = history_target(dir.path(), stamp);
    assert_eq!(
        second.file_name().unwrap(),
        OsStr::new("2026-12-16T10-00-00-000Z~001.md")
    );
    assert!(
        history_sort_key("2026-12-16T10-00-00-000Z.md")
            < history_sort_key("2026-12-16T10-00-00-000Z~001.md")
    );
}

#[test]
fn attachment_file_rejects_traversal_names() {
    let store = NoteStore::new(std::path::PathBuf::from("root"));
    let expected = std::path::Path::new("root").join("attachments/01J1/img-1.png");
    assert_eq!(store.attachment_file("01J1", "img-1.png"), Some(expected));
    // Synced names may contain non-ASCII; only separators and dot names are
    // dangerous.
    assert!(store.attachment_file("01J1", "图 1.png").is_some());
    for bad in ["", ".", "..", "../x.png", r"..\x.png", "a/b.png", "C:x"] {
        assert!(
            store.attachment_file("01J1", bad).is_none(),
            "expected {bad:?} to be rejected"
        );
    }
    // An unsafe note id yields no path even with a safe name.
    assert!(store.attachment_file("..", "img-1.png").is_none());
}

#[test]
fn trash_with_traversal_id_leaves_store_intact() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    std::fs::create_dir_all(dir.path().join("notes")).unwrap();
    let raw = "---\nid: ..\ncreated: t\nupdated: t\n---\n\nx";
    std::fs::write(dir.path().join("notes/evil.md"), raw).unwrap();

    s.delete_to_trash("notes/evil.md").unwrap();

    // An unsafe id must not turn `attachments/..` (the data root) into a
    // rename target: the notes directory and root survive, the note is trashed.
    assert!(dir.path().join("notes").exists());
    assert!(dir.path().join(".trash/evil.md").exists());
    assert_eq!(s.count_notes(), 0);
}

#[test]
fn save_load_roundtrip_and_no_tmp_left() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let rel = s.new_note_path("01J1");
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        source_url: None,
        source_title: None,
        source_app: None,
        color: None,
        pinned: false,
        secret: false,
        body: "hi".into(),
        ..Default::default()
    };
    s.save(&rel, &n).unwrap();
    assert_eq!(s.load(&rel).unwrap(), n);
    assert!(
        !dir.path()
            .join(&rel)
            .with_extension("md")
            .parent()
            .unwrap()
            .read_dir()
            .unwrap()
            .any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
fn invalid_files_are_skipped_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    std::fs::create_dir_all(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/broken.md"), b"\xff\xfe\x00").unwrap();
    let (loaded, skipped) = s.load_all();
    assert!(loaded.is_empty());
    assert_eq!(skipped.len(), 1);
}

#[test]
fn delete_keeps_attachments_while_duplicate_id_exists() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        ..Default::default()
    };
    s.save("notes/01J1.md", &n).unwrap();
    s.save("notes/01J1 (1).md", &n).unwrap(); // 模拟冲突副本
    std::fs::create_dir_all(dir.path().join("attachments/01J1")).unwrap();
    std::fs::write(dir.path().join("attachments/01J1/a.png"), b"x").unwrap();
    s.delete_to_trash("notes/01J1 (1).md").unwrap();
    assert!(dir.path().join("attachments/01J1").exists()); // 仍有同 id 文件，附件不动
    s.delete_to_trash("notes/01J1.md").unwrap();
    assert!(!dir.path().join("attachments/01J1").exists()); // 最后一个才移走
}

#[test]
fn purge_keeps_attachments_while_another_trashed_copy_shares_the_id() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        ..Default::default()
    };
    s.save("notes/A.md", &n).unwrap();
    s.save("notes/B.md", &n).unwrap();
    std::fs::create_dir_all(dir.path().join("attachments/01J1")).unwrap();
    std::fs::write(dir.path().join("attachments/01J1/a.png"), b"x").unwrap();

    s.delete_to_trash("notes/A.md").unwrap();
    s.delete_to_trash("notes/B.md").unwrap();

    let has_dir = || {
        std::fs::read_dir(dir.path().join(".trash"))
            .unwrap()
            .flatten()
            .any(|entry| entry.path().is_dir())
    };
    assert!(has_dir());

    // Purging one copy must leave the attachment directory for the other
    // trashed copy, which is still restorable.
    s.purge_entry("A.md").unwrap();
    assert!(has_dir(), "the other trashed copy still owns the images");

    s.purge_entry("B.md").unwrap();
    assert!(!has_dir(), "the last copy takes the images with it");
}

#[test]
fn trashed_attachment_lookup_does_not_match_a_longer_id() {
    // `.trash/` 里同时存在 id "AB" 与 id "AB-1" 的附件目录：前缀匹配会让
    // 清理 "AB" 时误删 "AB-1" 的图片。新命名 "{id}.{timestamp}" 按首个 '.'
    // 精确切分，旧命名 "{id}-{数字时间戳}" 才按 '-' 归属。
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let trash = dir.path().join(".trash");
    let mk = |name: &str| {
        let path = trash.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let own_new = mk("AB.2026-12-15T10-00-00Z");
    let own_legacy = mk("AB-20261215100000");
    let other = mk("AB-1.2026-12-15T10-00-00Z");
    let unrelated = mk("A.2026-12-15T10-00-00Z");

    let mut found = s.trashed_attachment_dirs("AB");
    found.sort();
    assert_eq!(
        found,
        vec![own_legacy, own_new],
        "只认属于 AB 的目录，不能把 AB-1 的附件当成自己的"
    );
    assert!(!found.contains(&other));
    assert!(!found.contains(&unrelated));
    assert!(s.trashed_attachment_dirs("AB-1").contains(&other));
}

#[test]
fn migrate_copies_notes_and_attachments_without_overwrite() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        ..Default::default()
    };
    s.save("notes/01J1.md", &n).unwrap();
    std::fs::create_dir_all(src.path().join("attachments/01J1")).unwrap();
    std::fs::write(src.path().join("attachments/01J1/a.png"), b"x").unwrap();
    let copied = s.copy_store_to(dst.path()).unwrap();
    assert_eq!(copied, 2);
    assert!(dst.path().join("notes/01J1.md").exists());
    assert!(dst.path().join("attachments/01J1/a.png").exists());
}

#[test]
fn migrate_copies_vault_config_with_the_notes() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    std::fs::write(src.path().join("vault.json"), b"{\"version\":1}").unwrap();
    // Unrelated JSON at the root must not be copied.
    std::fs::write(src.path().join("notes.json"), b"{}").unwrap();

    s.copy_store_to(dst.path()).unwrap();
    assert_eq!(
        std::fs::read(dst.path().join("vault.json")).unwrap(),
        b"{\"version\":1}"
    );
    assert!(!dst.path().join("notes.json").exists());
}

#[test]
fn migrate_copies_ai_key_file() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    std::fs::write(src.path().join("ai.json.enc"), b"{\"version\":1}").unwrap();
    s.copy_store_to(dst.path()).unwrap();
    assert!(dst.path().join("ai.json.enc").exists());
}

#[test]
fn migrate_skips_existing_target_files() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let s = NoteStore::new(src.path().to_path_buf());
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        body: "source".into(),
        ..Default::default()
    };
    s.save("notes/01J1.md", &n).unwrap();
    // The target already holds a same-named file: it must not be overwritten.
    std::fs::create_dir_all(dst.path().join("notes")).unwrap();
    std::fs::write(dst.path().join("notes/01J1.md"), "keep me").unwrap();
    let copied = s.copy_store_to(dst.path()).unwrap();
    assert_eq!(copied, 0);
    assert_eq!(
        std::fs::read_to_string(dst.path().join("notes/01J1.md")).unwrap(),
        "keep me"
    );
}

#[test]
fn restore_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let n = Note {
        id: "01J1".into(),
        created: "t".into(),
        updated: "t".into(),
        body: "hello".into(),
        ..Default::default()
    };
    s.save("notes/01J1.md", &n).unwrap();
    s.delete_to_trash("notes/01J1.md").unwrap();
    let trash_name = s.list_trash().first().unwrap().trash_name.clone();
    let rel = s.restore(&trash_name).unwrap();
    assert_eq!(rel, "notes/01J1.md");
    assert_eq!(s.load(&rel).unwrap(), n);
}

#[test]
fn store_rejects_traversal_absolute_and_reserved_paths() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    std::fs::write(dir.path().join("vault.json"), b"keep-me").unwrap();
    std::fs::create_dir_all(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/A.md"), "---\nid: A\n---\n\nhi").unwrap();
    std::fs::create_dir_all(dir.path().join(".trash/subdir")).unwrap();
    std::fs::write(dir.path().join(".trash/subdir/x.txt"), b"x").unwrap();

    let bad_rels = [
        "../vault.json",
        "notes/../vault.json",
        "notes/sub/A.md",
        "notes\\A.md",
        "vault.json",
        "notes/CON.md",
        "notes/A.md.",
        "/etc/passwd",
        "C:\\Windows\\win.ini",
    ];
    for bad in bad_rels {
        assert!(s.load(bad).is_err(), "load must reject {bad}");
        assert!(
            s.save(bad, &Note::default()).is_err(),
            "save must reject {bad}"
        );
        assert!(s.delete_to_trash(bad).is_err(), "delete must reject {bad}");
    }

    let bad_trash = [
        "../vault.json",
        "../notes",
        "subdir",
        "subdir/x.txt",
        "CON",
        "a.md.",
        "/etc/passwd",
        "C:\\Windows",
    ];
    for bad in bad_trash {
        assert!(s.restore(bad).is_err(), "restore must reject {bad}");
        assert!(s.purge_entry(bad).is_err(), "purge_entry must reject {bad}");
    }

    assert!(dir.path().join("vault.json").exists());
    assert!(dir.path().join("notes/A.md").exists());
    assert!(dir.path().join(".trash/subdir/x.txt").exists());
}

#[test]
fn safe_name_boundaries_reject_controls_devices_and_oversized_names() {
    // is_safe_id: 64 bytes is the cap; anything longer is rejected.
    assert!(is_safe_id(&"a".repeat(64)));
    assert!(!is_safe_id(&"a".repeat(65)));

    // is_safe_note_filename inherits the 128-byte single-name cap
    // (including the ".md" suffix).
    let ok_128 = format!("{}.md", "a".repeat(125));
    let too_long = format!("{}.md", "a".repeat(126));
    assert!(is_safe_note_filename(&ok_128));
    assert!(!is_safe_note_filename(&too_long));
    assert!(!is_safe_note_filename(".md"));
    // The shortest valid name is a single-character stem plus ".md".
    assert!(is_safe_note_filename("a.md"));
    for bad in [
        "", ".", "..", "a/b.md", "a\\b.md", "a\nb.md", "a\tb.md", "a\0b.md", "a:b.md", "a.md ",
        "a.md.", "CON.md", "aux.txt", "NUL",
    ] {
        assert!(
            !is_safe_note_filename(bad),
            "expected {bad:?} to be rejected"
        );
    }
}

#[test]
fn resolve_rejects_long_and_control_note_trash_and_attachment_names() {
    let dir = tempfile::tempdir().unwrap();
    let s = NoteStore::new(dir.path().to_path_buf());
    let long_note = format!("notes/{}.md", "a".repeat(126));
    assert!(s.load(&long_note).is_err());
    assert!(s.load("notes/").is_err());
    assert!(s.load("notes/a.md\0").is_err());
    assert!(s.load("notes/a.md\n").is_err());
    assert!(s.purge_entry("a\tb").is_err());
    assert!(s.purge_entry(&"b".repeat(129)).is_err());
    assert!(s.restore(&"b".repeat(129)).is_err());

    let name_128 = format!("{}.png", "a".repeat(124));
    let name_129 = format!("{}.png", "a".repeat(125));
    assert!(s.attachment_file("01J1", &name_128).is_some());
    assert!(s.attachment_file("01J1", &name_129).is_none());
    for bad in [
        "",
        ".",
        "..",
        "img.png.",
        "img.png ",
        "img.png\t",
        "CON.png",
        "C:evil.png",
        "a\\b.png",
        "a/b.png",
    ] {
        assert!(
            s.attachment_file("01J1", bad).is_none(),
            "expected {bad:?} to be rejected"
        );
    }
}
