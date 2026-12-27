use super::*;
use crate::note::{Note, NoteCrypto};

#[test]
fn a_broken_query_reports_an_error_instead_of_panicking() {
    let index = Index::open_in_memory().unwrap();
    // A bad index query must not escalate into a process crash. The
    // fallible path must return Err...
    assert!(
        index
            .try_query_notes("SELECT nope FROM nowhere", [])
            .is_err()
    );
    // ...and the infallible wrapper must degrade to an empty list.
    assert!(index.query_notes("SELECT nope FROM nowhere", []).is_empty());
    // A bad row type is the other half: still no panic, just no rows.
    assert!(index.try_list(10).unwrap().is_empty());
}

fn mk(_rel: &str, id: &str, updated: &str, body: &str) -> Note {
    Note {
        id: id.into(),
        created: "t".into(),
        updated: updated.into(),
        body: body.into(),
        ..Default::default()
    }
}

#[test]
fn ann_search_uses_cached_graph_and_invalidates_on_write() {
    let idx = Index::open_in_memory().unwrap();
    idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
    idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
    assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2)[0].0, "notes/a.md");
    // Replacing a vector invalidates the cached graph so the new vector wins.
    idx.put_vector("notes/b.md", "m", &[1.0, 0.0], "t3");
    let hits = idx.search_vectors("m", &[1.0, 0.0], 2);
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|(path, _)| path == "notes/b.md"));
    // Removing a vector drops it from the next search too.
    idx.remove_vector("notes/b.md");
    assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 5).len(), 1);
}

#[test]
fn vectors_roundtrip_and_filter_by_model() {
    let idx = Index::open_in_memory().unwrap();
    idx.put_vector("notes/a.md", "m1", &[1.0, 0.0], "t1");
    idx.put_vector("notes/b.md", "m2", &[0.0, 1.0], "t2");
    let m1 = idx.load_vectors("m1");
    assert_eq!(m1.len(), 1);
    assert_eq!(m1[0].0, "notes/a.md");
    assert_eq!(m1[0].1, vec![1.0, 0.0]);
    assert_eq!(idx.vector_count("m1"), 1);
}

#[test]
fn count_indexable_matches_the_semantic_filter() {
    let idx = Index::open_in_memory().unwrap();
    let plain = mk("notes/p.md", "01P", "t", "plain body");
    idx.upsert("notes/p.md", &plain, "note", "plain body", "h1");
    let mut enc = mk("notes/e.md", "01E", "t", "");
    enc.encrypted = true;
    idx.upsert("notes/e.md", &enc, "secret", "", "sentinel");
    idx.upsert(
        "notes/secret.md",
        &mk("notes/secret.md", "01S", "t", "token"),
        "secret",
        "token",
        "h2",
    );
    idx.upsert(
        "notes/blank.md",
        &mk("notes/blank.md", "01B", "t", ""),
        "note",
        "",
        "h3",
    );
    assert_eq!(idx.count_indexable(), 1);
}

#[test]
fn chunk_vectors_keep_every_chunk_and_dedupe_note_hits() {
    let idx = Index::open_in_memory().unwrap();
    idx.put_vectors(
        "notes/a.md",
        "m",
        &[vec![1.0, 0.0], vec![0.9, 0.1], vec![0.0, 1.0]],
        "t1",
    );
    idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
    // One note counts once in the status count even with three chunks.
    assert_eq!(idx.vector_count("m"), 2);
    let chunks = idx.search_chunks("m", &[1.0, 0.0], 4);
    assert_eq!(chunks.len(), 4);
    assert_eq!(chunks[0].0, "notes/a.md");
    assert_eq!(chunks[0].1, 0);
    assert!(
        chunks
            .iter()
            .any(|(path, chunk, _)| path == "notes/a.md" && *chunk == 1)
    );
    // Note-level search returns each note once, taking its best chunk.
    let notes = idx.search_vectors("m", &[1.0, 0.0], 5);
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].0, "notes/a.md");
    // Removing the note drops all of its chunk rows.
    idx.remove_vector("notes/a.md");
    assert_eq!(idx.vector_count("m"), 1);
}

#[test]
fn old_vector_table_is_migrated_to_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE note_vectors(
                   path TEXT PRIMARY KEY, model_key TEXT NOT NULL, dim INTEGER NOT NULL,
                   vector BLOB NOT NULL, updated TEXT NOT NULL);",
        )
        .unwrap();
        let encoded = crate::ai::vector::encode(&[1.0, 0.0]);
        conn.execute(
            "INSERT INTO note_vectors(path, model_key, dim, vector, updated) \
                 VALUES ('notes/a.md', 'm', 2, ?1, 't')",
            params![encoded],
        )
        .unwrap();
    }
    let idx = Index::open(&path).unwrap();
    // The legacy note-level vector survives as chunk 0.
    let hits = idx.search_chunks("m", &[1.0, 0.0], 2);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0, "notes/a.md");
    assert_eq!(hits[0].1, 0);
    // New multi-chunk writes work against the migrated table.
    idx.put_vectors("notes/a.md", "m", &[vec![1.0, 0.0], vec![0.0, 1.0]], "t2");
    assert_eq!(idx.search_chunks("m", &[1.0, 0.0], 2).len(), 2);
}

#[test]
fn prune_vectors_except_keeps_only_the_current_model() {
    let idx = Index::open_in_memory().unwrap();
    idx.put_vector("notes/a.md", "old-model", &[1.0], "t");
    idx.put_vector("notes/b.md", "new-model", &[2.0], "t");
    idx.prune_vectors_except("new-model");
    assert_eq!(idx.vector_count("old-model"), 0);
    assert_eq!(idx.vector_count("new-model"), 1);
}

#[test]
fn prune_drops_encrypted_and_missing_paths() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/p.md",
        &mk("notes/p.md", "01P", "t", "plain"),
        "note",
        "plain",
        "h1",
    );
    let mut enc = mk("notes/e.md", "01E", "t", "");
    enc.encrypted = true;
    idx.upsert("notes/e.md", &enc, "secret", "", "sentinel");
    idx.put_vector("notes/p.md", "m", &[1.0], "t");
    idx.put_vector("notes/e.md", "m", &[2.0], "t");
    idx.put_vector("notes/gone.md", "m", &[3.0], "t");
    idx.prune_vectors();
    let left = idx.load_vectors("m");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, "notes/p.md");
}

/// An encrypted row keeps the ciphertext in its own columns and leaves every
/// text column — including full-text — empty.
#[test]
fn encrypted_rows_carry_ciphertext_and_no_text() {
    let idx = Index::open_in_memory().unwrap();
    let mut note = mk("notes/e.md", "01E", "t", "CT-PAYLOAD");
    note.encrypted = true;
    note.crypto = Some(NoteCrypto {
        alg: "aes-256-gcm".into(),
        nonce: "bm9uY2U=".into(),
        aad_version: Some(2),
    });
    idx.upsert("notes/e.md", &note, "secret", "CT-PAYLOAD", "sentinel");

    let rows = idx.encrypted_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ciphertext, "CT-PAYLOAD");
    assert_eq!(rows[0].nonce, "bm9uY2U=");
    assert_eq!(rows[0].aad_version, Some(2));
    // The ciphertext never reaches the body column or the FTS index.
    assert!(idx.get("notes/e.md").unwrap().note.body.is_empty());
    assert!(idx.search("CT-PAYLOAD", 10).is_empty());

    // Saving the same note as plaintext clears the stale ciphertext.
    idx.upsert(
        "notes/e.md",
        &mk("notes/e.md", "01E", "t", "now plain"),
        "note",
        "now plain",
        "h",
    );
    assert!(idx.encrypted_rows().is_empty());
}

/// An index created before the ciphertext columns existed gains them on open;
/// the startup rebuild fills them from the note files.
#[test]
fn old_notes_table_gains_the_ciphertext_columns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL,
                   updated TEXT NOT NULL, source_url TEXT, source_title TEXT, source_app TEXT,
                   color TEXT, pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL,
                   category TEXT NOT NULL, encrypted INTEGER NOT NULL DEFAULT 0,
                   excerpt INTEGER NOT NULL DEFAULT 0, category_override TEXT);",
        )
        .unwrap();
    }
    let idx = Index::open(&path).unwrap();
    let mut note = mk("notes/e.md", "01E", "t", "CT-PAYLOAD");
    note.encrypted = true;
    note.crypto = Some(NoteCrypto {
        alg: "aes-256-gcm".into(),
        nonce: "bm9uY2U=".into(),
        aad_version: Some(2),
    });
    idx.upsert("notes/e.md", &note, "secret", "", "sentinel");
    let rows = idx.encrypted_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ciphertext, "CT-PAYLOAD");
}

#[test]
fn old_notes_table_gains_the_tags_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL,
                   updated TEXT NOT NULL, source_url TEXT, source_title TEXT, source_app TEXT,
                   color TEXT, pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL,
                   category TEXT NOT NULL, encrypted INTEGER NOT NULL DEFAULT 0,
                   excerpt INTEGER NOT NULL DEFAULT 0, category_override TEXT,
                   body_enc TEXT, body_nonce TEXT, body_alg TEXT, body_aad INTEGER);",
        )
        .unwrap();
    }
    let idx = Index::open(&path).unwrap();
    let mut note = mk("notes/a.md", "01A", "t", "x");
    note.tags = vec!["工作".into()];
    assert!(idx.upsert("notes/a.md", &note, "note", "x", "h"));
    assert_eq!(idx.get("notes/a.md").unwrap().note.tags, vec!["工作"]);
    assert_eq!(idx.tag_vocabulary(), vec!["工作"]);
}

#[test]
fn short_cjk_query_falls_back_to_like() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/a.md",
        &mk(
            "notes/a.md",
            "01JA",
            "2026-12-10T10:00:00",
            "GitHub 密钥 abc",
        ),
        "secret",
        "GitHub 密钥 abc",
        "h1",
    );
    assert_eq!(idx.search("密钥", 20).len(), 1); // 2 字符 → LIKE
}

#[test]
fn three_plus_cjk_and_latin_substring_match() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/b.md",
        &mk(
            "notes/b.md",
            "01JB",
            "2026-12-10T11:00:00",
            "Sticky 便签内容 stickynotes",
        ),
        "note",
        "Sticky 便签内容 stickynotes",
        "h2",
    );
    assert_eq!(idx.search("便签内", 20).len(), 1); // 3 字符 → FTS
    assert_eq!(idx.search("STICKY", 20).len(), 1); // 大小写不敏感
}

#[test]
fn percent_and_underscore_are_escaped() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/c.md",
        &mk("notes/c.md", "01JC", "2026-12-10T12:00:00", "100% done_ok"),
        "note",
        "100% done_ok",
        "h3",
    );
    assert_eq!(idx.search("%", 20).len(), 1);
    assert_eq!(idx.search("_", 20).len(), 1);
    assert_eq!(idx.search("zzz", 20).len(), 0);
}

#[test]
fn fts_indexes_source_url_for_substring_search() {
    let idx = Index::open_in_memory().unwrap();
    let mut note = mk("notes/u.md", "01JU", "t", "body without url");
    note.source_url = Some("https://cookbook.example/chapter-3".into());
    idx.upsert("notes/u.md", &note, "note", "body without url", "hu");
    let stored: i64 = idx
        .conn
        .query_row(
            "SELECT COUNT(*) FROM notes_fts WHERE path = 'notes/u.md' AND source_url = ?1",
            ["https://cookbook.example/chapter-3"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, 1);
    assert_eq!(idx.search("cookbook.example", 10).len(), 1);
    assert_eq!(idx.search("co", 10).len(), 1);
}

#[test]
fn noop_vector_prunes_keep_the_ann_cache_warm() {
    let idx = Index::open_in_memory().unwrap();
    for rel in ["notes/a.md", "notes/b.md"] {
        idx.upsert(rel, &mk(rel, "01J", "t", "body"), "note", "body", "h");
    }
    idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
    idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
    assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2).len(), 2);
    assert!(idx.ann_cache.borrow().is_some());

    idx.prune_vectors();
    assert!(
        idx.ann_cache.borrow().is_some(),
        "a prune that deletes nothing must not invalidate the graph"
    );
    idx.remove_vector("notes/missing.md");
    idx.prune_vectors_except("m");
    assert!(idx.ann_cache.borrow().is_some());
}

#[test]
fn scoped_prune_removes_only_ineligible_paths_and_invalidates_the_graph() {
    let idx = Index::open_in_memory().unwrap();
    for rel in ["notes/a.md", "notes/b.md"] {
        idx.upsert(rel, &mk(rel, "01J", "t", "body"), "note", "body", "h");
    }
    idx.put_vector("notes/a.md", "m", &[1.0, 0.0], "t1");
    idx.put_vector("notes/b.md", "m", &[0.0, 1.0], "t2");
    assert_eq!(idx.search_vectors("m", &[1.0, 0.0], 2).len(), 2);
    assert!(idx.ann_cache.borrow().is_some());

    let mut secret = mk("notes/a.md", "01J", "t", "body");
    secret.secret = true;
    idx.upsert("notes/a.md", &secret, "secret", "", "secret:notes/a.md");
    idx.prune_vectors_for(&["notes/a.md".to_owned()]);

    let left: Vec<String> = idx.load_vectors("m").into_iter().map(|(p, _)| p).collect();
    assert_eq!(left, vec!["notes/b.md".to_owned()]);
    assert!(idx.ann_cache.borrow().is_none());
    assert_eq!(idx.search_vectors("m", &[0.0, 1.0], 2)[0].0, "notes/b.md");
    assert!(idx.ann_cache.borrow().is_some());

    // A scoped prune of an still-eligible path changes nothing and keeps
    // the cached graph instead of rebuilding it on the next query.
    idx.prune_vectors_for(&["notes/b.md".to_owned()]);
    assert!(idx.ann_cache.borrow().is_some());
}

#[test]
fn for_each_indexable_note_streams_eligible_notes_and_can_stop_early() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/a.md",
        &mk("notes/a.md", "01JA", "t", "alpha"),
        "note",
        "alpha",
        "ha",
    );
    let mut secret = mk("notes/s.md", "01JS", "t", "secret body");
    secret.secret = true;
    idx.upsert("notes/s.md", &secret, "secret", "", "secret:notes/s.md");
    idx.upsert(
        "notes/b.md",
        &mk("notes/b.md", "01JB", "t", "beta"),
        "note",
        "beta",
        "hb",
    );

    let mut visited = Vec::new();
    idx.for_each_indexable_note(|rel, hash, body| {
        visited.push((rel.to_owned(), hash.to_owned(), body.to_owned()));
        true
    })
    .unwrap();
    assert_eq!(
        visited,
        vec![
            ("notes/a.md".into(), "ha".into(), "alpha".into()),
            ("notes/b.md".into(), "hb".into(), "beta".into()),
        ]
    );

    let mut first = Vec::new();
    idx.for_each_indexable_note(|rel, _, _| {
        first.push(rel.to_owned());
        false
    })
    .unwrap();
    assert_eq!(first.len(), 1);
}

#[test]
fn list_page_truncates_bodies_in_sql_to_the_requested_preview() {
    let idx = Index::open_in_memory().unwrap();
    let body = "界".repeat(500);
    idx.upsert(
        "notes/long.md",
        &mk("notes/long.md", "01JLONG", "t", &body),
        "note",
        &body,
        "h-long",
    );
    let listed = idx.list_page(10, 0, 64);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].note.body.chars().count(), 64);
}

#[test]
fn duplicate_groups_by_content_and_conflict_id() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/x.md",
        &mk("notes/x.md", "01JX", "t1", "same"),
        "note",
        "same",
        "hh",
    );
    idx.upsert(
        "notes/x (1).md",
        &mk("notes/x (1).md", "01JX", "t2", "same"),
        "note",
        "same",
        "hh",
    );
    idx.upsert(
        "notes/y.md",
        &mk("notes/y.md", "01JY", "t3", "other"),
        "note",
        "other",
        "h9",
    );
    let conflict = idx.find_conflicts_by_id();
    assert_eq!(conflict.len(), 1);
    assert_eq!(conflict[0].notes.len(), 2);
    let content = idx.find_content_duplicates();
    assert_eq!(content.len(), 1);
}

#[test]
fn encrypted_flag_roundtrips_through_the_index() {
    let idx = Index::open_in_memory().unwrap();
    let mut note = mk("notes/e.md", "01JE", "t", "");
    note.encrypted = true;
    idx.upsert("notes/e.md", &note, "secret", "", "encrypted:notes/e.md");
    let listed = idx.list(10);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].note.encrypted);
}

#[test]
fn excerpt_flag_roundtrips_through_the_index() {
    let idx = Index::open_in_memory().unwrap();
    let mut note = mk("notes/x1.md", "01JX1", "t", "quoted");
    note.excerpt = true;
    idx.upsert("notes/x1.md", &note, "note", "quoted", "hx");
    let listed = idx.list(10);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].note.excerpt);
}

/// An index written by an older version kept the plaintext of notes filed
/// as secrets. Opening it must clear those rows and truncate the WAL.
#[test]
fn purging_clears_plaintext_secret_rows_and_their_fts_text() {
    let idx = Index::open_in_memory().unwrap();
    idx.upsert(
        "notes/s.md",
        &mk("notes/s.md", "01JS", "t", "old token"),
        "secret",
        "old token",
        "h1",
    );
    idx.upsert(
        "notes/p.md",
        &mk("notes/p.md", "01JP", "t", "plain body"),
        "note",
        "plain body",
        "h2",
    );

    idx.purge_withheld_bodies();

    let listed = idx.list(10);
    let secret_row = listed
        .iter()
        .find(|indexed| indexed.rel_path == "notes/s.md")
        .unwrap();
    assert_eq!(secret_row.note.body, "");
    assert_eq!(secret_row.content_hash, "secret:notes/s.md");
    // Neither query length can reach the old text any more (FTS and LIKE).
    assert!(idx.search("old token", 10).is_empty());
    assert!(idx.search("ol", 10).is_empty());
    // An ordinary note is untouched.
    assert_eq!(idx.search("plain", 10).len(), 1);
    // A second purge is a no-op: nothing is left to rewrite.
    idx.purge_withheld_bodies();
    assert_eq!(idx.list(10).len(), 2);
}

/// The fallback search reads this list; the cap is what keeps it bounded.
#[test]
fn withheld_paths_are_newest_first_and_capped() {
    let idx = Index::open_in_memory().unwrap();
    for (index, stamp) in ["2026-12-01T00:00:00Z", "2026-12-03T00:00:00Z"]
        .into_iter()
        .enumerate()
    {
        let rel = format!("notes/s{index}.md");
        idx.upsert(
            &rel,
            &mk(&rel, &format!("01JS{index}"), stamp, ""),
            "secret",
            "",
            &format!("secret:{rel}"),
        );
    }
    idx.upsert(
        "notes/p.md",
        &mk("notes/p.md", "01JP", "2026-12-04T00:00:00Z", "plain"),
        "note",
        "plain",
        "h",
    );
    assert_eq!(
        idx.list_withheld_paths(10),
        vec!["notes/s1.md".to_owned(), "notes/s0.md".to_owned()]
    );
    assert_eq!(idx.list_withheld_paths(1), vec!["notes/s1.md".to_owned()]);
}

#[test]
fn old_schema_gains_the_encrypted_column() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
                   source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
                   pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
                 CREATE VIRTUAL TABLE notes_fts USING fts5(path UNINDEXED, body, source_title, tokenize='trigram');",
            )
            .unwrap();
        conn.execute(
                "INSERT INTO notes(path, id, created, updated, body, norm_body, content_hash, category) \
                 VALUES ('notes/old.md', '01JOLD', 't', 't', 'old body', 'old body', 'h', 'note')",
                [],
            )
            .unwrap();
    }

    // Opening the legacy database migrates it in place.
    let idx = Index::open(&path).unwrap();
    let listed = idx.list(10);
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].note.encrypted);
    assert!(!listed[0].note.excerpt);
    assert_eq!(idx.search("old body", 10).len(), 1);
    let fts_sql: String = idx
        .conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'notes_fts'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(fts_sql.contains("content='notes'"), "{fts_sql}");
    assert!(fts_sql.contains("norm_body"), "{fts_sql}");
    idx.upsert(
        "notes/new.md",
        &mk("notes/new.md", "01JNEW", "t2", "fresh content"),
        "note",
        "fresh content",
        "h2",
    );
    assert_eq!(idx.search("fresh content", 10).len(), 1);

    let mut excerpt_note = mk("notes/ex.md", "01JEX", "t3", "quoted text");
    excerpt_note.excerpt = true;
    idx.upsert("notes/ex.md", &excerpt_note, "note", "quoted text", "h3");
    assert!(idx.list(10).iter().any(|note| note.note.excerpt));
}

#[test]
fn legacy_fts_with_body_column_is_migrated_to_external_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
                "CREATE TABLE notes(
                   path TEXT PRIMARY KEY, id TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
                   source_url TEXT, source_title TEXT, source_app TEXT, color TEXT,
                   pinned INTEGER NOT NULL DEFAULT 0, secret INTEGER NOT NULL DEFAULT 0,
                   body TEXT NOT NULL, norm_body TEXT NOT NULL, content_hash TEXT NOT NULL, category TEXT NOT NULL);
                 CREATE VIRTUAL TABLE notes_fts USING fts5(path UNINDEXED, body, source_title, source_url, tokenize='trigram');
                 INSERT INTO notes(path, id, created, updated, source_url, source_title, body, norm_body, content_hash, category)
                   VALUES ('notes/legacy.md', '01JLEG', 't', 't', 'https://legacy.example/page',
                           'Legacy Page', 'legacy clipped text', 'legacy clipped text', 'hl', 'note');
                 INSERT INTO notes_fts(path, body, source_title, source_url)
                   VALUES ('notes/legacy.md', 'legacy clipped text', 'Legacy Page', 'https://legacy.example/page');",
            )
            .unwrap();
    }

    let idx = Index::open(&path).unwrap();
    assert_eq!(idx.search("clipped text", 10).len(), 1);
    assert_eq!(idx.search("legacy.example", 10).len(), 1);
    let (fts_sql, triggers): (String, i64) = idx
        .conn
        .query_row(
            "SELECT sql, (SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' \
                              AND name LIKE 'notes_fts_a_') \
                 FROM sqlite_master WHERE name = 'notes_fts'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(fts_sql.contains("content='notes'"), "{fts_sql}");
    assert!(fts_sql.contains("content_rowid='rowid'"), "{fts_sql}");
    assert!(fts_sql.contains("norm_body"), "{fts_sql}");
    assert!(
        !fts_sql.contains(" body"),
        "the body must not be copied: {fts_sql}"
    );
    assert_eq!(triggers, 3, "insert/delete/update triggers must exist");
    idx.conn
        .execute(
            "INSERT INTO notes_fts(notes_fts) VALUES('integrity-check')",
            [],
        )
        .unwrap();
}

#[test]
fn external_fts_stays_in_sync_through_upsert_remove_and_rebuild() {
    let idx = Index::open_in_memory().unwrap();
    let integrity = || {
        idx.conn
            .execute(
                "INSERT INTO notes_fts(notes_fts) VALUES('integrity-check')",
                [],
            )
            .unwrap();
    };

    let mut first = mk("notes/a.md", "01JA", "t1", "first alpha phrase");
    first.source_url = Some("https://example.test/one".into());
    first.source_title = Some("Alpha Source".into());
    idx.upsert("notes/a.md", &first, "note", "first alpha phrase", "h1");
    assert_eq!(idx.search("alpha phrase", 10).len(), 1);
    assert_eq!(idx.search("example.test", 10).len(), 1);
    integrity();

    // Replacing the row must drop the old tokens and index the new ones.
    let mut second = mk("notes/a.md", "01JB", "t2", "replacement beta text");
    second.source_title = Some("Beta Source".into());
    idx.upsert("notes/a.md", &second, "note", "replacement beta text", "h2");
    assert!(idx.search("alpha phrase", 10).is_empty());
    assert!(idx.search("example.test", 10).is_empty());
    assert_eq!(idx.search("beta text", 10).len(), 1);
    assert_eq!(idx.search("Beta Source", 10).len(), 1);
    integrity();

    // Removing a row must drop its tokens too.
    idx.upsert(
        "notes/b.md",
        &mk("notes/b.md", "01JC", "t3", "keep me searchable"),
        "note",
        "keep me searchable",
        "h3",
    );
    idx.remove("notes/b.md");
    assert!(idx.search("keep me", 10).is_empty());
    assert_eq!(idx.search("replacement", 10).len(), 1);
    integrity();

    // A full rebuild replaces the old index with the new rows only.
    let rows = vec![(
        "notes/c.md".to_string(),
        mk("notes/c.md", "01JD", "t4", "gamma rebuild text"),
        "note".to_string(),
        "gamma rebuild text".to_string(),
        "h4".to_string(),
    )];
    assert!(idx.rebuild_all(&rows));
    assert_eq!(idx.search("gamma rebuild", 10).len(), 1);
    assert!(idx.search("replacement", 10).is_empty());
    integrity();

    assert!(idx.clear());
    assert!(idx.search("gamma rebuild", 10).is_empty());
    integrity();
}
